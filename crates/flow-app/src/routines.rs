//! Published routines (docs/PUBLISHED-ROUTINES-PLAN.md, Phases 1–2).
//!
//! [`publish`] checks a workflow's draft and stores it as the workflow's
//! next immutable revision, making that the active one. From then on the
//! background [`Runner`] owns the workflow's schedules: it admits each due
//! time into the run queue (with a new run id and the active revision,
//! pinned), claims queued runs and dispatches the pinned revision through
//! the [`Runtime`]. The editor's hub stops admitting work for a published
//! workflow (see [`crate::triggers::guard`]), and edits stay drafts until
//! the next publish.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use flow_core::Workflow;
use flow_core::run::{RunRecord, RunStatus, RunTrigger};
use flow_engine::{Engine, RunOptions};
use flow_nodes::kinds::{DISPLAY, MANUAL, SCHEDULE};
use flow_runtime::{RunRequest, Runtime};
use flow_store::routines::{Admission, Admitted, QueuedRun, Recovered, Revision};
use flow_trigger::schedule::LATE_AFTER;
use flow_trigger::{Clock, CronSpec, SystemClock};
use serde_json::Value;
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::{AppResult, Db};

pub use flow_store::routines::{Published, QueueState, RunnerLock};

const TRANSFORM: &str = "data.transform";

/// The node kinds a published routine may use in this release: what
/// Singapore Shift Brief needs. Everything else stays in the editor until
/// the runner can run it unattended (see the plan's later phases).
pub const ALLOWED_KINDS: &[&str] = &[SCHEDULE, MANUAL, TRANSFORM, DISPLAY];

/// Runs one routine may have going at once.
pub const MAX_CONCURRENT_RUNS: usize = flow_trigger::MAX_CONCURRENT_RUNS;

/// A runner stopped longer than this doesn't look further back for
/// missed times: what it missed is still one run.
pub const LOOKBACK: chrono::Duration = chrono::Duration::days(7);

/// What stops a draft from being published, one problem per line; `Ok`
/// if nothing does.
pub fn check(engine: &Engine, workflow: &Workflow) -> AppResult<()> {
    let mut problems = Vec::new();
    for node in &workflow.nodes {
        let name = node.label.as_deref().unwrap_or(&node.id);
        if !ALLOWED_KINDS.contains(&node.kind.as_str()) {
            problems.push(format!(
                "“{name}” ({}) can't run as a published routine yet",
                node.kind
            ));
        } else if node.kind == SCHEDULE
            && let Err(e) = cron_of(&node.config)
        {
            problems.push(format!("“{name}”: {e}"));
        }
    }
    if !workflow.nodes.iter().any(|n| n.kind == SCHEDULE) {
        problems.push("It has no Schedule trigger to run on".into());
    }
    if let Err(invalid) = engine.check(workflow) {
        problems.extend(invalid.0);
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// Publishes a workflow's draft as its next revision and makes that the
/// active one, in one transaction. A draft that fails [`check`] (or a
/// write that fails) leaves the active revision as it was.
pub async fn publish(db: &Db, engine: &Engine, workflow_id: &str) -> AppResult<Revision> {
    let id = workflow_id.to_string();
    let draft = db.call(move |s| s.load(&id)).await?;
    check(engine, &draft)?;
    let schedules: Vec<String> = draft
        .nodes
        .iter()
        .filter(|n| n.kind == SCHEDULE)
        .map(|n| n.id.clone())
        .collect();
    let now = Utc::now().timestamp_millis();
    db.call(move |s| s.publish(&draft, &schedules, now)).await
}

fn cron_of(config: &Value) -> Result<CronSpec, String> {
    CronSpec::parse(
        config["cron"].as_str().unwrap_or(""),
        config["timezone"].as_str().unwrap_or("local"),
    )
}

/// What a runner tells its adapter.
pub trait RunnerHost: Send + Sync + 'static {
    /// A trigger event was admitted (`coalesced` earlier due times were
    /// folded into it), or folded into a run already queued.
    fn admitted(&self, _admitted: &AdmitReport) {}
    /// A dispatched run ended; its record is saved.
    fn finished(&self, _run: &QueuedRun, _record: &RunRecord) {}
    /// Something a routine needs fixing (an expression that no longer
    /// parses, a revision that can't run). Said once per problem.
    fn problem(&self, _workflow_id: &str, _message: &str) {}
}

/// A host that hears nothing.
pub struct Silent;
impl RunnerHost for Silent {}

/// One admission.
#[derive(Debug, Clone, PartialEq)]
pub struct AdmitReport {
    pub workflow_id: String,
    pub node: String,
    /// The due time admitted: the latest one that had passed.
    pub scheduled_at: DateTime<Utc>,
    /// Earlier due times folded into this one.
    pub missed: u32,
    pub admitted: Admitted,
}

pub struct RunnerOptions {
    /// Written on each run it claims.
    pub name: String,
    pub clock: Arc<dyn Clock>,
    /// How often it looks for new publications when no schedule is due
    /// sooner.
    pub poll: Duration,
    /// Runs going at once, across routines.
    pub max_concurrent: usize,
    /// Admit work but don't dispatch it, until [`Runner::hold`] releases
    /// it. For tests that stop the runner between the two.
    pub hold_dispatch: bool,
}

impl Default for RunnerOptions {
    fn default() -> Self {
        Self {
            name: format!("runner-{}", std::process::id()),
            clock: Arc::new(SystemClock),
            poll: Duration::from_secs(5),
            max_concurrent: MAX_CONCURRENT_RUNS,
            hold_dispatch: false,
        }
    }
}

struct Inner {
    db: Db,
    runtime: Runtime,
    host: Arc<dyn RunnerHost>,
    name: String,
    clock: Arc<dyn Clock>,
    poll: Duration,
    max_concurrent: usize,
    held: AtomicBool,
    permits: Arc<Semaphore>,
    wake: Notify,
    told: Mutex<HashSet<(String, String)>>,
}

/// The background runner: admits due schedule times of published
/// workflows and dispatches queued runs. One per data folder (hold a
/// [`RunnerLock`] while it runs). Cheap to clone.
#[derive(Clone)]
pub struct Runner(Arc<Inner>);

impl Runner {
    pub fn new(
        db: Db,
        runtime: Runtime,
        host: Arc<dyn RunnerHost>,
        options: RunnerOptions,
    ) -> Self {
        Self(Arc::new(Inner {
            db,
            runtime,
            host,
            name: options.name,
            clock: options.clock,
            poll: options.poll,
            max_concurrent: options.max_concurrent.max(1),
            held: AtomicBool::new(options.hold_dispatch),
            permits: Arc::new(Semaphore::new(options.max_concurrent.max(1))),
            wake: Notify::new(),
            told: Mutex::default(),
        }))
    }

    /// Call once on start, before [`Runner::run`]: runs that were going
    /// when the last runner stopped are saved as interrupted; queued runs
    /// stay queued and are dispatched next, under their own ids and
    /// revisions.
    pub async fn recover(&self) -> AppResult<Recovered> {
        self.0.db.call(|s| s.recover_queue()).await
    }

    /// Holds (or releases) dispatch: admitted runs stay queued meanwhile.
    pub fn hold(&self, held: bool) {
        self.0.held.store(held, Ordering::SeqCst);
        self.0.wake.notify_one();
    }

    /// Runs until `cancel`: admits what's due, dispatches what's queued,
    /// sleeps until the next due time (or `poll`), and again.
    pub async fn run(&self, cancel: CancellationToken) {
        loop {
            let next = match self.admit_due().await {
                Ok(next) => next,
                Err(e) => {
                    self.0.host.problem("", &e);
                    None
                }
            };
            if let Err(e) = self.dispatch().await {
                self.0.host.problem("", &e);
            }
            let now = self.0.clock.now();
            // A due time that passed since it was looked up (dispatching
            // took a moment) means go again now, not after a full poll.
            let wait = next
                .map(|at| (at - now).to_std().unwrap_or_default())
                .map_or(self.0.poll, |d| d.min(self.0.poll));
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(wait) => {}
                _ = self.0.wake.notified() => {}
            }
        }
    }

    /// Waits (up to `within`) for the runs it dispatched to end.
    pub async fn drain(&self, within: Duration) -> bool {
        let all = self.0.max_concurrent as u32;
        tokio::time::timeout(within, self.0.permits.acquire_many(all))
            .await
            .is_ok()
    }

    /// Admits every published schedule's due time, in one transaction
    /// each. Missed times are coalesced: a trigger whose cursor is several
    /// times behind gets one run for the latest of them (keeping its
    /// scheduled time and time zone, and how many it stands for). Returns
    /// the next due time across routines.
    pub async fn admit_due(&self) -> AppResult<Option<DateTime<Utc>>> {
        let now = self.0.clock.now();
        let (reports, problems, next) = self
            .0
            .db
            .call(move |s| {
                let mut reports = Vec::new();
                let mut problems = Vec::new();
                let mut next: Option<DateTime<Utc>> = None;
                for p in s.published_all()? {
                    let revision = match s.revision(&p.revision_id) {
                        Ok(r) => r,
                        Err(e) => {
                            problems.push((p.workflow_id.clone(), e.to_string()));
                            continue;
                        }
                    };
                    for node in revision
                        .workflow
                        .nodes
                        .iter()
                        .filter(|n| n.kind == SCHEDULE)
                    {
                        let spec = match cron_of(&node.config) {
                            Ok(spec) => spec,
                            Err(e) => {
                                problems.push((p.workflow_id.clone(), e));
                                continue;
                            }
                        };
                        let cursor = s
                            .trigger_cursor(&p.workflow_id, &node.id)?
                            .unwrap_or(p.published_at);
                        let mut t = Utc
                            .timestamp_millis_opt(cursor)
                            .single()
                            .unwrap_or(now)
                            .max(now - LOOKBACK);
                        let (mut due, mut count) = (None, 0u32);
                        while let Some(at) = spec.next_after(t)
                            && at <= now
                        {
                            due = Some(at);
                            count += 1;
                            t = at;
                        }
                        if let Some(at) = spec.next_after(now) {
                            next = Some(next.map_or(at, |n| n.min(at)));
                        }
                        let Some(at) = due else { continue };
                        let missed = count - 1;
                        let late = missed > 0 || now - at > LATE_AFTER;
                        let mut input = spec.event(at, late);
                        input["missed"] = missed.into();
                        let detail = match missed {
                            0 if late => format!("{} (late: the runner was stopped)", spec.expr),
                            0 => spec.expr.clone(),
                            n => format!("{} (1 run for {} missed times)", spec.expr, n + 1),
                        };
                        let admitted = s.admit(&Admission {
                            workflow_id: p.workflow_id.clone(),
                            node: node.id.clone(),
                            kind: SCHEDULE.into(),
                            input,
                            detail,
                            scheduled_at: Some(at.timestamp_millis()),
                        })?;
                        reports.push(AdmitReport {
                            workflow_id: p.workflow_id.clone(),
                            node: node.id.clone(),
                            scheduled_at: at,
                            missed,
                            admitted,
                        });
                    }
                }
                Ok((reports, problems, next))
            })
            .await?;
        for (workflow_id, message) in problems {
            let first = self
                .0
                .told
                .lock()
                .map(|mut told| told.insert((workflow_id.clone(), message.clone())))
                .unwrap_or(true);
            if first {
                self.0.host.problem(&workflow_id, &message);
            }
        }
        for report in &reports {
            self.0.host.admitted(report);
        }
        Ok(next)
    }

    /// Claims queued runs, oldest first, and starts their pinned revision
    /// on the runtime, while it has room and isn't held. Returns the ids
    /// started.
    pub async fn dispatch(&self) -> AppResult<Vec<String>> {
        let mut started = Vec::new();
        while !self.0.held.load(Ordering::SeqCst) {
            let Ok(permit) = self.0.permits.clone().try_acquire_owned() else {
                break;
            };
            let name = self.0.name.clone();
            let Some(run) = self.0.db.call(move |s| s.claim_next(&name)).await? else {
                break;
            };
            let revision_id = run.revision_id.clone();
            let revision = self.0.db.call(move |s| s.revision(&revision_id)).await;
            let trigger = RunTrigger {
                kind: run.kind.clone(),
                node: run.node.clone(),
                detail: run.detail.clone(),
                parent: None,
            };
            let begun = revision.and_then(|revision| {
                let request = RunRequest::new(revision.workflow.clone(), run.input.clone())
                    .with_options(RunOptions {
                        trigger: Some(run.node.clone()),
                        run_id: Some(run.run_id.clone()),
                        ..Default::default()
                    })
                    .triggered_by(trigger.clone());
                self.0
                    .runtime
                    .start(request, Arc::new(|_| {}))
                    .map_err(|e| e.0.join("; "))
                    .map(|s| (s, revision))
            });
            match begun {
                Ok((handle, _)) => {
                    started.push(run.run_id.clone());
                    let inner = self.0.clone();
                    tokio::spawn(async move {
                        let record = handle.wait().await;
                        let id = run.run_id.clone();
                        let _ = inner.db.call(move |s| s.finish_queued(&id)).await;
                        if let Some(record) = record {
                            inner.host.finished(&run, &record);
                        }
                        drop(permit);
                        inner.wake.notify_one();
                    });
                }
                Err(e) => {
                    // It can't run: History says why, and the queue moves on.
                    let record = failed(&run, trigger, &e, self.0.clock.now());
                    let saved = record.clone();
                    let id = run.run_id.clone();
                    self.0
                        .db
                        .call(move |s| {
                            s.save_run(&saved)?;
                            s.finish_queued(&id)
                        })
                        .await?;
                    self.0.host.finished(&run, &record);
                }
            }
        }
        Ok(started)
    }
}

/// The record of a queued run that couldn't start.
fn failed(run: &QueuedRun, trigger: RunTrigger, error: &str, now: DateTime<Utc>) -> RunRecord {
    RunRecord {
        id: run.run_id.clone(),
        workflow_id: run.workflow_id.clone(),
        started_at: now.timestamp_millis(),
        duration_ms: 0,
        status: RunStatus::Failed,
        error: Some(format!("Couldn't start a run: {error}")),
        input: run.input.clone(),
        from_node: None,
        trigger: Some(trigger),
        workflow: Workflow {
            id: run.workflow_id.clone(),
            ..Default::default()
        },
        nodes: Default::default(),
        waits: Vec::new(),
    }
}

/// The published routines, with their active revision's workflow.
pub async fn list(db: &Db) -> AppResult<Vec<(Published, Revision)>> {
    db.call(|s| {
        s.published_all()?
            .into_iter()
            .map(|p| {
                let revision = s.revision(&p.revision_id)?;
                Ok((p, revision))
            })
            .collect()
    })
    .await
}
