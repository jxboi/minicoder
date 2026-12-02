//! Triggers: start workflow runs on a cron schedule, from a local webhook,
//! or when files change. A [`TriggerHub`] owns every enabled workflow's
//! triggers. Enabling a workflow starts its Schedule, Webhook and File
//! watcher nodes; each event becomes a run through `flow-engine`, recorded
//! with what started it, and handed to the [`TriggerHost`] (which saves it
//! to the run history). Everything runs while the app is open.

pub mod schedule;
pub mod testing;
mod watch;
mod webhook;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use flow_core::Workflow;
use flow_engine::{
    Engine, Recorder, RunEvent, RunOptions, RunRecord, RunStatus, RunSummary, RunTrigger,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Semaphore, oneshot};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use schedule::Tick;
pub use schedule::{Clock, CronSpec, SystemClock};
use watch::WatchSpec;
pub use watch::expand_home;
use webhook::Route;
pub use webhook::{SECRET_HEADER, route_path};

pub const SCHEDULE: &str = "trigger.schedule";
pub const WEBHOOK: &str = "trigger.webhook";
pub const FILE_WATCH: &str = "trigger.file_watch";

/// Node kinds the hub starts. (Manual triggers only run from the editor.)
pub fn is_background(kind: &str) -> bool {
    matches!(kind, SCHEDULE | WEBHOOK | FILE_WATCH)
}

/// Runs one workflow's triggers may have going at once; more are refused
/// (a webhook answers 429) rather than queued.
pub const MAX_CONCURRENT_RUNS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TriggerState {
    Active,
    Error,
}

/// One trigger node of an enabled workflow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TriggerStatus {
    pub node: String,
    pub kind: String,
    /// The node's label, else its type's.
    pub name: String,
    pub state: TriggerState,
    /// Why it isn't running, or why its last run couldn't start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    /// Schedules: the next few times, in ms since the Unix epoch.
    #[serde(default)]
    #[ts(type = "number[]")]
    pub next_runs: Vec<i64>,
    /// Webhooks: where to send requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// File watchers: the folder watched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub last_fired: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_run: Option<String>,
    /// The last run's outcome; absent while it is still going.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_status: Option<RunStatus>,
    /// Runs started since the workflow was enabled.
    pub fired: u32,
}

/// A workflow's triggers: whether they're on, and each one's state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowTriggers {
    pub workflow_id: String,
    pub enabled: bool,
    pub triggers: Vec<TriggerStatus>,
    /// Trigger-started runs in progress.
    pub running: u32,
}

impl WorkflowTriggers {
    fn off(workflow_id: &str) -> Self {
        Self {
            workflow_id: workflow_id.into(),
            enabled: false,
            triggers: Vec::new(),
            running: 0,
        }
    }
}

/// What a trigger node would do, for the Inspector, enabled or not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TriggerPreview {
    #[ts(type = "number[]")]
    pub next_runs: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct TriggerSettings {
    /// The webhook server's port on 127.0.0.1 (0 picks a free one).
    pub webhook_port: u16,
}

impl Default for TriggerSettings {
    fn default() -> Self {
        Self { webhook_port: 8787 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TriggerError {
    #[error("{0}")]
    Invalid(String),
    #[error("This workflow has no Schedule, Webhook or File watcher trigger to turn on")]
    NoTriggers,
}

/// The app side: where finished runs and status changes go.
pub trait TriggerHost: Send + Sync + 'static {
    /// A trigger-started run finished; save it to the history.
    fn run_finished(&self, record: &RunRecord);
    /// A workflow's triggers changed state (enabled, fired, finished…).
    fn status_changed(&self, status: &WorkflowTriggers);
}

#[derive(Debug)]
pub(crate) enum FireError {
    /// Too many runs going.
    Busy,
    /// The workflow was disabled.
    Disabled,
    /// The workflow can't run as it stands.
    Invalid(String),
}

pub(crate) struct Fired {
    pub run_id: String,
    pub done: oneshot::Receiver<RunRecord>,
}

/// An enabled workflow.
struct Active {
    workflow: Mutex<Arc<Workflow>>,
    status: Mutex<WorkflowTriggers>,
    cancel: CancellationToken,
    permits: Arc<Semaphore>,
    _watchers: Vec<notify::RecommendedWatcher>,
    /// The trigger nodes as started; an edit that leaves them alone
    /// doesn't restart anything.
    signature: Vec<(String, String, Value)>,
}

fn signature(wf: &Workflow) -> Vec<(String, String, Value)> {
    wf.nodes
        .iter()
        .filter(|n| is_background(&n.kind))
        .map(|n| (n.id.clone(), n.kind.clone(), n.config.clone()))
        .collect()
}

pub(crate) struct Inner {
    engine: Engine,
    host: Arc<dyn TriggerHost>,
    clock: Arc<dyn Clock>,
    labels: HashMap<String, String>,
    settings: Mutex<TriggerSettings>,
    active: Mutex<HashMap<String, Arc<Active>>>,
    /// Serializes enable / update / disable.
    ops: tokio::sync::Mutex<()>,
    pub(crate) web: webhook::Server,
}

/// Every enabled workflow's triggers. Cheap to clone.
#[derive(Clone)]
pub struct TriggerHub(Arc<Inner>);

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

impl TriggerHub {
    pub fn new(engine: Engine, host: Arc<dyn TriggerHost>, settings: TriggerSettings) -> Self {
        Self::with_clock(engine, host, settings, Arc::new(SystemClock))
    }

    pub fn with_clock(
        engine: Engine,
        host: Arc<dyn TriggerHost>,
        settings: TriggerSettings,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let labels = flow_nodes::catalog()
            .into_iter()
            .map(|d| (d.kind, d.label))
            .collect();
        Self(Arc::new(Inner {
            engine,
            host,
            clock,
            labels,
            settings: Mutex::new(settings),
            active: Mutex::default(),
            ops: tokio::sync::Mutex::new(()),
            web: webhook::Server::default(),
        }))
    }

    pub fn settings(&self) -> TriggerSettings {
        self.0.settings.lock().expect("settings").clone()
    }

    /// Starts (or restarts) a workflow's triggers. `history` (newest
    /// first) seeds each trigger's "last fired". Triggers that can't start
    /// (a bad cron expression, a missing folder, a port in use) are
    /// reported in their status; the others run.
    pub async fn enable(
        &self,
        workflow: Workflow,
        history: &[RunSummary],
    ) -> Result<WorkflowTriggers, TriggerError> {
        let _op = self.0.ops.lock().await;
        self.0.start(workflow, history, None, true).await
    }

    /// Picks up an edited workflow if its triggers are on. Runs started
    /// afterwards use the new graph; triggers restart only if their own
    /// settings changed.
    pub async fn update(&self, workflow: &Workflow) {
        let _op = self.0.ops.lock().await;
        let Some(active) = self.0.get(&workflow.id) else {
            return;
        };
        if active.signature == signature(workflow) {
            *active.workflow.lock().expect("workflow") = Arc::new(workflow.clone());
            {
                let mut status = active.status.lock().expect("status");
                for t in &mut status.triggers {
                    if let Some(n) = workflow.nodes.iter().find(|n| n.id == t.node) {
                        t.name = self.0.name_of(n);
                    }
                }
            }
            self.0.emit(&active);
            return;
        }
        // Its triggers changed. An edit in progress may not validate yet;
        // runs report that when they fire, so the triggers stay on.
        let previous = active.status.lock().expect("status").clone();
        if self
            .0
            .start(workflow.clone(), &[], Some(previous), false)
            .await
            .is_err()
        {
            // Its last trigger was removed: nothing left to run.
            self.0.stop(&workflow.id).await;
            self.0
                .host
                .status_changed(&WorkflowTriggers::off(&workflow.id));
        }
    }

    /// Stops a workflow's triggers. Runs already going finish.
    pub async fn disable(&self, workflow_id: &str) -> WorkflowTriggers {
        let _op = self.0.ops.lock().await;
        self.0.stop(workflow_id).await;
        let off = WorkflowTriggers::off(workflow_id);
        self.0.host.status_changed(&off);
        off
    }

    pub fn status(&self, workflow_id: &str) -> WorkflowTriggers {
        match self.0.get(workflow_id) {
            Some(a) => a.status.lock().expect("status").clone(),
            None => WorkflowTriggers::off(workflow_id),
        }
    }

    /// Every enabled workflow's status.
    pub fn statuses(&self) -> Vec<WorkflowTriggers> {
        let active: Vec<Arc<Active>> = self
            .0
            .active
            .lock()
            .expect("active")
            .values()
            .cloned()
            .collect();
        active
            .iter()
            .map(|a| a.status.lock().expect("status").clone())
            .collect()
    }

    /// Changes the webhook port; enabled workflows with webhooks restart
    /// on the new one.
    pub async fn set_settings(&self, settings: TriggerSettings) {
        let _op = self.0.ops.lock().await;
        let changed = {
            let mut s = self.0.settings.lock().expect("settings");
            let changed = s.webhook_port != settings.webhook_port;
            *s = settings;
            changed
        };
        if !changed {
            return;
        }
        self.0.web.stop().await;
        let with_hooks: Vec<Arc<Active>> = self
            .0
            .active
            .lock()
            .expect("active")
            .values()
            .filter(|a| a.signature.iter().any(|(_, k, _)| k == WEBHOOK))
            .cloned()
            .collect();
        for active in with_hooks {
            let wf = (*active.workflow.lock().expect("workflow"))
                .as_ref()
                .clone();
            let previous = active.status.lock().expect("status").clone();
            let _ = self.0.start(wf, &[], Some(previous), false).await;
        }
    }

    /// What a trigger node would do with `config` in `workflow_id`, for
    /// the Inspector (next times, URL, folder, or what's wrong).
    pub async fn preview(&self, workflow_id: &str, kind: &str, config: &Value) -> TriggerPreview {
        let mut p = TriggerPreview {
            next_runs: Vec::new(),
            url: None,
            folder: None,
            error: None,
        };
        match kind {
            SCHEDULE => match cron_of(config) {
                Ok(spec) => {
                    p.next_runs = spec
                        .upcoming(self.0.clock.now(), schedule::UPCOMING)
                        .iter()
                        .map(|t| t.timestamp_millis())
                        .collect();
                    if p.next_runs.is_empty() {
                        p.error = Some("This expression never matches".into());
                    }
                }
                Err(e) => p.error = Some(e),
            },
            WEBHOOK => {
                let path = webhook::route_path(config["path"].as_str().unwrap_or(""), workflow_id);
                let port = match self.0.web.port().await {
                    Some(p) => p,
                    None => self.settings().webhook_port,
                };
                p.url = Some(webhook::url(port, &path));
            }
            FILE_WATCH => match WatchSpec::parse(config) {
                Ok(spec) => p.folder = Some(spec.shown),
                Err(e) => p.error = Some(e),
            },
            _ => {}
        }
        p
    }

    /// Stops everything (the app is quitting).
    pub async fn shutdown(&self) {
        let _op = self.0.ops.lock().await;
        let ids: Vec<String> = self
            .0
            .active
            .lock()
            .expect("active")
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.0.stop(&id).await;
        }
        self.0.web.stop().await;
    }
}

fn cron_of(config: &Value) -> Result<CronSpec, String> {
    CronSpec::parse(
        config["cron"].as_str().unwrap_or(""),
        config["timezone"].as_str().unwrap_or("local"),
    )
}

impl Inner {
    fn get(&self, workflow_id: &str) -> Option<Arc<Active>> {
        self.active
            .lock()
            .expect("active")
            .get(workflow_id)
            .cloned()
    }

    fn name_of(&self, node: &flow_core::Node) -> String {
        node.label
            .clone()
            .filter(|l| !l.trim().is_empty())
            .or_else(|| self.labels.get(&node.kind).cloned())
            .unwrap_or_else(|| node.kind.clone())
    }

    /// Tells the host, unless this workflow has since been disabled or
    /// restarted (then the status is stale).
    fn emit(&self, active: &Arc<Active>) {
        let current = self
            .get(&active.status.lock().expect("status").workflow_id)
            .is_some_and(|a| Arc::ptr_eq(&a, active));
        if current {
            let status = active.status.lock().expect("status").clone();
            self.host.status_changed(&status);
        }
    }

    async fn stop(&self, workflow_id: &str) {
        let removed = self.active.lock().expect("active").remove(workflow_id);
        if let Some(a) = removed {
            a.cancel.cancel();
        }
        self.web.remove_workflow(workflow_id);
        if self.web.is_empty() {
            self.web.stop().await;
        }
    }

    async fn start(
        self: &Arc<Self>,
        workflow: Workflow,
        history: &[RunSummary],
        previous: Option<WorkflowTriggers>,
        check: bool,
    ) -> Result<WorkflowTriggers, TriggerError> {
        let nodes: Vec<&flow_core::Node> = workflow
            .nodes
            .iter()
            .filter(|n| is_background(&n.kind))
            .collect();
        if nodes.is_empty() {
            return Err(TriggerError::NoTriggers);
        }
        if check {
            self.engine
                .check(&workflow)
                .map_err(|e| TriggerError::Invalid(e.0.join("\n")))?;
        }
        self.stop(&workflow.id).await;

        let carried = |node: &str| {
            previous
                .as_ref()
                .and_then(|p| p.triggers.iter().find(|t| t.node == node))
        };
        let mut statuses = Vec::with_capacity(nodes.len());
        for n in &nodes {
            let mut s = TriggerStatus {
                node: n.id.clone(),
                kind: n.kind.clone(),
                name: self.name_of(n),
                state: TriggerState::Active,
                error: None,
                next_runs: Vec::new(),
                url: None,
                folder: None,
                last_fired: None,
                last_run: None,
                last_status: None,
                fired: 0,
            };
            if let Some(prev) = carried(&n.id) {
                s.last_fired = prev.last_fired;
                s.last_run = prev.last_run.clone();
                s.last_status = prev.last_status;
                s.fired = prev.fired;
            } else if let Some(run) = history
                .iter()
                .find(|r| r.trigger.as_ref().is_some_and(|t| t.node == n.id))
            {
                s.last_fired = Some(run.started_at);
                s.last_run = Some(run.id.clone());
                s.last_status = Some(run.status);
            }
            statuses.push(s);
        }

        let cancel = CancellationToken::new();
        let mut watchers = Vec::new();
        let mut schedules = Vec::new();
        let port = self.settings.lock().expect("settings").webhook_port;
        for (n, s) in nodes.iter().zip(statuses.iter_mut()) {
            let started: Result<(), String> = match n.kind.as_str() {
                SCHEDULE => cron_of(&n.config).map(|spec| {
                    s.next_runs = spec
                        .upcoming(self.clock.now(), schedule::UPCOMING)
                        .iter()
                        .map(|t| t.timestamp_millis())
                        .collect();
                    schedules.push((n.id.clone(), spec));
                }),
                WEBHOOK => {
                    let path =
                        webhook::route_path(n.config["path"].as_str().unwrap_or(""), &workflow.id);
                    match self
                        .web
                        .add(&path, Route::from_config(&workflow.id, &n.id, &n.config))
                    {
                        Ok(()) => match self.web.ensure(Arc::downgrade(self), port).await {
                            Ok(bound) => {
                                s.url = Some(webhook::url(bound, &path));
                                Ok(())
                            }
                            Err(e) => {
                                s.url = Some(webhook::url(port, &path));
                                Err(e)
                            }
                        },
                        Err(e) => Err(e),
                    }
                }
                FILE_WATCH => WatchSpec::parse(&n.config).and_then(|spec| {
                    s.folder = Some(spec.shown.clone());
                    let hub = Arc::downgrade(self);
                    let (wf, node) = (workflow.id.clone(), n.id.clone());
                    let folder = spec.shown.clone();
                    let watcher = watch::start(spec, cancel.clone(), move |changes| {
                        let Some(hub) = hub.upgrade() else {
                            return;
                        };
                        let detail = match changes.as_slice() {
                            [one] => format!("{} {}", one.kind, one.name),
                            many => format!("{} files changed", many.len()),
                        };
                        let event = flow_nodes::nodes::file_event(&folder, &changes);
                        let _ = hub.fire(&wf, &node, event, detail);
                    })?;
                    watchers.push(watcher);
                    Ok(())
                }),
                _ => Ok(()),
            };
            if let Err(e) = started {
                s.state = TriggerState::Error;
                s.error = Some(e);
            }
        }

        let status = WorkflowTriggers {
            workflow_id: workflow.id.clone(),
            enabled: true,
            triggers: statuses,
            running: 0,
        };
        let active = Arc::new(Active {
            signature: signature(&workflow),
            workflow: Mutex::new(Arc::new(workflow)),
            status: Mutex::new(status.clone()),
            cancel: cancel.clone(),
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_RUNS)),
            _watchers: watchers,
        });
        self.active
            .lock()
            .expect("active")
            .insert(status.workflow_id.clone(), active.clone());

        for (node, spec) in schedules {
            let hub = Arc::downgrade(self);
            let weak_active = Arc::downgrade(&active);
            let wf = status.workflow_id.clone();
            let clock = self.clock.clone();
            let spec2 = spec.clone();
            tokio::spawn(schedule::run(spec, clock, cancel.clone(), move |tick| {
                let (Some(hub), Some(active)) = (hub.upgrade(), weak_active.upgrade()) else {
                    return;
                };
                match tick {
                    Tick::Upcoming(times) => {
                        active.update(&node, |s| {
                            s.next_runs = times.iter().map(|t| t.timestamp_millis()).collect();
                        });
                        hub.emit(&active);
                    }
                    Tick::Exhausted => {
                        active.update(&node, |s| {
                            s.next_runs.clear();
                            s.error = Some("This expression never matches again".into());
                        });
                        hub.emit(&active);
                    }
                    Tick::Fire { at, late } => {
                        let detail = if late {
                            format!("{} (late: the computer was asleep)", spec2.expr)
                        } else {
                            spec2.expr.clone()
                        };
                        let _ = hub.fire(&wf, &node, spec2.event(at, late), detail);
                    }
                }
            }));
        }
        self.host.status_changed(&status);
        Ok(status)
    }

    /// Starts a run for a trigger event.
    pub(crate) fn fire(
        self: &Arc<Self>,
        workflow_id: &str,
        node: &str,
        input: Value,
        detail: String,
    ) -> Result<Fired, FireError> {
        let active = self.get(workflow_id).ok_or(FireError::Disabled)?;
        let Ok(permit) = active.permits.clone().try_acquire_owned() else {
            active.update(node, |s| {
                s.error = Some("Skipped an event: too many runs in progress".into());
            });
            self.emit(&active);
            return Err(FireError::Busy);
        };
        let workflow = active.workflow.lock().expect("workflow").clone();
        let kind = workflow
            .nodes
            .iter()
            .find(|n| n.id == node)
            .map(|n| n.kind.clone())
            .ok_or(FireError::Disabled)?;

        let recorder =
            Recorder::new((*workflow).clone(), input.clone(), None).triggered_by(RunTrigger {
                kind,
                node: node.into(),
                detail,
            });
        let recorder = Mutex::new(Some(recorder));
        let (done_tx, done_rx) = oneshot::channel();
        let done_tx = Mutex::new(Some(done_tx));
        let host = self.host.clone();
        let sink = Arc::new(move |event: RunEvent| {
            let Ok(mut slot) = recorder.lock() else {
                return;
            };
            if let Some(r) = slot.as_mut() {
                r.apply(&event);
            }
            if matches!(event, RunEvent::RunFinished { .. })
                && let Some(record) = slot.take().map(Recorder::finish)
            {
                host.run_finished(&record);
                if let Some(tx) = done_tx.lock().ok().and_then(|mut t| t.take()) {
                    let _ = tx.send(record);
                }
            }
        });
        let options = RunOptions {
            trigger: Some(node.into()),
            ..Default::default()
        };
        let handle = match self.engine.start_with(&workflow, input, options, sink) {
            Ok(h) => h,
            Err(e) => {
                let msg = format!("Couldn't start a run: {}", e.0.join("; "));
                active.update(node, |s| s.error = Some(msg.clone()));
                self.emit(&active);
                return Err(FireError::Invalid(msg));
            }
        };
        let run_id = handle.run_id.clone();
        active.update(node, |s| {
            s.fired += 1;
            s.last_fired = Some(now_ms());
            s.last_run = Some(run_id.clone());
            s.last_status = None;
            if s.state == TriggerState::Active {
                s.error = None;
            }
        });
        active.status.lock().expect("status").running += 1;
        self.emit(&active);

        let hub = Arc::downgrade(self);
        let (node, id) = (node.to_string(), run_id.clone());
        tokio::spawn(async move {
            let status = handle.wait().await;
            drop(permit);
            {
                let mut s = active.status.lock().expect("status");
                s.running = s.running.saturating_sub(1);
            }
            active.update(&node, |s| {
                if s.last_run.as_deref() == Some(id.as_str()) {
                    s.last_status = Some(status);
                }
            });
            if let Some(hub) = hub.upgrade() {
                hub.emit(&active);
            }
        });
        Ok(Fired {
            run_id,
            done: done_rx,
        })
    }
}

impl Active {
    fn update(&self, node: &str, f: impl FnOnce(&mut TriggerStatus)) {
        let mut status = self.status.lock().expect("status");
        if let Some(t) = status.triggers.iter_mut().find(|t| t.node == node) {
            f(t);
        }
    }
}

impl TriggerHub {
    /// The webhook server's port, while it is listening.
    pub async fn webhook_port(&self) -> Option<u16> {
        self.0.web.port().await
    }
}
