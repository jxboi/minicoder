//! Triggers: start workflow runs on a cron schedule, from a local webhook,
//! or when files change. A [`TriggerHub`] owns every enabled workflow's
//! triggers. Enabling a workflow starts its Schedule, Webhook, Form and
//! File watcher nodes; each event becomes a run through `flow-engine`, recorded
//! with what started it, and handed to the [`TriggerHost`] (which saves it
//! to the run history). Everything runs while the app is open.

pub mod admission;
mod form;
mod html;
pub mod schedule;
pub mod testing;
mod waits;
mod watch;
mod webhook;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use flow_core::Workflow;
use flow_engine::{RunOptions, RunRecord, RunStatus, RunSummary, RunTrigger};
use flow_runtime::{RunRequest, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Semaphore, oneshot};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use schedule::Tick;
pub use schedule::{Clock, CronSpec, SystemClock};
use watch::WatchSpec;
pub use watch::expand_home;
pub use webhook::{AFTER_RUN_TIMEOUT, Route, SECRET_HEADER, route_path, url as webhook_url};

pub use flow_nodes::kinds::{FILE_WATCH, FORM, LIST_CHANGED, MINI_APP, SCHEDULE, WEBHOOK};
pub use form::{FormRoute, url as form_url};

/// Node kinds the hub starts. (Manual triggers only run from the editor.)
/// A **Mini app submitted** node listens for nothing itself: the app hands
/// the hub each new record's run ([`TriggerHub::fire`]); nor does **List
/// changed**, whose runs the app hands over for each list change.
pub fn is_background(kind: &str) -> bool {
    matches!(
        kind,
        SCHEDULE | WEBHOOK | FORM | FILE_WATCH | MINI_APP | LIST_CHANGED
    )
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
    #[error(
        "This workflow has no Schedule, Webhook, Form, File watcher or Mini app submitted trigger to turn on"
    )]
    NoTriggers,
}

/// The app side: where finished runs and status changes go.
pub trait TriggerHost: Send + Sync + 'static {
    /// A trigger-started run finished. It is already in the runtime's
    /// history; this is for telling the UI.
    fn run_finished(&self, record: &RunRecord);
    /// A workflow's triggers changed state (enabled, fired, finished…).
    fn status_changed(&self, status: &WorkflowTriggers);
}

/// Asked before each trigger event becomes a run: `Some(reason)` refuses
/// it. The app uses it to check, in the database, whether another process
/// (the background runner) now owns the workflow's triggers, even while
/// this hub still has them on.
pub type Admission = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Why a trigger event didn't become a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FireError {
    /// Too many runs going.
    Busy,
    /// The workflow was disabled.
    Disabled,
    /// The [`Admission`] check refused it.
    Refused(String),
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
    runtime: Runtime,
    host: Arc<dyn TriggerHost>,
    clock: Arc<dyn Clock>,
    labels: HashMap<String, String>,
    settings: Mutex<TriggerSettings>,
    active: Mutex<HashMap<String, Arc<Active>>>,
    /// Serializes enable / update / disable.
    ops: tokio::sync::Mutex<()>,
    pub(crate) web: webhook::Server,
    /// Signs approval links; see [`TriggerHub::set_link_secret`].
    link_secret: Mutex<Vec<u8>>,
    /// How long the server stays up after the last wait closes, so a link
    /// opened twice, or the next wait of the same run, still finds it.
    linger: Mutex<Duration>,
    admission: Mutex<Option<Admission>>,
    /// How long a form set to respond with the result waits for its run.
    after_run: Mutex<Duration>,
}

/// Every enabled workflow's triggers. Cheap to clone.
#[derive(Clone)]
pub struct TriggerHub(Arc<Inner>);

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

impl TriggerHub {
    /// Runs start through `runtime`, which records and saves them. (An
    /// `Engine` converts to a runtime that keeps no history.)
    pub fn new(
        runtime: impl Into<Runtime>,
        host: Arc<dyn TriggerHost>,
        settings: TriggerSettings,
    ) -> Self {
        Self::with_clock(runtime, host, settings, Arc::new(SystemClock))
    }

    pub fn with_clock(
        runtime: impl Into<Runtime>,
        host: Arc<dyn TriggerHost>,
        settings: TriggerSettings,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let labels = flow_nodes::catalog()
            .into_iter()
            .map(|d| (d.kind, d.label))
            .collect();
        let hub = Self(Arc::new(Inner {
            runtime: runtime.into(),
            host,
            clock,
            labels,
            settings: Mutex::new(settings),
            active: Mutex::default(),
            ops: tokio::sync::Mutex::new(()),
            web: webhook::Server::default(),
            link_secret: Mutex::new(Vec::new()),
            linger: Mutex::new(Duration::from_secs(60)),
            admission: Mutex::new(None),
            after_run: Mutex::new(AFTER_RUN_TIMEOUT),
        }));
        // The server listens while any run waits, for approval links and
        // Wait for webhook nodes.
        let weak = Arc::downgrade(&hub.0);
        hub.0.runtime.waits().subscribe(move |_| {
            if let (Some(inner), Ok(rt)) = (weak.upgrade(), tokio::runtime::Handle::try_current()) {
                rt.spawn(async move { inner.serve_waits().await });
            }
        });
        hub
    }

    /// The key approval links are signed with. Keep it across restarts
    /// (the app keeps it in the keychain) so links stay valid; until it is
    /// set, links are signed with a key made up at startup.
    pub fn set_link_secret(&self, secret: &[u8]) {
        *self.0.link_secret.lock().expect("link secret") = secret.to_vec();
    }

    /// Checks every trigger event before it becomes a run; see
    /// [`Admission`].
    pub fn set_admission(&self, admission: Admission) {
        *self.0.admission.lock().expect("admission") = Some(admission);
    }

    /// How long a form that responds with the result waits for its run
    /// before showing the follow-up message ([`AFTER_RUN_TIMEOUT`] by
    /// default).
    pub fn set_after_run_timeout(&self, limit: Duration) {
        *self.0.after_run.lock().expect("after run") = limit;
    }

    /// How long the server stays up once nothing waits (a minute by
    /// default).
    pub fn set_wait_linger(&self, linger: Duration) {
        *self.0.linger.lock().expect("linger") = linger;
    }

    /// The approval link for wait `key` of `run_id`, while the server is
    /// listening.
    pub async fn approval_url(&self, run_id: &str, key: &str) -> Option<String> {
        if flow_core::run::Wait::is_notion_write_key(key) {
            return None;
        }
        let port = self.0.web.port().await?;
        Some(format!(
            "http://127.0.0.1:{port}{}",
            waits::approval_path(&self.0.link_secret(), run_id, key)
        ))
    }

    /// The answer link (a form) for Wait for answers wait `key` of
    /// `run_id`, while the server is listening.
    pub async fn answer_url(&self, run_id: &str, key: &str) -> Option<String> {
        let port = self.0.web.port().await?;
        Some(format!(
            "http://127.0.0.1:{port}{}",
            waits::answer_path(&self.0.link_secret(), run_id, key)
        ))
    }

    /// Where a Wait for webhook node waiting for `correlation` takes its
    /// request, while the server is listening.
    pub async fn wait_url(&self, correlation: &str) -> Option<String> {
        let port = self.0.web.port().await?;
        Some(format!("http://127.0.0.1:{port}/wait/{correlation}"))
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
        if !self.0.runtime.waits().open().is_empty() {
            let _ = self
                .0
                .web
                .ensure(Arc::downgrade(&self.0), settings_port(&self.0))
                .await;
        }
        let with_hooks: Vec<Arc<Active>> = self
            .0
            .active
            .lock()
            .expect("active")
            .values()
            .filter(|a| {
                a.signature
                    .iter()
                    .any(|(_, k, _)| k == WEBHOOK || k == FORM)
            })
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
            FORM => {
                let path = webhook::route_path(config["path"].as_str().unwrap_or(""), workflow_id);
                let port = match self.0.web.port().await {
                    Some(p) => p,
                    None => self.settings().webhook_port,
                };
                p.url = Some(form::url(port, &path));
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

fn settings_port(inner: &Inner) -> u16 {
    inner.settings.lock().expect("settings").webhook_port
}

fn cron_of(config: &Value) -> Result<CronSpec, String> {
    CronSpec::parse(
        config["cron"].as_str().unwrap_or(""),
        config["timezone"].as_str().unwrap_or("local"),
    )
}

impl Inner {
    /// A node's config in an enabled workflow, as it is now.
    pub(crate) fn node_config(&self, workflow_id: &str, node: &str) -> Option<Value> {
        let active = self.get(workflow_id)?;
        let workflow = active.workflow.lock().expect("workflow").clone();
        workflow
            .nodes
            .iter()
            .find(|n| n.id == node)
            .map(|n| n.config.clone())
    }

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
        if self.web.is_empty() && self.runtime.waits().open().is_empty() {
            self.web.stop().await;
        }
    }

    pub(crate) fn after_run_timeout(&self) -> Duration {
        *self.after_run.lock().expect("after run")
    }

    pub(crate) fn link_secret(&self) -> Vec<u8> {
        let mut secret = self.link_secret.lock().expect("link secret");
        if secret.is_empty() {
            *secret = uuid::Uuid::new_v4()
                .as_bytes()
                .iter()
                .chain(uuid::Uuid::new_v4().as_bytes())
                .copied()
                .collect();
        }
        secret.clone()
    }

    /// Listens while a wait is open; stops once none is and no workflow
    /// has a webhook.
    async fn serve_waits(self: Arc<Self>) {
        if self.runtime.waits().open().is_empty() {
            let linger = *self.linger.lock().expect("linger");
            tokio::time::sleep(linger).await;
        }
        let _op = self.ops.lock().await;
        if !self.runtime.waits().open().is_empty() {
            let port = self.settings.lock().expect("settings").webhook_port;
            if let Err(e) = self.web.ensure(Arc::downgrade(&self), port).await {
                eprintln!("approval links and webhook waits are unavailable: {e}");
            }
        } else if self.web.is_empty() {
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
            self.runtime
                .engine()
                .check(&workflow)
                .map_err(|e| TriggerError::Invalid(e.0.join("\n")))?;
            // A schedule that can't be read would never fire, so turning it
            // on would only look live. Edits to triggers already on (`update`)
            // skip this: they show the error on the trigger instead.
            let unreadable: Vec<String> = nodes
                .iter()
                .filter(|n| n.kind == SCHEDULE)
                .filter_map(|n| {
                    cron_of(&n.config)
                        .err()
                        .map(|e| format!("{}: {e}", self.name_of(n)))
                })
                .collect();
            if !unreadable.is_empty() {
                return Err(TriggerError::Invalid(format!(
                    "Fix the schedule before turning triggers on. {}",
                    unreadable.join("\n")
                )));
            }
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
                FORM => {
                    let path =
                        webhook::route_path(n.config["path"].as_str().unwrap_or(""), &workflow.id);
                    let route = FormRoute {
                        workflow: workflow.id.clone(),
                        node: n.id.clone(),
                    };
                    match self.web.add_form(&path, route) {
                        Ok(()) => match self.web.ensure(Arc::downgrade(self), port).await {
                            Ok(bound) => {
                                s.url = Some(form::url(bound, &path));
                                Ok(())
                            }
                            Err(e) => {
                                self.web.remove_form(&path, &workflow.id, &n.id);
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
        let admission = self.admission.lock().expect("admission").clone();
        if let Some(reason) = admission.and_then(|check| check(workflow_id)) {
            active.update(node, |s| s.error = Some(reason.clone()));
            self.emit(&active);
            return Err(FireError::Refused(reason));
        }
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

        let request = RunRequest::new((*workflow).clone(), input)
            .with_options(RunOptions {
                trigger: Some(node.into()),
                ..Default::default()
            })
            .triggered_by(RunTrigger {
                kind,
                node: node.into(),
                detail,
                parent: None,
            });
        let started = match self.runtime.start(request, Arc::new(|_| {})) {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("Couldn't start a run: {}", e.0.join("; "));
                active.update(node, |s| s.error = Some(msg.clone()));
                self.emit(&active);
                return Err(FireError::Invalid(msg));
            }
        };
        let (done_tx, done_rx) = oneshot::channel();
        let run_id = started.run_id.clone();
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
        let host = self.host.clone();
        tokio::spawn(async move {
            let record = started.wait().await;
            drop(permit);
            let status = record.as_ref().map_or(RunStatus::Failed, |r| r.status);
            if let Some(record) = record {
                host.run_finished(&record);
                let _ = done_tx.send(record);
            }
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

impl std::fmt::Display for FireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("too many runs in progress"),
            Self::Disabled => f.write_str("its triggers are off"),
            Self::Refused(e) | Self::Invalid(e) => f.write_str(e),
        }
    }
}

impl TriggerHub {
    /// Starts a run of an enabled workflow's trigger `node` with `input`,
    /// as the trigger's own events do (the same admission check and run
    /// limit). Answers the run's id. The app starts **Mini app submitted**
    /// runs this way.
    pub fn fire(
        &self,
        workflow_id: &str,
        node: &str,
        input: Value,
        detail: String,
    ) -> Result<String, FireError> {
        self.0
            .fire(workflow_id, node, input, detail)
            .map(|fired| fired.run_id)
    }

    /// The webhook server's port, while it is listening.
    pub async fn webhook_port(&self) -> Option<u16> {
        self.0.web.port().await
    }
}
