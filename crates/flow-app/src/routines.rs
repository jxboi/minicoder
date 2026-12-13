//! Published routines (docs/PUBLISHED-ROUTINES-PLAN.md, Phases 1–7).
//!
//! [`publish`] checks a workflow's draft and stores it as the workflow's
//! next immutable revision, making that the active one. From then on the
//! background [`Runner`] owns the workflow's schedules: it admits each due
//! time into the run queue (with a new run id and the active revision,
//! pinned), claims queued runs and dispatches the pinned revision through
//! the [`Runtime`]. The editor's hub stops admitting work for a published
//! workflow (see [`crate::triggers::guard`]), and edits stay drafts until
//! the next publish.
//!
//! Phases 4 and 5: with [`RoutineSettings::published_webhooks`] on (the
//! default), the runner also serves published Webhook triggers on its own
//! port ([`flow_trigger::admission`]). Each request is saved (its event,
//! the pinned revision and a queued run, in one transaction) before it is
//! answered, so an acknowledged request runs even if the runner stops
//! first; a routine with [`RoutineSettings::queue_capacity`] runs waiting
//! or going answers 429. A Webhook with a delivery-id header requires it,
//! and a retry with an id it admitted within [`DEDUP_WINDOW`] gets the
//! first delivery's run back instead of a new one.
//!
//! Phase 7: a workflow with saved tests publishes only the draft snapshot
//! they passed on, and only while the draft and tests are still the ones
//! checked ([`publish_checked`]).
//!
//! MINI-APPS-PLAN Phase 5: the runner also serves published mini apps at
//! `/apps/<slug>` (and, with [`RoutineSettings::local_network`], on the
//! computer's network address, for those pages only). A page submission
//! adds a record; each record (from any source) owes a run to every
//! published routine whose **Mini app submitted** listens to its app,
//! written with the record, which the runner admits into the queue keyed
//! by record ([`Runner::admit_starts`]), so a restart never queues one
//! twice. The runner runs while any mini app is published, not only while
//! a routine is active.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use flow_core::Workflow;
use flow_core::run::{RunRecord, RunStatus, RunSummary, RunTrigger};
use flow_engine::{Engine, RunOptions};
use flow_nodes::kinds::{DISPLAY, FORM, MANUAL, SCHEDULE, WEBHOOK};
use flow_runtime::{RunRequest, Runtime};
use flow_store::routines::{
    Admission, Admitted, CheckedPublish, DeliveryKey, QueuedRun, Recovered, Revision,
};
use flow_trigger::admission::{
    AdmissionServer, Admit, Admitter, AppAdded, Delivery, PublishedApp, PublishedForm,
};
use flow_trigger::schedule::LATE_AFTER;
use flow_trigger::{Clock, CronSpec, Route, SystemClock, route_path};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, Semaphore, oneshot};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::cases::{self, CaseDraft, NewCase, TestCase, TestReport};
use crate::supervisor::{AgentStatus, Supervisor};
use crate::{AppResult, Db};

pub use flow_store::routines::{Published, QueueState, RunnerLock};

const TRANSFORM: &str = "data.transform";
const IF: &str = "logic.if";
/// The sandboxed Rhai executor (`flow_nodes::nodes::Code`): no file
/// system, network, processes or module imports, and bounded operations,
/// time, memory and call depth. Its only effects are its output and log
/// lines, so it may run unattended.
const CODE: &str = "logic.code";

/// The node kinds a published routine may use in this release: what
/// Singapore Shift Brief (schedule, manual, transform, Display) and
/// Shipment Intake (webhook, code, if) need. Everything else stays in the
/// editor until the runner can run it unattended: Call workflow, AI and
/// its tools, HTTP, files, plugins and approvals (see the plan's later
/// phases).
pub const ALLOWED_KINDS: &[&str] = &[
    SCHEDULE,
    WEBHOOK,
    FORM,
    MANUAL,
    TRANSFORM,
    CODE,
    IF,
    DISPLAY,
    GITHUB_ISSUES,
    ISSUE_SUMMARY,
    ISSUE_LABELS,
    OUTLOOK_MAIL,
    GMAIL_MAIL,
    NOTION_QUERY,
    MINI_APP_SUMMARY,
    MINI_APP_SUBMITTED,
    MINI_APP_ADD,
    MINI_APP_EMAIL,
    MINI_APP_FIND,
    LIST_CHANGED,
    LIST_ADD,
    LIST_REMOVE,
    LIST_CHECK,
    LIST_MEMBERS,
    LIST_EMAIL,
];

/// **List changed** (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2): each change to
/// a list admits a run of the routine, written with the change.
pub const LIST_CHANGED: &str = flow_nodes::kinds::LIST_CHANGED;
/// **Add to list**, **Remove from list**, **Is on list**, **List members**:
/// the local store only.
pub const LIST_ADD: &str = flow_nodes::kinds::LIST_ADD;
pub const LIST_REMOVE: &str = flow_nodes::kinds::LIST_REMOVE;
pub const LIST_CHECK: &str = flow_nodes::kinds::LIST_CHECK;
pub const LIST_MEMBERS: &str = flow_nodes::kinds::LIST_MEMBERS;
/// **Email list members**: one email per member and node, through the
/// outbox's limits. Publishing binds its connection and list.
pub const LIST_EMAIL: &str = flow_nodes::kinds::LIST_EMAIL;

/// **Find records** (docs/MINI-APPS-PLAN.md, Phase 4): reads a mini app's
/// records from the local store, such as an earlier sign-up from the same
/// email.
pub const MINI_APP_FIND: &str = flow_nodes::kinds::MINI_APP_FIND;

/// **Mini app submitted** (docs/MINI-APPS-PLAN.md, Phase 5): each new
/// record of its app, from the published page or anywhere else, admits a
/// run of the routine.
pub const MINI_APP_SUBMITTED: &str = flow_nodes::kinds::MINI_APP;

/// **Add to mini app** (Phase 5): adds a record through the same checks
/// as the page, in the local store.
pub const MINI_APP_ADD: &str = flow_nodes::kinds::MINI_APP_ADD;

/// **Email the patron** (Phase 3b, published from Phase 5): one email per
/// record and node, only to the record's own Email field, through the
/// outbox's limits. Publishing binds its connection and mini app.
pub const MINI_APP_EMAIL: &str = flow_nodes::kinds::MINI_APP_EMAIL;

/// **Mini app summary** (docs/MINI-APPS-PLAN.md, Phase 1c): reads counts
/// from the local store, so a daily summary can run unattended.
pub const MINI_APP_SUMMARY: &str = flow_nodes::nodes::mini_app::SUMMARY_KIND;

/// **Read Outlook folder** (docs/EMAIL-CONNECTOR-PLAN.md, Phase 1): a
/// metadata read whose connection, account and folder are fixed in the
/// published revision ([`Binding`]).
pub const OUTLOOK_MAIL: &str = flow_nodes::nodes::outlook::KIND;

const OUTLOOK: &str = "Outlook";

/// **Read Gmail label** (docs/EMAIL-CONNECTOR-PLAN.md, Phase 6): like
/// [`OUTLOOK_MAIL`], bound to an account and a label.
pub const GMAIL_MAIL: &str = flow_nodes::nodes::gmail::KIND;

const GMAIL: &str = "Gmail";

/// The mail-reading kinds, whose runs mark replies and commit sync state.
pub const MAIL_KINDS: &[&str] = &[OUTLOOK_MAIL, GMAIL_MAIL];

/// **Read Notion database** (docs/NOTION-CONNECTOR-PLAN.md, Phase 1): a
/// read whose connection, workspace and data source are fixed in the
/// published revision ([`Binding`]).
pub const NOTION_QUERY: &str = flow_nodes::nodes::notion::KIND;

const NOTION: &str = "Notion";

/// **List GitHub issues** (docs/GITHUB-ISSUES-DIGEST-PLAN.md, Phase 1):
/// a read whose repository and connection are fixed in the published
/// revision ([`Binding`]), so a run's input can't redirect it.
pub const GITHUB_ISSUES: &str = flow_nodes::nodes::github::KIND;

/// **Summarize issues** (the plan's Phase 2): an optional model call with
/// a per-run budget; publishing shows the model and the budget.
pub const ISSUE_SUMMARY: &str = flow_nodes::nodes::issue_summary::KIND;

/// **Suggest labels** (the plan's Phase 4): a budgeted model call whose
/// proposals the author approves; publishing shows the model, the budget
/// and, with label writing on, the repository it may add labels to.
pub const ISSUE_LABELS: &str = flow_nodes::nodes::issue_labels::KIND;

/// Nodes that reach an outside service. A saved test replays what they
/// returned in the run it was saved from, so it never reaches out.
pub const RECORDED_KINDS: &[&str] = &[
    GITHUB_ISSUES,
    ISSUE_SUMMARY,
    ISSUE_LABELS,
    OUTLOOK_MAIL,
    GMAIL_MAIL,
    NOTION_QUERY,
    MINI_APP_EMAIL,
    LIST_EMAIL,
];

const GITHUB: &str = "GitHub";

/// What a published routine may reach outside Minicoder: one per node
/// that reads an outside service, as publishing shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Binding {
    pub node: String,
    pub label: String,
    /// The service, e.g. `GitHub`.
    pub service: String,
    /// The connection's name (Settings → Connections).
    pub connection: String,
    /// What it reads, e.g. `owner/name`.
    pub resource: String,
    /// `read`: the routine can't change anything there. `labels`: it
    /// adds labels the author approves, one issue at a time. Otherwise
    /// the spending limit, e.g. `up to $0.05 a run`.
    pub permission: String,
}

/// The outside reads (and approved writes) a workflow is bound to, in
/// node order. Nodes whose config doesn't bind (no repository yet) are left
/// out; [`check`] says why.
pub fn bindings(workflow: &Workflow) -> Vec<Binding> {
    workflow
        .nodes
        .iter()
        .flat_map(|n| {
            let mut out: Vec<Binding> = model_binding(n).into_iter().collect();
            if n.kind == ISSUE_LABELS
                && flow_nodes::nodes::issue_labels::writes(&n.config)
                && let Ok((connection, repository)) = flow_nodes::nodes::github::binding(&n.config)
            {
                out.push(Binding {
                    node: n.id.clone(),
                    label: n.label.clone().unwrap_or_else(|| n.id.clone()),
                    service: GITHUB.into(),
                    connection,
                    resource: repository,
                    permission: "labels".into(),
                });
            }
            out
        })
        .collect()
}

/// A node's read binding, or its model's budget.
fn model_binding(n: &flow_core::Node) -> Option<Binding> {
    let label = n.label.clone().unwrap_or_else(|| n.id.clone());
    if n.kind == GITHUB_ISSUES {
        let (connection, repository) = flow_nodes::nodes::github::binding(&n.config).ok()?;
        Some(Binding {
            node: n.id.clone(),
            label,
            service: GITHUB.into(),
            connection,
            resource: repository,
            permission: "read".into(),
        })
    } else if n.kind == OUTLOOK_MAIL {
        let b = flow_nodes::nodes::outlook::binding(&n.config).ok()?;
        Some(Binding {
            node: n.id.clone(),
            label,
            service: OUTLOOK.into(),
            connection: b.connection,
            resource: if b.account.is_empty() {
                b.folder_name
            } else {
                format!("{} · {}", b.account, b.folder_name)
            },
            permission: "read".into(),
        })
    } else if n.kind == GMAIL_MAIL {
        let b = flow_nodes::nodes::gmail::binding(&n.config).ok()?;
        Some(Binding {
            node: n.id.clone(),
            label,
            service: GMAIL.into(),
            connection: b.connection,
            resource: if b.account.is_empty() {
                b.label_name
            } else {
                format!("{} · {}", b.account, b.label_name)
            },
            permission: "read".into(),
        })
    } else if n.kind == NOTION_QUERY {
        let b = flow_nodes::nodes::notion::binding(&n.config).ok()?;
        Some(Binding {
            node: n.id.clone(),
            label,
            service: NOTION.into(),
            connection: b.connection,
            resource: if b.workspace_name.is_empty() {
                b.data_source_name
            } else {
                format!("{} · {}", b.workspace_name, b.data_source_name)
            },
            permission: "read".into(),
        })
    } else if n.kind == LIST_EMAIL {
        let text = |key: &str| {
            n.config[key]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let (connection, list) = (text("connection"), text("list"));
        if connection.is_empty() || list.is_empty() {
            return None;
        }
        Some(Binding {
            node: n.id.clone(),
            label,
            service: OUTLOOK.into(),
            connection,
            resource: format!("emails {list} members"),
            permission: "send".into(),
        })
    } else if n.kind == MINI_APP_EMAIL {
        let text = |key: &str| {
            n.config[key]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let (connection, app) = (text("connection"), text("miniApp"));
        if connection.is_empty() || app.is_empty() {
            return None;
        }
        Some(Binding {
            node: n.id.clone(),
            label,
            service: OUTLOOK.into(),
            connection,
            resource: format!("emails {app} patrons"),
            permission: "send".into(),
        })
    } else if n.kind == ISSUE_SUMMARY || n.kind == ISSUE_LABELS {
        let text = |key: &str| n.config[key].as_str().unwrap_or_default().trim();
        let provider = match text("provider") {
            "" | "default" => "AI providers".to_string(),
            p => p.to_string(),
        };
        let model = match text("model") {
            "" => "default model".to_string(),
            m => m.to_string(),
        };
        Some(Binding {
            node: n.id.clone(),
            label,
            service: "AI model".into(),
            connection: provider,
            resource: model,
            permission: format!("up to ${} a run", max_cost(&n.config)),
        })
    } else {
        None
    }
}

/// A Summarize issues or Suggest labels node's per-run budget in USD.
fn max_cost(config: &serde_json::Value) -> f64 {
    config["maxCost"]
        .as_f64()
        .unwrap_or(flow_nodes::nodes::issue_summary::DEFAULT_MAX_COST)
}

/// Settings for published routines, kept in the data folder
/// (`routine-settings.json`), where the runner reads them as it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct RoutineSettings {
    /// The runner serves published Webhook triggers (on by default since
    /// Phase 5). While off, a workflow with a Webhook trigger can't be
    /// published and the runner listens on nothing.
    pub published_webhooks: bool,
    /// The runner's webhook port on 127.0.0.1. Not the editor's (Settings
    /// → Triggers): the app and the runner may both listen at once.
    pub webhook_port: u16,
    /// Runs a routine may have queued or going; a webhook request beyond
    /// that is answered 429 (with `Retry-After`) and not saved.
    pub queue_capacity: u32,
    /// Also serve published mini apps (`/apps/*`, nothing else) on the
    /// computer's address on the local network, for guests on the same
    /// Wi-Fi (MINI-APPS-PLAN Phase 5). Off by default: anyone on the
    /// network can open them, unencrypted.
    pub local_network: bool,
    /// A base URL the user set up themselves (a tunnel to the runner's
    /// port), for links and QR codes: `<base>/apps/<slug>`. Empty: none.
    pub public_url: String,
}

impl Default for RoutineSettings {
    fn default() -> Self {
        Self {
            published_webhooks: true,
            webhook_port: 8788,
            queue_capacity: 32,
            local_network: false,
            public_url: String::new(),
        }
    }
}

impl RoutineSettings {
    /// The settings file inside a data folder.
    pub const FILE: &'static str = "routine-settings.json";

    /// The settings saved in `data_dir`, or the defaults.
    pub fn read(data_dir: &Path) -> Self {
        crate::read_settings(Some(&data_dir.join(Self::FILE)))
    }
}

/// Where a runner reads its settings from, each time round.
pub type SettingsSource = Arc<dyn Fn() -> RoutineSettings + Send + Sync>;

/// How long the runner remembers a webhook delivery's id (Phase 5): a
/// retry with the same id, to the same webhook path, within 7 days of the
/// first delivery gets the first delivery's run instead of a new one.
/// Delivery keys are kept this long whatever happens to History or the
/// queue; after it, the same id is a new delivery. Senders retry for hours
/// to a few days (GitHub, Stripe), so a week covers them.
pub const DEDUP_WINDOW: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long a caller refused for a full queue is told to wait.
pub const FULL_RETRY_AFTER: Duration = Duration::from_secs(5);

/// Runs one routine may have going at once.
pub const MAX_CONCURRENT_RUNS: usize = flow_trigger::MAX_CONCURRENT_RUNS;

/// A runner stopped longer than this doesn't look further back for
/// missed times: what it missed is still one run.
pub const LOOKBACK: chrono::Duration = chrono::Duration::days(7);

/// Problems with the connections a workflow's bindings name: missing, or
/// not allowed to be sent to `github_api`, the API they read.
pub fn connection_problems(
    workflow: &Workflow,
    connections: &[flow_core::Connection],
    github_api: &str,
) -> Vec<String> {
    let host = flow_nodes::nodes::github::api_host(github_api);
    let mail = bindings(workflow)
        .into_iter()
        .filter(|b| b.service == OUTLOOK || b.service == GMAIL)
        .filter_map(|b| {
            let (kind, article) = if b.service == OUTLOOK {
                (flow_core::ConnectionKind::Microsoft, "an")
            } else {
                (flow_core::ConnectionKind::Google, "a")
            };
            let service = &b.service;
            match connections.iter().find(|c| c.name == b.connection) {
                None => Some(format!(
                    "“{}”: there's no connection named `{}` (Settings → Connections → Connect {service})",
                    b.label, b.connection
                )),
                Some(c) if c.kind != kind => Some(format!(
                    "“{}”: connection `{}` isn't {article} {service} connection; use Connect {service}",
                    b.label, b.connection
                )),
                Some(_) => None,
            }
        });
    let notion = bindings(workflow)
        .into_iter()
        .filter(|b| b.service == NOTION)
        .filter_map(
            |b| match connections.iter().find(|c| c.name == b.connection) {
                None => Some(format!(
                    "“{}”: there's no connection named `{}` (Settings → Connections → Connect Notion)",
                    b.label, b.connection
                )),
                Some(c) if c.kind != flow_core::ConnectionKind::Notion => Some(format!(
                    "“{}”: connection `{}` isn't a Notion connection; use Connect Notion",
                    b.label, b.connection
                )),
                Some(_) => None,
            },
        );
    bindings(workflow)
        .into_iter()
        .filter(|b| b.service == GITHUB)
        .filter_map(
            |b| match connections.iter().find(|c| c.name == b.connection) {
                None => Some(format!(
                    "“{}”: there's no connection named `{}` (Settings → Connections)",
                    b.label, b.connection
                )),
                Some(c) if !c.allows(&host) => Some(format!(
                    "“{}”: connection `{}` may only be sent to {}, not {host}",
                    b.label,
                    b.connection,
                    c.host_allowlist.join(", ")
                )),
                Some(_) => None,
            },
        )
        .chain(mail)
        .chain(notion)
        .collect()
}

/// What stops a draft from being published, one problem per line; `Ok`
/// if nothing does.
pub fn check(engine: &Engine, workflow: &Workflow, settings: &RoutineSettings) -> AppResult<()> {
    let mut problems = Vec::new();
    let mut paths = HashSet::new();
    let mut form_paths = HashSet::new();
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
        } else if node.kind == GITHUB_ISSUES
            && let Err(e) = flow_nodes::nodes::github::binding(&node.config)
        {
            problems.push(format!("“{name}”: {e}"));
        } else if node.kind == OUTLOOK_MAIL
            && let Err(e) = flow_nodes::nodes::outlook::binding(&node.config)
        {
            problems.push(format!("“{name}”: {e}"));
        } else if node.kind == GMAIL_MAIL
            && let Err(e) = flow_nodes::nodes::gmail::binding(&node.config)
        {
            problems.push(format!("“{name}”: {e}"));
        } else if node.kind == NOTION_QUERY
            && let Err(e) = flow_nodes::nodes::notion::binding(&node.config)
        {
            problems.push(format!("“{name}”: {e}"));
        } else if node.kind == ISSUE_LABELS
            && let Err(e) = flow_nodes::nodes::github::binding(&node.config)
        {
            problems.push(format!("“{name}”: {e}"));
        } else if (node.kind == ISSUE_SUMMARY || node.kind == ISSUE_LABELS)
            && max_cost(&node.config) <= 0.0
        {
            problems.push(format!(
                "“{name}”: set Max cost per run, so a published routine's model spend has a limit"
            ));
        } else if node.kind == WEBHOOK {
            if !settings.published_webhooks {
                problems.push(format!(
                    "“{name}”: published webhooks are turned off \
                     (Settings → Routines → Published webhooks)"
                ));
            }
            if !paths.insert(webhook_path(&workflow.id, &node.config)) {
                problems.push(format!(
                    "“{name}”: another Webhook trigger here has the same path"
                ));
            }
        } else if node.kind == FORM {
            if !settings.published_webhooks {
                problems.push(format!(
                    "“{name}”: published webhooks and forms are turned off \
                     (Settings → Routines → Published webhooks)"
                ));
            }
            if !form_paths.insert(webhook_path(&workflow.id, &node.config)) {
                problems.push(format!(
                    "“{name}”: another Form trigger here has the same path"
                ));
            }
        }
    }
    // A saved result replays without running the step, published or not,
    // so a forgotten one would freeze the step in the routine (#306).
    for node in workflow.nodes.iter().filter(|n| n.pinned.is_some()) {
        let name = node.label.as_deref().unwrap_or(&node.id);
        problems.push(format!(
            "“{name}” uses a saved result instead of running. Choose Run it for real again on that step before publishing"
        ));
    }
    if !workflow.nodes.iter().any(|n| {
        n.kind == SCHEDULE
            || n.kind == WEBHOOK
            || n.kind == FORM
            || n.kind == MINI_APP_SUBMITTED
            || n.kind == LIST_CHANGED
    }) {
        problems.push(
            "It has no Schedule, Webhook, Form, Mini app submitted or List changed trigger to run on".into(),
        );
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
/// active one, in one transaction, with the default settings. See
/// [`publish_with`].
pub async fn publish(db: &Db, engine: &Engine, workflow_id: &str) -> AppResult<Revision> {
    publish_with(db, engine, workflow_id, &RoutineSettings::default()).await
}

/// Publishes a workflow's draft as its next revision and makes that the
/// active one, in one transaction. A draft that fails [`check`], whose
/// webhook path another published routine serves, whose saved tests fail
/// or change during the check (see [`publish_checked`]), or whose write
/// fails leaves the active revision as it was; the error says why.
pub async fn publish_with(
    db: &Db,
    engine: &Engine,
    workflow_id: &str,
    settings: &RoutineSettings,
) -> AppResult<Revision> {
    match publish_checked(db, engine, workflow_id, settings, None).await? {
        Publication::Published { revision, .. } => Ok(revision),
        Publication::Blocked(check) => Err(check.message),
    }
}

/// Runs between a publish check and its commit, for tests: an edit saved
/// here is one saved while the check ran.
pub type BeforeCommit = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// What [`publish_checked`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Publication {
    /// The checked draft is the active revision now. `check` is how its
    /// saved tests went; `None` if it has none.
    Published {
        revision: Revision,
        check: Option<PublishCheck>,
    },
    /// Nothing was published: a test failed, or the draft or its tests
    /// changed while they ran. The active revision (if any) stays.
    Blocked(PublishCheck),
}

/// How a publish check went (Phase 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CheckOutcome {
    /// Every saved test passed, and the checked draft was published.
    Passed,
    /// A saved test failed.
    Failed,
    /// The tests passed, but the draft or the tests changed while they
    /// ran, so what passed is no longer what's there.
    Changed,
}

/// The saved tests a publish ran against the draft, and what came of it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PublishCheck {
    pub outcome: CheckOutcome,
    /// The draft was saved again while the tests ran.
    pub draft_changed: bool,
    /// A saved test was added, edited or deleted while the tests ran.
    pub tests_changed: bool,
    pub report: TestReport,
    /// What happened and how to retry, in words.
    pub message: String,
}

/// Publishes a workflow's draft (Phase 7). If the workflow has saved
/// tests, they run first against a snapshot of the draft, and that
/// snapshot is published only if every test passed and, in the commit's
/// own transaction, the stored draft and tests still equal what was
/// checked ([`flow_store::Store::publish_checked`]). Otherwise nothing is
/// written, the active revision stays, and [`Publication::Blocked`] says
/// which test failed or what changed. A workflow without saved tests
/// publishes as before. `before_commit` runs between the check and the
/// commit (tests only).
pub async fn publish_checked(
    db: &Db,
    engine: &Engine,
    workflow_id: &str,
    settings: &RoutineSettings,
    before_commit: Option<BeforeCommit>,
) -> AppResult<Publication> {
    let id = workflow_id.to_string();
    let (draft, tests, active, taken, app_problems) = db
        .call(move |s| {
            let draft = s.load(&id)?;
            // Its mini app nodes' bindings: the app, its fields, To.
            let app_problems = crate::mini_apps::check_workflow(s, &draft);
            let tests = s.cases(&id)?;
            let active = s.published(&id)?.map(|p| p.number);
            let mut taken = HashMap::new();
            for p in s.published_all()? {
                if p.workflow_id == id {
                    continue;
                }
                let revision = s.revision(&p.revision_id)?;
                for n in revision
                    .workflow
                    .nodes
                    .iter()
                    .filter(|n| n.kind == WEBHOOK || n.kind == FORM)
                {
                    taken.insert(served_at(&p.workflow_id, n), revision.workflow.name.clone());
                }
            }
            Ok((draft, tests, active, taken, app_problems))
        })
        .await?;
    let mut problems = match check(engine, &draft, settings) {
        Ok(()) => Vec::new(),
        Err(e) => vec![e],
    };
    problems.extend(app_problems);
    for n in draft
        .nodes
        .iter()
        .filter(|n| n.kind == WEBHOOK || n.kind == FORM)
    {
        let path = served_at(&draft.id, n);
        if let Some(other) = taken.get(&path) {
            problems.push(format!(
                "“{}”: {path} is served by “{other}”, published already",
                n.label.as_deref().unwrap_or(&n.id)
            ));
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    let report = if tests.is_empty() {
        None
    } else {
        let report = cases::run_against(engine, &draft, tests.clone(), None).await?;
        if !report.ok() {
            let message = failed_message(&report, active);
            return Ok(Publication::Blocked(PublishCheck {
                outcome: CheckOutcome::Failed,
                draft_changed: false,
                tests_changed: false,
                report,
                message,
            }));
        }
        Some(report)
    };
    if let Some(hook) = before_commit {
        hook().await;
    }
    let schedules: Vec<String> = draft
        .nodes
        .iter()
        .filter(|n| n.kind == SCHEDULE)
        .map(|n| n.id.clone())
        .collect();
    let now = Utc::now().timestamp_millis();
    let committed = db
        .call(move |s| s.publish_checked(&draft, &tests, &schedules, now))
        .await?;
    let passed = |report: TestReport| PublishCheck {
        outcome: CheckOutcome::Passed,
        draft_changed: false,
        tests_changed: false,
        message: format!(
            "{} saved test{} passed",
            report.passed,
            if report.passed == 1 { "" } else { "s" }
        ),
        report,
    };
    Ok(match committed {
        CheckedPublish::Published(revision) => Publication::Published {
            revision,
            check: report.map(passed),
        },
        CheckedPublish::Changed { draft, tests } => Publication::Blocked(PublishCheck {
            outcome: CheckOutcome::Changed,
            draft_changed: draft,
            tests_changed: tests,
            message: changed_message(draft, tests, active),
            // A draft without tests that changed under its publish: there
            // was no check to report, so an empty one.
            report: report.unwrap_or_else(|| TestReport {
                workflow_id: workflow_id.to_string(),
                passed: 0,
                failed: 0,
                cases: Vec::new(),
            }),
        }),
    })
}

/// “… stays active”, for the revision a blocked publish left in service.
fn stays(active: Option<i64>) -> String {
    match active {
        Some(n) => format!(", and revision {n} stays active"),
        None => String::new(),
    }
}

/// Which saved tests failed and why, and how to retry.
fn failed_message(report: &TestReport, active: Option<i64>) -> String {
    let total = report.cases.len();
    let mut lines = vec![format!(
        "{} of {total} saved test{} failed, so nothing was published{}.",
        report.failed,
        if total == 1 { "" } else { "s" },
        stays(active)
    )];
    for case in report.cases.iter().filter(|c| !c.passed) {
        let why = case
            .assertions
            .iter()
            .find(|a| !a.passed)
            .map(|a| a.message.clone())
            .or_else(|| case.error.clone())
            .unwrap_or_else(|| "it failed".into());
        lines.push(format!("“{}”: {why}", case.name));
    }
    lines.push(
        "Fix the draft (or the test, if the new behavior is right) and publish again.".into(),
    );
    lines.join("\n")
}

/// What changed while the tests ran, and how to retry.
fn changed_message(draft: bool, tests: bool, active: Option<i64>) -> String {
    let what = match (draft, tests) {
        (true, true) => "The draft and its saved tests changed while the tests ran",
        (false, true) => "The saved tests changed while they ran",
        _ => "The draft changed while its tests ran",
    };
    format!(
        "{what}, so nothing was published{}. Publish again to check what's there now.",
        stays(active)
    )
}

/// Text as the runner's pages write it (see `flow_trigger::html::escape`).
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Where a Webhook trigger is served, below `/hooks/` (a Form trigger,
/// below `/forms/`).
fn webhook_path(workflow_id: &str, config: &Value) -> String {
    route_path(config["path"].as_str().unwrap_or(""), workflow_id)
}

/// A Webhook or Form trigger's whole path: `/hooks/<path>` or
/// `/forms/<path>`.
fn served_at(workflow_id: &str, node: &flow_core::Node) -> String {
    let below = if node.kind == FORM { "forms" } else { "hooks" };
    format!("/{below}/{}", webhook_path(workflow_id, &node.config))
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
    /// A webhook request was saved and its run queued (or refused: full,
    /// paused, not published).
    fn delivered(&self, _delivery: &Delivery, _admitted: &Admitted) {}
    /// The runner started (or stopped) serving published webhooks: the
    /// port, or `None`.
    fn webhooks(&self, _port: Option<u16>) {}
    /// The runner started (or stopped, or moved) serving published mini
    /// apps on the local network: where, or `None`.
    fn network(&self, _at: Option<std::net::SocketAddr>) {}
    /// A record's run was admitted for a published routine (or not:
    /// `outcome` says why).
    fn record_started(
        &self,
        _start: &flow_store::mini_apps::PendingStart,
        _outcome: &flow_store::mini_apps::StartOutcome,
    ) {
    }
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
    /// The routine settings (published webhooks, their port, the
    /// queue's capacity), read each time round.
    pub settings: SettingsSource,
    /// How long an "after run" webhook waits for its run before it is
    /// answered 202 (saved, still to run).
    pub after_run_timeout: Duration,
    /// How long a webhook delivery's id is remembered ([`DEDUP_WINDOW`]).
    pub dedup_window: Duration,
    /// Where the computer is on the local network, for
    /// [`RoutineSettings::local_network`] ([`network_address`]; tests
    /// pick a loopback address).
    pub network_address: fn() -> Option<std::net::IpAddr>,
}

impl Default for RunnerOptions {
    fn default() -> Self {
        Self {
            name: format!("runner-{}", std::process::id()),
            clock: Arc::new(SystemClock),
            poll: Duration::from_secs(5),
            max_concurrent: MAX_CONCURRENT_RUNS,
            hold_dispatch: false,
            settings: Arc::new(RoutineSettings::default),
            after_run_timeout: flow_trigger::AFTER_RUN_TIMEOUT,
            dedup_window: DEDUP_WINDOW,
            network_address,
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
    settings: SettingsSource,
    after_run_timeout: Duration,
    dedup_window: Duration,
    network_address: fn() -> Option<std::net::IpAddr>,
    /// Serves published webhooks while the setting is on.
    hooks: AdmissionServer,
    /// "After run" requests waiting for their run to end.
    waiters: Mutex<HashMap<String, Vec<oneshot::Sender<RunRecord>>>>,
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
        Self(Arc::new_cyclic(|weak: &Weak<Inner>| Inner {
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
            settings: options.settings,
            after_run_timeout: options.after_run_timeout,
            dedup_window: options.dedup_window,
            network_address: options.network_address,
            hooks: AdmissionServer::new(Arc::new(Hooks(weak.clone()))),
            waiters: Mutex::default(),
        }))
    }

    /// Starts or stops serving published webhooks to match the settings
    /// (and moves to a new port), and the local network listener for
    /// mini apps. The run loop does it each time round.
    pub async fn serve_webhooks(&self) {
        let settings = (self.0.settings)();
        let before = self.0.hooks.port().await;
        let network_before = self.0.hooks.network_addr().await;
        if !settings.published_webhooks {
            if before.is_some() {
                self.0.hooks.stop().await;
                self.0.host.webhooks(None);
            }
            if network_before.is_some() {
                self.0.host.network(None);
            }
            return;
        }
        let port = match self.0.hooks.listen(settings.webhook_port).await {
            Ok(port) => {
                if before != Some(port) {
                    self.0.host.webhooks(Some(port));
                }
                port
            }
            Err(e) => {
                self.tell("", &format!("Published webhooks: {e}"));
                return;
            }
        };
        let wanted = if settings.local_network {
            (self.0.network_address)().map(|ip| (ip, port))
        } else {
            None
        };
        match self.0.hooks.listen_network(wanted).await {
            Ok(now) => {
                if now != network_before {
                    self.0.host.network(now);
                }
            }
            Err(e) => self.tell("", &format!("Mini apps on the local network: {e}")),
        }
    }

    /// Where published mini apps are served on the local network, while
    /// they are.
    pub async fn network_addr(&self) -> Option<std::net::SocketAddr> {
        self.0.hooks.network_addr().await
    }

    /// Admits the runs that new records owe published routines (their
    /// **Mini app submitted** nodes), each keyed by its record so it is
    /// queued at most once, however often this is retried. A routine whose
    /// queue is full or that is paused keeps the start for later. Returns
    /// the admitted run ids.
    pub async fn admit_starts(&self) -> AppResult<Vec<String>> {
        let inner = self.0.clone();
        let done = self.0.db.call(move |s| inner.admit_starts(s)).await?;
        let mut started = Vec::new();
        for (start, outcome) in &done {
            if let flow_store::mini_apps::StartOutcome::Started { run_id } = outcome {
                started.push(run_id.clone());
            }
            self.0.host.record_started(start, outcome);
        }
        if !started.is_empty() {
            self.0.wake.notify_one();
        }
        Ok(started)
    }

    /// The port published webhooks are served on, while they are.
    pub async fn webhook_port(&self) -> Option<u16> {
        self.0.hooks.port().await
    }

    /// Says a problem once.
    fn tell(&self, workflow_id: &str, message: &str) {
        let first = self
            .0
            .told
            .lock()
            .map(|mut told| told.insert((workflow_id.to_string(), message.to_string())))
            .unwrap_or(true);
        if first {
            self.0.host.problem(workflow_id, message);
        }
    }

    /// Call once on start, before [`Runner::run`]: runs that were going
    /// when the last runner stopped are saved as interrupted; queued runs
    /// stay queued and are dispatched next, under their own ids and
    /// revisions.
    pub async fn recover(&self) -> AppResult<Recovered> {
        self.0
            .db
            .call(|s| {
                // Records' starts it had claimed but not settled: admitted
                // again, keyed by record, so not twice.
                s.recover_routine_starts()?;
                s.recover_queue()
            })
            .await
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
            self.serve_webhooks().await;
            // Reserved seats whose time has come go to everyone (people
            // and lists, Phase 5), once per event.
            if let Err(e) = self.0.db.call(|s| s.release_due_reservations()).await {
                eprintln!("couldn't release reserved seats: {e}");
            }
            if let Err(e) = self.admit_starts().await {
                self.0.host.problem("", &e);
            }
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
                _ = cancel.cancelled() => {
                    self.0.hooks.stop().await;
                    return;
                }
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
                    // Paused: it admits nothing, and has no next time.
                    if p.paused_at.is_some() {
                        continue;
                    }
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
                        let admitted = s.admit(&Admission::schedule(
                            &p.workflow_id,
                            &node.id,
                            SCHEDULE,
                            input,
                            detail,
                            at.timestamp_millis(),
                        ))?;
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
            self.tell(&workflow_id, &message);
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
                            inner.ended(&record);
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
                    self.0.ended(&record);
                    self.0.host.finished(&run, &record);
                }
            }
        }
        Ok(started)
    }
}

impl Inner {
    /// [`Runner::admit_starts`] on `s`: claims the routines' pending
    /// starts and admits each, settling what became of it.
    #[allow(clippy::type_complexity)]
    fn admit_starts(
        &self,
        s: &flow_store::Store,
    ) -> flow_store::Result<
        Vec<(
            flow_store::mini_apps::PendingStart,
            flow_store::mini_apps::StartOutcome,
        )>,
    > {
        use flow_store::mini_apps::StartOutcome;
        let capacity = (self.settings)().queue_capacity.max(1) as usize;
        let mut out = Vec::new();
        for start in s.claim_routine_starts()? {
            let outcome = match crate::mini_apps::start_input(s, &start.record_id, start.kind) {
                Err(e) => StartOutcome::Dropped {
                    reason: e.to_string(),
                },
                Ok((input, detail)) => {
                    let (kind, binding) = match start.kind {
                        flow_store::mini_apps::StartKind::Record => {
                            (MINI_APP_SUBMITTED, "mini_app")
                        }
                        flow_store::mini_apps::StartKind::ListChange => (LIST_CHANGED, "list"),
                    };
                    let event = Admission::delivery(
                        &start.workflow_id,
                        &start.node_id,
                        kind,
                        input,
                        detail,
                        capacity,
                    )
                    .keyed(Some(DeliveryKey {
                        binding: format!("{binding}/{}", start.node_id),
                        id: start.record_id.clone(),
                        window_ms: self.dedup_window.as_millis() as i64,
                    }));
                    match s.admit(&event)? {
                        Admitted::Queued { run_id, .. }
                        | Admitted::Coalesced { run_id }
                        | Admitted::Duplicate { run_id, .. } => StartOutcome::Started { run_id },
                        // Its run waits until there's room, or until the
                        // routine is resumed.
                        Admitted::Full { .. } | Admitted::Paused => StartOutcome::Retry,
                        Admitted::NotPublished => StartOutcome::Dropped {
                            reason: "the workflow isn't published anymore".into(),
                        },
                    }
                }
            };
            s.settle_start(&start, &outcome)?;
            out.push((start, outcome));
        }
        Ok(out)
    }

    /// Answers the "after run" requests waiting for this run. Called once
    /// its queue row is marked done (see [`Hooks::wait`]).
    fn ended(&self, record: &RunRecord) {
        let waiting = self
            .waiters
            .lock()
            .ok()
            .and_then(|mut w| w.remove(&record.id))
            .unwrap_or_default();
        for tx in waiting {
            let _ = tx.send(record.clone());
        }
    }
}

/// The runner, as its webhook server sees it.
struct Hooks(Weak<Inner>);

impl Admitter for Hooks {
    fn route(&self, path: &str) -> Option<Route> {
        let inner = self.0.upgrade()?;
        if !(inner.settings)().published_webhooks {
            return None;
        }
        inner
            .db
            .with(|s| {
                for p in s.published_all()? {
                    let revision = s.revision(&p.revision_id)?;
                    for n in revision.workflow.nodes.iter().filter(|n| n.kind == WEBHOOK) {
                        if webhook_path(&p.workflow_id, &n.config) == path {
                            return Ok(Some(Route::from_config(&p.workflow_id, &n.id, &n.config)));
                        }
                    }
                }
                Ok(None)
            })
            .ok()
            .flatten()
    }

    fn admit(&self, delivery: Delivery) -> Admit {
        let Some(inner) = self.0.upgrade() else {
            return Admit::Failed("the runner is stopping".into());
        };
        let settings = (inner.settings)();
        let capacity = settings.queue_capacity.max(1) as usize;
        let key = delivery.delivery_id.as_ref().map(|id| DeliveryKey {
            binding: delivery.path.clone(),
            id: id.clone(),
            window_ms: inner.dedup_window.as_millis() as i64,
        });
        let event = Admission::delivery(
            &delivery.workflow_id,
            &delivery.node,
            &delivery.kind,
            delivery.event.clone(),
            delivery.detail.clone(),
            capacity,
        )
        .keyed(key);
        let admitted = match inner.db.with(|s| s.admit(&event)) {
            Ok(a) => a,
            Err(e) => return Admit::Failed(e),
        };
        inner.host.delivered(&delivery, &admitted);
        match admitted {
            Admitted::Queued { run_id, .. } | Admitted::Coalesced { run_id } => {
                inner.wake.notify_one();
                Admit::Queued { run_id }
            }
            Admitted::Duplicate { run_id, .. } => Admit::Duplicate { run_id },
            Admitted::Full { .. } => Admit::Full {
                retry_after: FULL_RETRY_AFTER,
            },
            Admitted::Paused => Admit::Paused,
            Admitted::NotPublished => Admit::NotPublished,
        }
    }

    fn after_run_timeout(&self) -> Duration {
        self.0
            .upgrade()
            .map_or(flow_trigger::AFTER_RUN_TIMEOUT, |i| i.after_run_timeout)
    }

    fn form(&self, path: &str) -> Option<PublishedForm> {
        let inner = self.0.upgrade()?;
        if !(inner.settings)().published_webhooks {
            return None;
        }
        inner
            .db
            .with(|s| {
                for p in s.published_all()? {
                    let revision = s.revision(&p.revision_id)?;
                    for n in revision.workflow.nodes.iter().filter(|n| n.kind == FORM) {
                        if webhook_path(&p.workflow_id, &n.config) == path {
                            return Ok(Some(PublishedForm {
                                workflow_id: p.workflow_id.clone(),
                                node: n.id.clone(),
                                config: n.config.clone(),
                                paused: p.paused_at.is_some(),
                            }));
                        }
                    }
                }
                Ok(None)
            })
            .ok()
            .flatten()
    }

    fn app(&self, slug: &str) -> Option<PublishedApp> {
        let inner = self.0.upgrade()?;
        if !(inner.settings)().published_webhooks {
            return None;
        }
        inner
            .db
            .with(|s| match s.mini_app_by_slug(slug)? {
                Some(app) => crate::mini_apps::page(s, &app).map(Some),
                None => Ok(None),
            })
            .ok()
            .flatten()
    }

    fn add_to_app(&self, app_id: &str, answers: serde_json::Map<String, Value>) -> AppAdded {
        let Some(inner) = self.0.upgrade() else {
            return AppAdded::Failed("the runner is stopping".into());
        };
        if !(inner.settings)().published_webhooks {
            return AppAdded::NotPublished;
        }
        let added = inner
            .db
            .with(|s| Ok(crate::mini_apps::add_from_page(s, app_id, &answers)));
        let (record, message) = match added {
            Err(e) | Ok(Err(Err(e))) => return AppAdded::Failed(e),
            Ok(Err(Ok(why))) => return AppAdded::Refused(why),
            Ok(Ok(None)) => return AppAdded::NotPublished,
            Ok(Ok(Some(added))) => added,
        };
        // Its runs are admitted now, before the guest gets an answer; one
        // that can't be yet (a full queue) is admitted by the run loop.
        let admitted = inner.db.with(|s| {
            let routines = s.mini_app_routines(app_id)?;
            Ok((inner.admit_starts(s)?, routines.len()))
        });
        let (done, listening) = match admitted {
            Ok(a) => a,
            Err(e) => {
                // The record and its starts are saved: the loop admits them.
                eprintln!("couldn't admit a mini app record's runs yet: {e}");
                (Vec::new(), 0)
            }
        };
        let mut wait = None;
        let mut started_here = 0;
        for (start, outcome) in &done {
            inner.host.record_started(start, outcome);
            if start.record_id == record.id
                && let flow_store::mini_apps::StartOutcome::Started { run_id } = outcome
            {
                started_here += 1;
                wait = Some(run_id.clone());
            }
        }
        inner.wake.notify_one();
        // "With the result" shows a run only when exactly one routine
        // listens; otherwise the thank-you message.
        if listening != 1 || started_here != 1 {
            wait = None;
        }
        AppAdded::Added { message, wait }
    }

    fn idle(&self, workflow_id: &str) -> bool {
        let Some(inner) = self.0.upgrade() else {
            return false;
        };
        inner
            .db
            .with(|s| {
                Ok(s.queue(Some(workflow_id))?
                    .iter()
                    .all(|q| !matches!(q.state, QueueState::Queued | QueueState::Running)))
            })
            .unwrap_or(false)
    }

    fn wait(&self, run_id: &str) -> oneshot::Receiver<RunRecord> {
        let (tx, rx) = oneshot::channel();
        let Some(inner) = self.0.upgrade() else {
            return rx;
        };
        // Checked under the lock: a run marked done before this finds its
        // record here; one marked done after finds this waiter.
        let Ok(mut waiters) = inner.waiters.lock() else {
            return rx;
        };
        // Queued or going: wait. Otherwise (done, interrupted, or a retry's
        // run that has left the queue) answer with its record now, or, if
        // History no longer has it, drop the sender: there's nothing to wait
        // for.
        let going = inner
            .db
            .with(|s| {
                Ok(match s.queued_run(run_id)? {
                    Some(q) if matches!(q.state, QueueState::Queued | QueueState::Running) => None,
                    _ => Some(s.load_run(run_id).ok().filter(|r| r.status.is_finished())),
                })
            })
            .unwrap_or(None);
        match going {
            None => waiters.entry(run_id.to_string()).or_default().push(tx),
            Some(Some(record)) => {
                let _ = tx.send(record);
            }
            Some(None) => {}
        }
        rx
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

/// Where a mini app's page is, for its **Share** panel (Phase 5).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AppShare {
    /// Its **Published** switch.
    pub published: bool,
    /// Settings → Routines → Published webhooks: off, nothing is served.
    pub published_webhooks: bool,
    /// The background runner is going.
    pub runner_online: bool,
    /// Why the guest page has no form, independently of runner health.
    pub registration_note: Option<String>,
    /// On this computer: `http://127.0.0.1:<port>/apps/<slug>`.
    pub local_url: String,
    /// Settings → Routines → Local network is on.
    pub local_network: bool,
    /// On the local network, when that's on and the computer has an
    /// address there.
    pub network_url: Option<String>,
    /// That address (`192.168.1.20`), so the panel can tell when it changed.
    pub network_address: Option<String>,
    /// At the user's own public address, when one is set.
    pub public_url: Option<String>,
    /// The published routines listening to it, by name.
    pub routines: Vec<String>,
    /// Why **Respond: with the result** shows the thank-you message
    /// instead; `None` when it works (or isn't chosen).
    pub respond_note: Option<String>,
}

/// What **Test link** found.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LinkTest {
    pub ok: bool,
    pub status: Option<u16>,
    pub message: String,
}

fn share_of(
    app: &crate::mini_apps::MiniApp,
    settings: &RoutineSettings,
    runner_online: bool,
    registration_note: Option<String>,
    routines: Vec<String>,
    network: Option<std::net::IpAddr>,
) -> AppShare {
    let path = format!("/apps/{}", app.slug);
    let port = settings.webhook_port;
    let network = network.filter(|_| settings.local_network);
    let public = settings.public_url.trim().trim_end_matches('/');
    let respond_note = (app.settings.respond == "with the result").then(|| match routines.len() {
        1 => None,
        0 => Some(
            "No published routine listens to this mini app, so the page shows the thank-you message.".to_string(),
        ),
        n => Some(format!(
            "{n} published routines listen to this mini app, so the page shows the thank-you message: it can show only one run's result."
        )),
    });
    AppShare {
        published: app.published,
        published_webhooks: settings.published_webhooks,
        runner_online,
        registration_note,
        local_url: format!("http://127.0.0.1:{port}{path}"),
        local_network: settings.local_network,
        network_url: network.map(|ip| match ip {
            std::net::IpAddr::V6(v6) => format!("http://[{v6}]:{port}{path}"),
            v4 => format!("http://{v4}:{port}{path}"),
        }),
        network_address: network.map(|ip| ip.to_string()),
        public_url: (!public.is_empty()).then(|| format!("{public}{path}")),
        routines,
        respond_note: respond_note.flatten(),
    }
}

/// This computer's address on its active network interface: the source
/// address the OS would pick for an outside destination. Nothing is sent
/// (a UDP socket only connects); `None` offline.
pub fn network_address() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // TEST-NET-1: never routed, and connecting sends no packet.
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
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

/// A routine as **Live** shows it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RoutineStatus {
    pub workflow_id: String,
    /// The active revision; `None` if the workflow isn't published.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<RevisionInfo>,
    /// When it was paused; `None` while it runs.
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused_at: Option<i64>,
    /// Whether the draft differs from the active revision (edits that
    /// aren't published).
    pub unpublished_edits: bool,
    /// Why the draft can't be published, one problem each; empty if it can.
    pub problems: Vec<String>,
    /// What publishing the draft would bind it to (connection, resource,
    /// permission), shown before **Publish**.
    pub draft_bindings: Vec<Binding>,
    /// When the next scheduled run is due (ms since the epoch).
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run: Option<i64>,
    /// The earliest due time the runner hasn't admitted yet, if one has
    /// passed: it was offline then.
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overdue_since: Option<i64>,
    /// The last run the runner finished (or is running).
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<RoutineRun>,
    /// Runs admitted and not started yet, or going, oldest first.
    pub queue: Vec<QueueItem>,
    pub runner: RunnerStatus,
    /// The active revision's Form triggers' links on the runner's port,
    /// while it serves published webhooks and forms.
    pub forms: Vec<String>,
    /// The active revision's Webhook triggers' endpoints on the runner's port,
    /// while it serves published webhooks and forms (secrets omitted).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub webhooks: Vec<PublishedWebhook>,
    /// Summary of changes between the active revision and the draft when
    /// `unpublished_edits` is true (secrets masked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unpublished_changes: Option<RevisionChanges>,
}

/// A published Webhook trigger's endpoint on the runner's port, without secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PublishedWebhook {
    pub node: String,
    pub label: String,
    pub method: String,
    pub url: String,
    pub has_secret: bool,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery_id_header: Option<String>,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_body: Option<String>,
}

/// One difference between the active revision and the saved draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RevisionChange {
    /// `trigger`, `step`, `output`, `connection`, or `wiring`.
    pub kind: String,
    /// `added`, `removed`, or `changed`.
    pub change: String,
    pub target: String,
    pub details: Vec<String>,
}

/// Summary of what changed between the active revision and the draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RevisionChanges {
    pub items: Vec<RevisionChange>,
    pub layout_only: bool,
}

/// What **Publish** did: the routine's status after it, and how its
/// saved tests went.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PublishResult {
    /// Whether the draft is the active revision now. `false` when a saved
    /// test failed or the draft or tests changed during the check.
    pub published: bool,
    /// The saved tests' check; `None` for a workflow without tests.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<PublishCheck>,
    pub status: RoutineStatus,
}

/// An active revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RevisionInfo {
    pub id: String,
    #[ts(type = "number")]
    pub number: i64,
    #[ts(type = "number")]
    pub published_at: i64,
    /// What it reads outside Minicoder, fixed at publish.
    pub bindings: Vec<Binding>,
}

/// A run in the queue.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct QueueItem {
    pub run_id: String,
    /// The revision it's pinned to.
    #[ts(type = "number")]
    pub revision: i64,
    pub detail: String,
    /// `queued` or `running`.
    pub state: String,
    #[ts(type = "number")]
    pub admitted_at: i64,
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<i64>,
}

/// Whether published routines run: the runner process, and the agent
/// that keeps it alive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunnerStatus {
    /// A runner holds this data folder's lock right now.
    pub online: bool,
    pub agent: AgentStatus,
    /// The data folder it serves.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,
}

/// One run of a routine, as **History** shows it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RoutineRun {
    pub run: RunSummary,
    /// The revision it ran.
    #[ts(type = "number")]
    pub revision: i64,
    pub revision_id: String,
    /// For a rerun: the interrupted run it reruns.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rerun_of: Option<String>,
    /// Whether it can be rerun now: it was interrupted, hasn't been rerun,
    /// and the workflow is still published.
    pub can_rerun: bool,
    /// Whether it was rerun already.
    pub rerun: bool,
    /// What its Display nodes showed, in graph order.
    pub shown: Vec<ShownOutput>,
    /// The labels it suggested, with what became of each (Phase 4).
    pub labels: Vec<crate::labels::LabelProposal>,
    /// What its catch-up steps found since the last run, for a line of
    /// counts.
    pub catch_up: Vec<CatchUp>,
}

/// What one catch-up step (Notion, Outlook, Gmail) found since the last
/// successful run.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CatchUp {
    pub node: String,
    /// `baseline` (first sync), `changes`, `full`, `rebuilt` or
    /// `kept` (nothing committed).
    pub status: String,
    #[ts(type = "number")]
    pub new: u64,
    #[ts(type = "number")]
    pub changed: u64,
    #[ts(type = "number")]
    pub gone: u64,
}

/// The catch-up counts of a run's steps.
fn catch_ups(record: &flow_core::run::RunRecord) -> Vec<CatchUp> {
    let mut out = Vec::new();
    for n in &record.workflow.nodes {
        let Some(o) = record
            .nodes
            .get(&n.id)
            .and_then(|t| t.outputs.as_ref())
            .and_then(|o| o.get("out"))
        else {
            continue;
        };
        let sync = &o["sync"];
        let (Some("catchUp"), Some(status)) = (o["mode"].as_str(), sync["status"].as_str()) else {
            continue;
        };
        let count = |k: &str| sync[k].as_u64().unwrap_or(0);
        out.push(CatchUp {
            node: n.id.clone(),
            status: status.to_string(),
            new: count("new"),
            changed: count("changed"),
            gone: count("gone") + count("removed"),
        });
    }
    out
}

/// What one Display node showed.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ShownOutput {
    pub node: String,
    pub title: Value,
    pub value: Value,
    /// The Display's format: `text`, `markdown`, `json` or `table`.
    pub format: String,
}

/// Runs **History** lists per routine.
pub const HISTORY_SHOWN: usize = 50;

/// Published routines for one data folder, for the adapters: publish,
/// pause, resume, unpublish and rerun, **Live** and **History**, and the
/// agent that keeps the runner alive ([`Supervisor`]), kept in step with
/// them. Cheap to clone.
#[derive(Clone)]
pub struct Routines {
    db: Db,
    engine: Engine,
    data_dir: Option<PathBuf>,
    supervisor: Supervisor,
    /// The settings, when there's no data folder to keep them in.
    memory: Arc<Mutex<RoutineSettings>>,
    /// The GitHub API the engine reads, for checking connections.
    github_api: String,
    /// Approving the labels digests suggest (Phase 4).
    labels: crate::labels::Labels,
    /// Sending replies the user approves (docs/EMAIL-CONNECTOR-PLAN.md,
    /// Phase 5).
    outbox: Option<crate::outbox::Outbox>,
}

impl Routines {
    pub fn new(db: Db, engine: Engine, data_dir: Option<PathBuf>, supervisor: Supervisor) -> Self {
        Self {
            engine,
            data_dir,
            supervisor,
            memory: Arc::default(),
            github_api: flow_nodes::nodes::github::GITHUB_API.into(),
            labels: crate::labels::Labels::new(
                db.clone(),
                flow_nodes::nodes::github::Labeler::new(
                    flow_nodes::Secrets::none(),
                    flow_nodes::nodes::github::GITHUB_API,
                ),
            ),
            outbox: None,
            db,
        }
    }

    /// Sends approved replies with this (the app's connections and
    /// Microsoft).
    pub fn with_outbox(mut self, outbox: crate::outbox::Outbox) -> Self {
        self.outbox = Some(outbox);
        self
    }

    fn outbox(&self) -> AppResult<&crate::outbox::Outbox> {
        self.outbox
            .as_ref()
            .ok_or_else(|| "sending mail isn't available here".to_string())
    }

    /// The outbox, for tests and recovery at startup.
    pub fn outbox_service(&self) -> Option<&crate::outbox::Outbox> {
        self.outbox.as_ref()
    }

    /// Proposes sending item `id`'s saved draft reply; see
    /// [`crate::outbox::Outbox::propose_reply`].
    pub async fn propose_reply(&self, id: &str) -> AppResult<flow_store::outbox::OutboxEmail> {
        self.outbox()?.propose_reply(id).await
    }

    /// Approves and sends proposal `id`, as the `approval` shown.
    pub async fn approve_email(
        &self,
        id: &str,
        approval: &str,
    ) -> AppResult<flow_store::outbox::OutboxEmail> {
        self.outbox()?.approve(id, approval).await
    }

    /// Rejects proposal `id`.
    pub async fn reject_email(&self, id: &str) -> AppResult<flow_store::outbox::OutboxEmail> {
        self.outbox()?.reject(id).await
    }

    /// Sends failed or uncertain email `id` again, as approved on seeing
    /// attempt `attempts`.
    pub async fn send_email_again(
        &self,
        id: &str,
        attempts: i64,
    ) -> AppResult<flow_store::outbox::OutboxEmail> {
        self.outbox()?.send_again(id, attempts).await
    }

    /// Edits mini app email `id`, waiting for approval, to `subject` and
    /// `body`; see [`crate::outbox::Outbox::edit`].
    pub async fn edit_email(
        &self,
        id: &str,
        subject: &str,
        body: &str,
    ) -> AppResult<flow_store::outbox::OutboxEmail> {
        self.outbox()?.edit(id, subject, body).await
    }

    /// Looks in Sent Items for uncertain email `id`.
    pub async fn check_sent_items(&self, id: &str) -> AppResult<flow_store::outbox::OutboxEmail> {
        self.outbox()?.check_sent_items(id).await
    }

    /// Approves labels with this (the app's connections and GitHub API).
    pub fn with_labels(mut self, labels: crate::labels::Labels) -> Self {
        self.labels = labels;
        self
    }

    /// The label proposals (Phase 4) a routine's digests made, newest
    /// first; see [`crate::labels`].
    pub async fn label_proposals(
        &self,
        workflow_id: &str,
    ) -> AppResult<Vec<crate::labels::LabelProposal>> {
        self.labels.list(workflow_id).await
    }

    /// Approves (`approve`) or skips a label proposal.
    pub async fn decide_label(
        &self,
        id: &str,
        approve: bool,
    ) -> AppResult<crate::labels::LabelProposal> {
        let decision = if approve {
            crate::labels::Decision::Approve
        } else {
            crate::labels::Decision::Skip
        };
        self.labels.decide(id, decision).await
    }

    /// One page of **Inbox** (docs/ROUTINE-INBOX-PLAN.md): every routine's
    /// pending label suggestions; see [`crate::labels::Labels::inbox`].
    /// Decide them with [`Routines::decide_label`], as in **Live**.
    pub async fn inbox(
        &self,
        after: Option<&str>,
        limit: Option<usize>,
    ) -> AppResult<crate::labels::InboxPage> {
        let mut page = self
            .labels
            .inbox(after, limit.unwrap_or(crate::labels::INBOX_PAGE))
            .await?;
        if let Some(outbox) = &self.outbox
            && after.is_none_or(str::is_empty)
        {
            page.emails = outbox.attention().await?;
            // One shown on its reply item is counted with that item; only
            // those that show as rows of their own add to the total.
            let on_item = |e: &flow_store::outbox::OutboxEmail| {
                e.source_id
                    .as_deref()
                    .is_some_and(|id| page.replies.iter().any(|r| r.id == id))
            };
            page.total += page
                .emails
                .iter()
                .filter(|e| {
                    flow_store::outbox::NEEDS_YOU.contains(&e.state.as_str()) && !on_item(e)
                })
                .count();
        }
        Ok(page)
    }

    /// Marks a reply item reviewed, for the question in `message_id`: the
    /// one the person saw. If a newer question has arrived since, nothing
    /// changes and the item comes back with it.
    pub async fn review_reply(
        &self,
        id: &str,
        message_id: &str,
    ) -> AppResult<flow_store::replies::Reviewed> {
        let (id, message_id) = (id.to_string(), message_id.to_string());
        let now = chrono::Utc::now().timestamp_millis();
        self.db
            .call(move |s| s.review_reply(&id, &message_id, now))
            .await
    }

    /// Marks a flagged Notion page's review item reviewed, for the raise
    /// the person saw (`raised_at`). If a later change raised it since,
    /// nothing changes and the item comes back with it.
    pub async fn review_page(
        &self,
        id: &str,
        raised_at: &str,
    ) -> AppResult<flow_store::page_items::PageReviewed> {
        let (id, raised_at) = (id.to_string(), raised_at.to_string());
        let now = chrono::Utc::now().timestamp_millis();
        self.db
            .call(move |s| s.review_page(&id, &raised_at, now))
            .await
    }

    /// A reply item and its local draft, for **Draft reply**. Drafting
    /// never calls Outlook.
    pub async fn reply_draft(&self, id: &str) -> AppResult<flow_store::replies::DraftView> {
        let id = id.to_string();
        self.db.call(move |s| s.draft_view(&id)).await
    }

    /// Saves the draft reply to `message_id` on item `id`; see
    /// [`flow_store::Store::save_draft`].
    pub async fn save_reply_draft(
        &self,
        id: &str,
        message_id: &str,
        body: &str,
    ) -> AppResult<flow_store::replies::DraftView> {
        let (id, message_id, body) = (id.to_string(), message_id.to_string(), body.to_string());
        let now = chrono::Utc::now().timestamp_millis();
        self.db
            .call(move |s| {
                let mut view = s.save_draft(&id, &message_id, &body, now)?;
                // An edit needs a new approval: a pending proposal of other
                // text (or to another message) won't be sent.
                if let Some(d) = &view.draft {
                    let to = [flow_store::outbox::Recipient {
                        name: d.to_name.clone(),
                        address: d.to_address.clone(),
                    }];
                    let now_sending = (d.body.as_str(), &to[..], Some(d.message_id.as_str()));
                    if s.supersede_emails(
                        flow_store::outbox::FROM_REPLY_ITEM,
                        &id,
                        Some(now_sending),
                        now,
                    )? > 0
                    {
                        view = s.draft_view(&id)?;
                    }
                }
                Ok(view)
            })
            .await
    }

    /// Discards item `id`'s draft reply.
    pub async fn discard_reply_draft(&self, id: &str) -> AppResult<flow_store::replies::DraftView> {
        let id = id.to_string();
        let now = chrono::Utc::now().timestamp_millis();
        self.db
            .call(move |s| {
                s.supersede_emails(flow_store::outbox::FROM_REPLY_ITEM, &id, None, now)?;
                s.discard_draft(&id)
            })
            .await
    }

    /// The label service, for tests and recovery at startup.
    pub fn labels(&self) -> &crate::labels::Labels {
        &self.labels
    }

    /// Checks connections against this GitHub API (the engine's).
    pub fn with_github_api(mut self, api: impl Into<String>) -> Self {
        self.github_api = api.into();
        self
    }

    /// Why the draft's connections won't do, one problem each.
    async fn connection_problems(&self, workflow_id: &str) -> AppResult<Vec<String>> {
        let id = workflow_id.to_string();
        let (draft, connections) = self
            .db
            .call(move |s| Ok((s.load(&id)?, s.list_connections()?)))
            .await?;
        Ok(connection_problems(&draft, &connections, &self.github_api))
    }

    /// The routine settings: saved in the data folder (where the
    /// runner reads them), else kept for this process.
    pub fn settings(&self) -> RoutineSettings {
        match &self.data_dir {
            Some(dir) => RoutineSettings::read(dir),
            None => self.memory.lock().map(|s| s.clone()).unwrap_or_default(),
        }
    }

    /// Saves the routine settings. A runner picks them up within its
    /// poll (5 s): it starts or stops serving published webhooks.
    pub fn save_settings(&self, settings: RoutineSettings) -> AppResult<()> {
        match &self.data_dir {
            Some(dir) => crate::write_settings(Some(&dir.join(RoutineSettings::FILE)), &settings),
            None => {
                if let Ok(mut s) = self.memory.lock() {
                    *s = settings;
                }
                Ok(())
            }
        }
    }

    /// The settings as a runner reads them, each time round.
    pub fn settings_source(&self) -> SettingsSource {
        let this = self.clone();
        Arc::new(move || this.settings())
    }

    /// Publishes the draft as the active revision once its saved tests
    /// pass (see [`publish_checked`]), and installs the runner's agent if
    /// this is the first routine. A failed or outdated check isn't an
    /// error: the result says it wasn't published, and why. A draft that
    /// can't be published at all is.
    pub async fn publish(&self, workflow_id: &str) -> AppResult<PublishResult> {
        self.publish_hooked(workflow_id, None).await
    }

    /// [`Routines::publish`] with a hook between the check and the commit
    /// (tests only).
    pub async fn publish_hooked(
        &self,
        workflow_id: &str,
        before_commit: Option<BeforeCommit>,
    ) -> AppResult<PublishResult> {
        let problems = self.connection_problems(workflow_id).await?;
        if !problems.is_empty() {
            return Err(problems.join("\n"));
        }
        let publication = publish_checked(
            &self.db,
            &self.engine,
            workflow_id,
            &self.settings(),
            before_commit,
        )
        .await?;
        let (published, check) = match publication {
            Publication::Published { check, .. } => {
                self.supervise().await;
                (true, check)
            }
            Publication::Blocked(check) => (false, Some(check)),
        };
        Ok(PublishResult {
            published,
            check,
            status: self.status(workflow_id).await?,
        })
    }

    /// Pauses a routine: it admits nothing, and its queued runs wait. The
    /// agent goes if no other routine needs it.
    pub async fn pause(&self, workflow_id: &str) -> AppResult<RoutineStatus> {
        self.set_paused(workflow_id, true).await
    }

    /// Resumes a paused routine from now: times missed while paused are
    /// skipped. Its queued runs go next.
    pub async fn resume(&self, workflow_id: &str) -> AppResult<RoutineStatus> {
        self.set_paused(workflow_id, false).await
    }

    async fn set_paused(&self, workflow_id: &str, paused: bool) -> AppResult<RoutineStatus> {
        let id = workflow_id.to_string();
        let now = Utc::now().timestamp_millis();
        self.db
            .call(move |s| s.set_paused(&id, paused, now))
            .await?;
        self.supervise().await;
        self.status(workflow_id).await
    }

    /// Hands the workflow back to the editor: the runner stops running it,
    /// runs still queued are dropped, and revisions and History stay. The
    /// agent goes if no other routine needs it.
    pub async fn unpublish(&self, workflow_id: &str) -> AppResult<RoutineStatus> {
        let id = workflow_id.to_string();
        self.db.call(move |s| s.unpublish(&id)).await?;
        self.supervise().await;
        self.status(workflow_id).await
    }

    /// Queues an interrupted run again (same input and revision, new id).
    /// The runner dispatches it like any queued run.
    pub async fn rerun(&self, run_id: &str) -> AppResult<QueueItem> {
        let id = run_id.to_string();
        let (run, number) = self
            .db
            .call(move |s| {
                let run = s.rerun(&id)?;
                let number = s.revision(&run.revision_id)?.number;
                Ok((run, number))
            })
            .await?;
        Ok(queue_item(&run, number))
    }

    /// The runner and its agent.
    pub async fn runner(&self) -> RunnerStatus {
        let wanted = self.wanted().await;
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.runner_now(wanted))
            .await
            .unwrap_or_else(|e| this_failed(&e.to_string()))
    }

    /// Makes the agent match the routines (installed and going while one
    /// is active, gone otherwise): "Repair" in **Live**.
    pub async fn repair(&self) -> RunnerStatus {
        self.supervise().await;
        self.runner().await
    }

    /// The runner is wanted while a routine is active or a mini app is
    /// published (its page is served with the editor closed).
    async fn wanted(&self) -> bool {
        self.db
            .call(|s| {
                Ok(s.published_all()?.iter().any(|p| p.paused_at.is_none())
                    || s.any_mini_app_published()?)
            })
            .await
            .unwrap_or(false)
    }

    /// Turns a mini app's **Published** switch on or off, and starts the
    /// runner (or lets it go) to match.
    pub async fn publish_app(
        &self,
        id: &str,
        published: bool,
    ) -> AppResult<crate::mini_apps::MiniApp> {
        let id = id.to_string();
        let app = self
            .db
            .call(move |s| s.set_mini_app_published(&id, published))
            .await?;
        self.supervise().await;
        Ok(app)
    }

    /// Where a mini app's page can be reached, for its **Share** panel.
    pub async fn app_share(&self, id: &str) -> AppResult<AppShare> {
        let id = id.to_string();
        let settings = self.settings();
        let runner = self.runner().await;
        let (app, registration_note, routines) = self
            .db
            .call(move |s| {
                let app = s.mini_app(&id)?;
                let registration_note = crate::mini_apps::page(s, &app)?.closed;
                let mut names = Vec::new();
                for w in s.mini_app_routines(&app.id)? {
                    names.push(s.load(&w).map(|w| w.name).unwrap_or(w));
                }
                Ok((app, registration_note, names))
            })
            .await?;
        Ok(share_of(
            &app,
            &settings,
            runner.online,
            registration_note,
            routines,
            network_address(),
        ))
    }

    /// **Test link** checks the exact public guest URL, including its event.
    pub async fn test_app_link(&self, id: &str, event_id: Option<String>) -> AppResult<LinkTest> {
        use flow_trigger::admission::{APP_EVENT_HEADER, APP_ID_HEADER, APP_STATUS_HEADER};

        let app_id = id.to_owned();
        let (slug, event_field) = self
            .db
            .call(move |s| {
                let app = s.mini_app(&app_id)?;
                let field = (app.settings.event.mode == flow_store::events::EventMode::GuestPicks)
                    .then(|| flow_store::events::event_field(&app.fields))
                    .flatten()
                    .map(|(key, _)| key);
                Ok((app.slug, field))
            })
            .await?;
        let settings = self.settings();
        let base = settings.public_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err("Set your own public address in Settings → Routines first".into());
        }
        let mut url = reqwest::Url::parse(&format!("{base}/apps/{slug}"))
            .map_err(|e| format!("Couldn't use the public address: {e}"))?;
        if let Some(event) = event_id.as_deref() {
            let key = event_field.ok_or("This form no longer lets guests pick an event")?;
            url.query_pairs_mut().append_pair(&key, event);
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::limited(3))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(match client.get(url.clone()).send().await {
            Err(e) => LinkTest {
                ok: false,
                status: None,
                message: format!("Couldn't reach {url}: {e}"),
            },
            Ok(r) => {
                let status = r.status().as_u16();
                let header = |name: &str| r.headers().get(name).and_then(|v| v.to_str().ok());
                let (ok, message) = match (header(APP_ID_HEADER), header(APP_STATUS_HEADER)) {
                    (Some(app), Some(state)) if app == id => match state {
                        "open" if r.status().is_success() && event_id.as_deref() == header(APP_EVENT_HEADER) =>
                            (true, "The link opens this Mini App's form for guests.".into()),
                        "open" if r.status().is_success() =>
                            (false, "The link opens this Mini App, but it did not select the intended event.".into()),
                        "closed" => (false, "The link reaches this Mini App, but registration is unavailable.".into()),
                        "event-unavailable" => (false, "The link reaches this Mini App, but its preselected event is unavailable.".into()),
                        "unpublished" => (false, "The link reaches this Mini App, but it isn't published.".into()),
                        _ => (false, format!("This Mini App answered {status} without an open form.")),
                    },
                    _ if r.status().is_success() => (false, "The address responded, but it did not serve this Mini App. Check the address in Settings → Routines.".into()),
                    _ => (false, format!("The address answered {status} without serving this Mini App.")),
                };
                LinkTest {
                    ok,
                    status: Some(status),
                    message,
                }
            }
        })
    }

    /// **Test link** for a published workflow's Form trigger (#259): fetches
    /// the exact link Live shows and checks that it serves this form, open
    /// for answers. It only reads the page: nothing is submitted.
    pub async fn test_form_link(&self, workflow_id: &str, url: &str) -> AppResult<LinkTest> {
        let settings = self.settings();
        let id = workflow_id.to_string();
        let wanted = url.to_string();
        let port = settings.webhook_port;
        let served = settings.published_webhooks;
        let expected = self
            .db
            .call(move |s| {
                let Some(published) = s.published(&id)? else {
                    return Ok(None);
                };
                let revision = s.revision(&published.revision_id)?;
                Ok(revision
                    .workflow
                    .nodes
                    .iter()
                    .filter(|n| n.kind == FORM)
                    .find(|n| flow_trigger::form_url(port, &webhook_path(&id, &n.config)) == wanted)
                    .map(|n| {
                        let title = n.config["title"]
                            .as_str()
                            .filter(|t| !t.trim().is_empty())
                            .unwrap_or("Form")
                            .to_string();
                        (title, revision.number)
                    }))
            })
            .await?;
        if !served {
            return Ok(LinkTest {
                ok: false,
                status: None,
                message: "Published webhooks and forms are off in Settings → Routines, so nothing serves this link.".into(),
            });
        }
        let Some((title, number)) = expected else {
            return Err(
                "This link isn't a Form trigger of the workflow's published revision".into(),
            );
        };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        let local = reqwest::Url::parse(url)
            .ok()
            .and_then(|u| {
                u.host_str()
                    .map(|h| matches!(h, "127.0.0.1" | "localhost" | "::1" | "[::1]"))
            })
            .unwrap_or(false);
        let only_here = if local {
            " It's a link for this computer only, so this doesn't show that another device can reach it."
        } else {
            ""
        };
        Ok(match client.get(url).send().await {
            Err(e) => LinkTest {
                ok: false,
                status: None,
                message: format!(
                    "Couldn't reach this link ({}). Is the background runner running?",
                    if e.is_timeout() {
                        "it timed out"
                    } else {
                        "nothing answered"
                    }
                ),
            },
            Ok(r) => {
                let status = r.status().as_u16();
                let success = r.status().is_success();
                let body = r.text().await.unwrap_or_default();
                let heading = format!("<h1>{}</h1>", escape_html(&title));
                let (ok, message) = if success
                    && body.contains(&heading)
                    && body.contains(r#"<form method="post">"#)
                {
                    (
                        true,
                        format!(
                            "The link opens “{title}” from r{number} and is taking answers. Nothing was submitted.{only_here}"
                        ),
                    )
                } else if body.contains("This form is paused") {
                    (
                        false,
                        "The runner answered, but this form is paused, so it isn't taking answers."
                            .to_string(),
                    )
                } else if status == 404 {
                    (false, "The runner answered, but this form isn't open: its workflow's triggers are off.".to_string())
                } else if success {
                    (
                        false,
                        format!(
                            "The link answered, but not with “{title}” taking answers. Publish again, or check the runner."
                        ),
                    )
                } else {
                    (false, format!("The form answered {status}."))
                };
                LinkTest {
                    ok,
                    status: Some(status),
                    message,
                }
            }
        })
    }

    async fn supervise(&self) {
        let wanted = self.wanted().await;
        let (supervisor, dir) = (self.supervisor.clone(), self.data_dir.clone());
        let _ = tokio::task::spawn_blocking(move || supervisor.sync(dir.as_deref(), wanted)).await;
    }

    fn runner_now(&self, wanted: bool) -> RunnerStatus {
        let dir = self.data_dir.as_deref();
        RunnerStatus {
            online: dir.is_some_and(RunnerLock::is_held),
            agent: self.supervisor.status(dir, wanted),
            data_dir: dir.map(|d| d.display().to_string()),
        }
    }

    /// A routine's **Live** status (for a workflow that isn't published:
    /// whether it could be, and the runner).
    pub async fn status(&self, workflow_id: &str) -> AppResult<RoutineStatus> {
        let runner = self.runner().await;
        let history = self.history(workflow_id).await?;
        let id = workflow_id.to_string();
        let engine = self.engine.clone();
        let settings = self.settings();
        let github_api = self.github_api.clone();
        self.db
            .call(move |s| {
                let draft = s.load(&id)?;
                let published = s.published(&id)?;
                let revision = match &published {
                    Some(p) => Some(s.revision(&p.revision_id)?),
                    None => None,
                };
                let mut cursors = Vec::new();
                if let Some(r) = &revision {
                    for node in r.workflow.nodes.iter().filter(|n| n.kind == SCHEDULE) {
                        cursors.push((node.config.clone(), s.trigger_cursor(&id, &node.id)?));
                    }
                }
                let mut queue = Vec::new();
                for q in s.queue(Some(&id))? {
                    if matches!(q.state, QueueState::Queued | QueueState::Running) {
                        let number = s.revision(&q.revision_id).map(|r| r.number).unwrap_or(0);
                        queue.push(queue_item(&q, number));
                    }
                }
                let forms = match &revision {
                    Some(r) if settings.published_webhooks => r
                        .workflow
                        .nodes
                        .iter()
                        .filter(|n| n.kind == FORM)
                        .map(|n| {
                            flow_trigger::form_url(
                                settings.webhook_port,
                                &webhook_path(&id, &n.config),
                            )
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let webhooks = match &revision {
                    Some(r) if settings.published_webhooks => r
                        .workflow
                        .nodes
                        .iter()
                        .filter(|n| n.kind == WEBHOOK)
                        .map(|n| published_webhook(&id, settings.webhook_port, n))
                        .collect(),
                    _ => Vec::new(),
                };
                let mut problems: Vec<String> = match check(&engine, &draft, &settings) {
                    Ok(()) => Vec::new(),
                    Err(e) => e.lines().map(String::from).collect(),
                };
                problems.extend(connection_problems(
                    &draft,
                    &s.list_connections()?,
                    &github_api,
                ));
                Ok(live(LiveParts {
                    draft,
                    published,
                    revision,
                    cursors,
                    queue,
                    problems,
                    last_run: history.into_iter().next(),
                    runner,
                    forms,
                    webhooks,
                    now: Utc::now(),
                }))
            })
            .await
    }

    /// Every published routine's status.
    pub async fn statuses(&self) -> AppResult<Vec<RoutineStatus>> {
        let ids: Vec<String> = self
            .db
            .call(|s| {
                Ok(s.published_all()?
                    .into_iter()
                    .map(|p| p.workflow_id)
                    .collect())
            })
            .await?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(self.status(&id).await?);
        }
        Ok(out)
    }

    /// The runs the background runner admitted for a workflow, newest
    /// first (at most [`HISTORY_SHOWN`]), with their revision and what
    /// they showed. Runs started in the editor aren't listed.
    pub async fn history(&self, workflow_id: &str) -> AppResult<Vec<RoutineRun>> {
        let id = workflow_id.to_string();
        self.db
            .call(move |s| {
                let runs = s.list_runs(&id)?;
                let ids: Vec<String> = runs.iter().map(|r| r.id.clone()).collect();
                let queued: std::collections::HashMap<String, QueuedRun> = s
                    .queued_runs(&ids)?
                    .into_iter()
                    .map(|q| (q.run_id.clone(), q))
                    .collect();
                let rerun: HashSet<String> = s.reruns_of(&ids)?.into_iter().collect();
                let published = s.is_published(&id)?;
                let mut numbers = std::collections::HashMap::new();
                let mut out = Vec::new();
                for run in runs {
                    let Some(q) = queued.get(&run.id) else {
                        continue;
                    };
                    if out.len() == HISTORY_SHOWN {
                        break;
                    }
                    let number = match numbers.get(&q.revision_id) {
                        Some(n) => *n,
                        None => {
                            let n = s.revision(&q.revision_id).map(|r| r.number).unwrap_or(0);
                            numbers.insert(q.revision_id.clone(), n);
                            n
                        }
                    };
                    let (shown, catch_up) = match s.load_run(&run.id) {
                        Ok(record) => (
                            flow_runtime::shown(&record)
                                .into_iter()
                                .map(|sh| ShownOutput {
                                    node: sh.node,
                                    title: sh.title,
                                    value: sh.value,
                                    format: sh.format,
                                })
                                .collect(),
                            catch_ups(&record),
                        ),
                        Err(_) => (Vec::new(), Vec::new()),
                    };
                    let was_rerun = rerun.contains(&run.id);
                    out.push(RoutineRun {
                        can_rerun: published
                            && !was_rerun
                            && q.state == QueueState::Interrupted
                            && run.status == RunStatus::Interrupted,
                        rerun: was_rerun,
                        revision: number,
                        revision_id: q.revision_id.clone(),
                        rerun_of: q.rerun_of.clone(),
                        shown,
                        labels: Vec::new(),
                        catch_up,
                        run,
                    });
                }
                let listed: Vec<String> = out.iter().map(|r| r.run.id.clone()).collect();
                for p in s.label_proposals_of(&listed)? {
                    if let Some(r) = out.iter_mut().find(|r| r.run.id == p.run_id) {
                        r.labels.push(p);
                    }
                }
                Ok(out)
            })
            .await
    }
}

impl Routines {
    /// **Save as test**, first step: a History run as a test case to
    /// review (Phase 6, [`crate::cases`]).
    pub async fn capture_test(&self, run_id: &str) -> AppResult<CaseDraft> {
        cases::capture(&self.db, run_id).await
    }

    /// Saves a reviewed test case, its redacted values replaced first.
    pub async fn save_test(&self, case: NewCase) -> AppResult<TestCase> {
        cases::save(&self.db, case).await
    }

    /// A workflow's saved tests, flagged with nodes the draft lost.
    pub async fn tests(&self, workflow_id: &str) -> AppResult<Vec<TestCase>> {
        cases::list(&self.db, workflow_id).await
    }

    pub async fn delete_test(&self, test_id: &str) -> AppResult<()> {
        cases::delete(&self.db, test_id).await
    }

    /// Runs a workflow's saved tests (all, or `only` these) against its
    /// saved draft, with the runner's node kinds and nothing saved.
    pub async fn run_tests(
        &self,
        workflow_id: &str,
        only: Option<&[String]>,
    ) -> AppResult<TestReport> {
        cases::run(&self.db, &self.engine, workflow_id, only).await
    }
}

fn this_failed(e: &str) -> RunnerStatus {
    RunnerStatus {
        online: false,
        agent: AgentStatus {
            state: crate::supervisor::AgentState::Unsupported,
            repairable: false,
            detail: format!("Couldn't check the runner: {e}"),
            label: None,
            plist: None,
            program: None,
            pid: None,
            last_exit: None,
        },
        data_dir: None,
    }
}

fn queue_item(q: &QueuedRun, revision: i64) -> QueueItem {
    QueueItem {
        run_id: q.run_id.clone(),
        revision,
        detail: q.detail.clone(),
        state: match q.state {
            QueueState::Running => "running".into(),
            _ => "queued".into(),
        },
        admitted_at: q.admitted_at,
        scheduled_at: q.scheduled_at,
    }
}

struct LiveParts {
    draft: Workflow,
    published: Option<Published>,
    revision: Option<Revision>,
    /// Each schedule of the active revision: its config and cursor.
    cursors: Vec<(Value, Option<i64>)>,
    queue: Vec<QueueItem>,
    problems: Vec<String>,
    last_run: Option<RoutineRun>,
    runner: RunnerStatus,
    forms: Vec<String>,
    webhooks: Vec<PublishedWebhook>,
    now: DateTime<Utc>,
}

fn node_catalog() -> &'static HashMap<String, flow_core::NodeDescriptor> {
    static CATALOG: std::sync::OnceLock<HashMap<String, flow_core::NodeDescriptor>> =
        std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        flow_nodes::catalog()
            .into_iter()
            .map(|d| (d.kind.clone(), d))
            .collect()
    })
}

fn is_sensitive_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    [
        "secret",
        "accesscode",
        "access_code",
        "token",
        "password",
        "apikey",
        "api_key",
        "authorization",
        "cookie",
        "signature",
        "privatekey",
        "private_key",
    ]
    .iter()
    .any(|word| k.contains(word))
}

pub(crate) fn mask_json_secrets(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let next = if is_sensitive_key(k) {
                        Value::String("[masked]".into())
                    } else {
                        mask_json_secrets(v)
                    };
                    (k.clone(), next)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(mask_json_secrets).collect()),
        Value::String(s) if s.contains("secrets.") => Value::String("<secret>".into()),
        other => other.clone(),
    }
}

fn published_webhook(workflow_id: &str, port: u16, node: &flow_core::Node) -> PublishedWebhook {
    let method = node.config["method"]
        .as_str()
        .unwrap_or("POST")
        .trim()
        .to_uppercase();
    let method = if method.is_empty() {
        "POST".to_string()
    } else {
        method
    };
    let path = webhook_path(workflow_id, &node.config);
    let has_secret = !node.config["secret"]
        .as_str()
        .unwrap_or("")
        .trim()
        .is_empty();
    let delivery_id_header = node.config["deliveryIdHeader"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let sample_body = if method == "GET" {
        None
    } else {
        node.config["testBody"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|raw| match serde_json::from_str::<Value>(raw) {
                Ok(val) => serde_json::to_string(&mask_json_secrets(&val)).unwrap_or_default(),
                Err(_) if raw.contains("secrets.") => "{\"sample\": \"<masked>\"}".to_string(),
                Err(_) => raw.split_whitespace().collect::<Vec<_>>().join(" "),
            })
    };
    let label = node
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Webhook")
        .to_string();
    PublishedWebhook {
        node: node.id.clone(),
        label,
        method,
        url: flow_trigger::webhook_url(port, &path),
        has_secret,
        delivery_id_header,
        sample_body,
    }
}

fn node_category(kind: &str) -> &'static str {
    if kind.starts_with("trigger.") {
        "trigger"
    } else if kind.starts_with("output.") {
        "output"
    } else {
        "step"
    }
}

fn node_title(node: &flow_core::Node) -> String {
    node.label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| node_catalog().get(&node.kind).map(|d| d.label.clone()))
        .unwrap_or_else(|| node.kind.clone())
}

fn preview_value(v: &Value) -> String {
    let masked = mask_json_secrets(v);
    let raw = match &masked {
        Value::Null => "(empty)".into(),
        Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            let clean = s.split_whitespace().collect::<Vec<_>>().join(" ");
            if clean.is_empty() {
                "(empty)".into()
            } else {
                format!("“{clean}”")
            }
        }
        other => other.to_string(),
    };
    if raw.chars().count() > 56 {
        format!("{}…", raw.chars().take(55).collect::<String>())
    } else {
        raw
    }
}

fn is_empty_secret(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        _ => false,
    }
}

fn humanize_key(key: &str) -> String {
    let mut out = String::new();
    for (i, ch) in key.chars().enumerate() {
        if ch == '_' || ch == '-' {
            out.push(' ');
        } else if ch.is_uppercase() && i > 0 {
            out.push(' ');
            out.extend(ch.to_lowercase());
        } else if i == 0 {
            out.extend(ch.to_uppercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn diff_revision(published: &Workflow, draft: &Workflow) -> RevisionChanges {
    let mut items = Vec::new();
    if published.name != draft.name {
        items.push(RevisionChange {
            kind: "step".into(),
            change: "changed".into(),
            target: "Workflow name".into(),
            details: vec![format!("“{}” → “{}”", published.name, draft.name)],
        });
    }

    // Bindings / connection permission changes.
    let pub_bindings = bindings(published);
    let draft_bindings = bindings(draft);
    let pub_bmap: HashMap<(&str, &str), &Binding> = pub_bindings
        .iter()
        .map(|b| ((b.node.as_str(), b.service.as_str()), b))
        .collect();
    let draft_bmap: HashMap<(&str, &str), &Binding> = draft_bindings
        .iter()
        .map(|b| ((b.node.as_str(), b.service.as_str()), b))
        .collect();
    for b in &draft_bindings {
        match pub_bmap.get(&(b.node.as_str(), b.service.as_str())) {
            None => items.push(RevisionChange {
                kind: "connection".into(),
                change: "added".into(),
                target: format!("{} ({})", b.service, b.connection),
                details: vec![format!("{} · {} ({})", b.label, b.resource, b.permission)],
            }),
            Some(old) if *old != b => {
                let mut details = Vec::new();
                if old.connection != b.connection {
                    details.push(format!(
                        "Connection: `{}` → `{}`",
                        old.connection, b.connection
                    ));
                }
                if old.resource != b.resource {
                    details.push(format!("Resource: {} → {}", old.resource, b.resource));
                }
                if old.permission != b.permission {
                    details.push(format!("Permission: {} → {}", old.permission, b.permission));
                }
                if details.is_empty() {
                    details.push(format!("{} updated", b.label));
                }
                items.push(RevisionChange {
                    kind: "connection".into(),
                    change: "changed".into(),
                    target: format!("{} ({})", b.service, b.connection),
                    details,
                });
            }
            _ => {}
        }
    }
    for b in &pub_bindings {
        if !draft_bmap.contains_key(&(b.node.as_str(), b.service.as_str())) {
            items.push(RevisionChange {
                kind: "connection".into(),
                change: "removed".into(),
                target: format!("{} ({})", b.service, b.connection),
                details: vec![format!("{} · {}", b.label, b.resource)],
            });
        }
    }

    // Node changes (triggers, steps, outputs).
    let pub_nodes: HashMap<&str, &flow_core::Node> =
        published.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let draft_nodes: HashMap<&str, &flow_core::Node> =
        draft.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let catalog = node_catalog();

    for n in &draft.nodes {
        match pub_nodes.get(n.id.as_str()) {
            None => items.push(RevisionChange {
                kind: node_category(&n.kind).into(),
                change: "added".into(),
                target: node_title(n),
                details: vec![
                    catalog
                        .get(&n.kind)
                        .map(|d| d.label.clone())
                        .unwrap_or_else(|| n.kind.clone()),
                ],
            }),
            Some(old) => {
                let mut details = Vec::new();
                if old.kind != n.kind {
                    let old_k = catalog
                        .get(&old.kind)
                        .map(|d| d.label.as_str())
                        .unwrap_or(&old.kind);
                    let new_k = catalog
                        .get(&n.kind)
                        .map(|d| d.label.as_str())
                        .unwrap_or(&n.kind);
                    details.push(format!("Type: {old_k} → {new_k}"));
                }
                if old.label != n.label {
                    details.push(format!(
                        "Name: {} → {}",
                        old.label.as_deref().unwrap_or("(default)"),
                        n.label.as_deref().unwrap_or("(default)")
                    ));
                }
                if old.pinned != n.pinned {
                    details.push("Saved result updated".into());
                }
                let props = catalog
                    .get(&n.kind)
                    .and_then(|d| d.config_schema["properties"].as_object());
                let old_cfg = old.config.as_object();
                let new_cfg = n.config.as_object();
                let mut keys: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
                if let Some(m) = old_cfg {
                    keys.extend(m.keys().map(String::as_str));
                }
                if let Some(m) = new_cfg {
                    keys.extend(m.keys().map(String::as_str));
                }
                for key in keys {
                    let ov = old_cfg.and_then(|m| m.get(key)).unwrap_or(&Value::Null);
                    let nv = new_cfg.and_then(|m| m.get(key)).unwrap_or(&Value::Null);
                    if ov == nv {
                        continue;
                    }
                    let prop = props.and_then(|p| p.get(key));
                    let field_label = prop
                        .and_then(|p| p["title"].as_str())
                        .map(String::from)
                        .unwrap_or_else(|| humanize_key(key));
                    let is_secret =
                        prop.is_some_and(|p| p["x-widget"] == "secret") || is_sensitive_key(key);
                    if is_secret {
                        let status = match (is_empty_secret(ov), is_empty_secret(nv)) {
                            (true, false) => "set (masked)",
                            (false, true) => "cleared (masked)",
                            _ => "updated (masked)",
                        };
                        details.push(format!("{field_label}: {status}"));
                    } else {
                        details.push(format!(
                            "{field_label}: {} → {}",
                            preview_value(ov),
                            preview_value(nv)
                        ));
                    }
                }
                if !details.is_empty() {
                    items.push(RevisionChange {
                        kind: node_category(&n.kind).into(),
                        change: "changed".into(),
                        target: node_title(n),
                        details,
                    });
                }
            }
        }
    }
    for old in &published.nodes {
        if !draft_nodes.contains_key(old.id.as_str()) {
            items.push(RevisionChange {
                kind: node_category(&old.kind).into(),
                change: "removed".into(),
                target: node_title(old),
                details: vec![
                    catalog
                        .get(&old.kind)
                        .map(|d| d.label.clone())
                        .unwrap_or_else(|| old.kind.clone()),
                ],
            });
        }
    }

    // Wiring / edge changes.
    let edge_label = |wf: &Workflow, node_id: &str| {
        wf.nodes
            .iter()
            .find(|n| n.id == node_id)
            .map(node_title)
            .unwrap_or_else(|| node_id.to_string())
    };
    let pub_edges: HashSet<(&str, &str, &str, &str)> = published
        .edges
        .iter()
        .map(|e| {
            (
                e.source.as_str(),
                e.source_port.as_str(),
                e.target.as_str(),
                e.target_port.as_str(),
            )
        })
        .collect();
    let draft_edges: HashSet<(&str, &str, &str, &str)> = draft
        .edges
        .iter()
        .map(|e| {
            (
                e.source.as_str(),
                e.source_port.as_str(),
                e.target.as_str(),
                e.target_port.as_str(),
            )
        })
        .collect();
    for e in &draft.edges {
        let key = (
            e.source.as_str(),
            e.source_port.as_str(),
            e.target.as_str(),
            e.target_port.as_str(),
        );
        if !pub_edges.contains(&key) {
            items.push(RevisionChange {
                kind: "wiring".into(),
                change: "added".into(),
                target: format!(
                    "{} → {}",
                    edge_label(draft, &e.source),
                    edge_label(draft, &e.target)
                ),
                details: vec![format!("{} → {}", e.source_port, e.target_port)],
            });
        }
    }
    for e in &published.edges {
        let key = (
            e.source.as_str(),
            e.source_port.as_str(),
            e.target.as_str(),
            e.target_port.as_str(),
        );
        if !draft_edges.contains(&key) {
            items.push(RevisionChange {
                kind: "wiring".into(),
                change: "removed".into(),
                target: format!(
                    "{} → {}",
                    edge_label(published, &e.source),
                    edge_label(published, &e.target)
                ),
                details: vec![format!("{} → {}", e.source_port, e.target_port)],
            });
        }
    }

    let layout_only = items.is_empty();
    RevisionChanges { items, layout_only }
}

fn live(p: LiveParts) -> RoutineStatus {
    let paused_at = p.published.as_ref().and_then(|x| x.paused_at);
    let (mut next_run, mut overdue_since) = (None::<i64>, None::<i64>);
    if let (Some(published), None) = (&p.published, paused_at) {
        for (config, cursor) in &p.cursors {
            let Ok(spec) = cron_of(config) else { continue };
            if let Some(at) = spec.next_after(p.now) {
                let at = at.timestamp_millis();
                next_run = Some(next_run.map_or(at, |n| n.min(at)));
            }
            let from = Utc
                .timestamp_millis_opt(cursor.unwrap_or(published.published_at))
                .single()
                .unwrap_or(p.now)
                .max(p.now - LOOKBACK);
            if let Some(due) = spec.next_after(from)
                // A grace period: a runner admits a due time within its poll.
                && due + chrono::Duration::seconds(15) < p.now
            {
                let due = due.timestamp_millis();
                overdue_since = Some(overdue_since.map_or(due, |o| o.min(due)));
            }
        }
    }
    let unpublished_edits = p.revision.as_ref().is_some_and(|r| r.workflow != p.draft);
    let unpublished_changes = p
        .revision
        .as_ref()
        .filter(|r| r.workflow != p.draft)
        .map(|r| diff_revision(&r.workflow, &p.draft));
    RoutineStatus {
        workflow_id: p.draft.id.clone(),
        revision: p.published.as_ref().map(|x| RevisionInfo {
            id: x.revision_id.clone(),
            number: x.number,
            published_at: x.published_at,
            bindings: p
                .revision
                .as_ref()
                .map(|r| bindings(&r.workflow))
                .unwrap_or_default(),
        }),
        paused_at,
        unpublished_edits,
        problems: p.problems,
        draft_bindings: bindings(&p.draft),
        next_run,
        overdue_since,
        last_run: p.last_run,
        queue: p.queue,
        runner: p.runner,
        forms: p.forms,
        webhooks: p.webhooks,
        unpublished_changes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_core::{Edge, Frame, Node, Position};
    use serde_json::json;

    #[test]
    fn published_webhook_omits_secrets_and_masks_sample_body() {
        let node = Node {
            id: "hook-1".into(),
            kind: WEBHOOK.into(),
            label: Some("Order hook".into()),
            position: Position { x: 0.0, y: 0.0 },
            config: json!({
                "method": "post",
                "path": "orders",
                "secret": "whsec_top_secret",
                "deliveryIdHeader": "X-Delivery-Id",
                "testBody": "{\"event\":\"paid\",\"token\":\"tok_123\"}"
            }),
            pinned: None,
        };
        let info = published_webhook("wf-1", 4321, &node);
        assert_eq!(info.node, "hook-1");
        assert_eq!(info.label, "Order hook");
        assert_eq!(info.method, "POST");
        assert!(info.url.ends_with(":4321/hooks/orders"), "{}", info.url);
        assert!(info.has_secret);
        assert_eq!(info.delivery_id_header.as_deref(), Some("X-Delivery-Id"));
        let sample = info.sample_body.as_deref().unwrap();
        assert!(!sample.contains("tok_123"), "{sample}");
        assert!(!sample.contains("whsec_top_secret"), "{sample}");
        assert!(sample.contains("[masked]"), "{sample}");
    }

    #[test]
    fn diff_revision_reports_layout_only_vs_semantic_changes_and_masks_secrets() {
        let published = Workflow {
            id: "wf-1".into(),
            name: "Order flow".into(),
            nodes: vec![
                Node {
                    id: "t1".into(),
                    kind: WEBHOOK.into(),
                    label: Some("Incoming hook".into()),
                    position: Position { x: 0.0, y: 0.0 },
                    config: json!({
                        "path": "orders",
                        "secret": "whsec_old"
                    }),
                    pinned: None,
                },
                Node {
                    id: "d1".into(),
                    kind: DISPLAY.into(),
                    label: Some("Reply".into()),
                    position: Position { x: 240.0, y: 0.0 },
                    config: json!({ "title": "Old title" }),
                    pinned: None,
                },
            ],
            edges: vec![Edge {
                id: "e1".into(),
                source: "t1".into(),
                source_port: "out".into(),
                target: "d1".into(),
                target_port: "in".into(),
            }],
            ..Default::default()
        };

        let mut layout_draft = published.clone();
        layout_draft.frames.push(Frame {
            id: "f1".into(),
            title: "Inputs".into(),
            color: "slate".into(),
            position: Position { x: 10.0, y: 10.0 },
            width: 320.0,
            height: 220.0,
        });
        layout_draft.nodes[0].position = Position { x: 40.0, y: 20.0 };
        let layout_diff = diff_revision(&published, &layout_draft);
        assert!(layout_diff.layout_only);
        assert!(layout_diff.items.is_empty());

        let mut semantic_draft = published.clone();
        semantic_draft.name = "Order flow v2".into();
        semantic_draft.nodes[0].config = json!({
            "path": "orders-v2",
            "secret": "whsec_new"
        });
        semantic_draft.nodes[1].config = json!({ "title": "New title" });
        semantic_draft.nodes.push(Node {
            id: "g1".into(),
            kind: GITHUB_ISSUES.into(),
            label: Some("List issues".into()),
            position: Position { x: 360.0, y: 0.0 },
            config: json!({ "connection": "gh", "repository": "acme/repo" }),
            pinned: None,
        });
        semantic_draft.nodes.push(Node {
            id: "d2".into(),
            kind: DISPLAY.into(),
            label: Some("Audit".into()),
            position: Position { x: 480.0, y: 0.0 },
            config: json!({}),
            pinned: None,
        });
        semantic_draft.edges.push(Edge {
            id: "e2".into(),
            source: "d1".into(),
            source_port: "out".into(),
            target: "d2".into(),
            target_port: "in".into(),
        });

        let diff = diff_revision(&published, &semantic_draft);
        assert!(!diff.layout_only);
        let serialized = serde_json::to_string(&diff).unwrap();
        assert!(!serialized.contains("whsec_old"), "{serialized}");
        assert!(!serialized.contains("whsec_new"), "{serialized}");
        assert!(serialized.contains("updated (masked)"), "{serialized}");
        assert!(
            diff.items
                .iter()
                .any(|c| c.kind == "connection" && c.change == "added")
        );
        assert!(
            diff.items
                .iter()
                .any(|c| c.kind == "trigger" && c.change == "changed")
        );
        assert!(
            diff.items
                .iter()
                .any(|c| c.kind == "output" && c.change == "added")
        );
        assert!(
            diff.items
                .iter()
                .any(|c| c.kind == "wiring" && c.change == "added")
        );
    }
}
