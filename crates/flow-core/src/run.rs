//! What a run leaves behind: statuses, per-node traces and the run record
//! that the history keeps. The engine produces these; storage and the UI
//! read them, so they live here rather than in the engine.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::Workflow;

/// Values by port id. Inputs that take several edges hold an array of the
/// values that arrived, in edge order.
pub type Ports = serde_json::Map<String, Value>;

/// How a node's run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum NodeStatus {
    Done,
    Failed,
    /// Never ran: its branch wasn't taken, or something upstream failed.
    Skipped,
    Cancelled,
    /// Paused, waiting for an answer (an approval, a webhook). Only seen in
    /// a saved checkpoint: a node that finishes leaves it.
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RunStatus {
    Succeeded,
    Failed,
    Cancelled,
    /// Still going. A run saved with this status is a checkpoint; one left
    /// so after the app quit was interrupted.
    Running,
    /// Still going, and paused on at least one [`Wait`].
    Waiting,
    /// A published routine's run that was going when the background
    /// runner stopped. Its in-flight step may or may not have taken
    /// effect, so it isn't retried on its own.
    Interrupted,
}

impl RunStatus {
    /// Whether the run has ended.
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }
}

/// What a paused node waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum WaitKind {
    /// A person picks one of the options (Approve node, an agent's ask).
    Approval,
    /// A request to the webhook server at `/wait/<correlation>`.
    Webhook,
    /// A person fills in the wait's `fields` (Wait for answers node), in
    /// the app or at its signed link.
    Form,
}

/// A node paused until someone (or something) answers it. The run keeps
/// going elsewhere; the node resumes when [`Answer`]ed or at its deadline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Wait {
    /// Unique within the run, and the same when the run is resumed after a
    /// restart: the node id, `#<iteration>` inside a loop, and for an
    /// agent's ask `/tool:<name>:<hash of the arguments>`.
    pub key: String,
    pub node: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub iteration: Option<u32>,
    pub kind: WaitKind,
    /// What the person is asked, or what the run waits for.
    pub message: String,
    /// The choices of an approval.
    #[serde(default)]
    pub options: Vec<String>,
    /// For a form wait: the fields to fill in, as a Form node lists them.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    #[ts(as = "Option<Value>", optional)]
    pub fields: Value,
    /// For a webhook wait: the key a request names in `/wait/<key>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub correlation: Option<String>,
    /// When the wait began, in ms since the Unix epoch.
    #[ts(type = "number")]
    pub since: i64,
    /// When it gives up (ms since the epoch); none waits until answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub deadline: Option<i64>,
}

impl Wait {
    pub fn is_notion_write_key(key: &str) -> bool {
        key.rsplit_once('/')
            .is_some_and(|(_, suffix)| suffix.starts_with("notion-write:"))
    }

    pub fn is_notion_write(&self) -> bool {
        self.kind == WaitKind::Approval && Self::is_notion_write_key(&self.key)
    }
}

/// How a [`Wait`] was answered.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Answer {
    /// The option picked, for an approval.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub choice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub comment: Option<String>,
    /// Where the answer came from: `preview`, `inbox`, `link` or `webhook`.
    pub via: String,
    /// What came with it: a webhook request's `{ method, body, headers,
    /// query }`, or a form wait's answers keyed by field.
    pub data: Value,
}

/// Where a node's outputs came from when it didn't execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Origin {
    /// Mock data pinned on the node.
    Pinned,
    /// The previous run's outputs, kept for a re-run from a later node.
    Reused,
}

/// Tokens a node's model calls used, summed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TokenUsage {
    /// The model of the last call.
    pub model: String,
    #[ts(type = "number")]
    pub input_tokens: u64,
    #[ts(type = "number")]
    pub output_tokens: u64,
    pub calls: u32,
}

/// One node's part of a finished run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NodeTrace {
    pub status: NodeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub inputs: Option<Ports>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outputs: Option<Ports>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    /// When it started, in ms after the run started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub started_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub iterations: Option<u32>,
    #[serde(default)]
    pub retries: u32,
    #[serde(default)]
    pub logs: Vec<String>,
    /// Streamed text (model tokens).
    #[serde(default)]
    pub tokens: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub usage: Option<TokenUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin: Option<Origin>,
    /// Why it failed, when a person can fix it (for **Inbox**).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fault: Option<Fault>,
}

/// Why a node failed, in a form the app can act on rather than a sentence
/// (docs/ROUTINE-INBOX-PLAN.md, Phase 2): a failure a person can fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Fault {
    /// What's wrong: [`Fault::REAUTHORIZE`].
    pub reason: String,
    /// The id of the connection to fix.
    pub connection: String,
}

impl Fault {
    /// The connection has no value saved, or the service refused it: the
    /// author has to set it again in Settings → Connections.
    pub const REAUTHORIZE: &'static str = "reauthorize";

    pub fn reauthorize(connection: impl Into<String>) -> Self {
        Self {
            reason: Self::REAUTHORIZE.into(),
            connection: connection.into(),
        }
    }
}

/// A node that hasn't finished; a run that ends first leaves it skipped.
impl Default for NodeTrace {
    fn default() -> Self {
        Self {
            status: NodeStatus::Skipped,
            inputs: None,
            outputs: None,
            error: None,
            reason: None,
            started_ms: None,
            duration_ms: None,
            iterations: None,
            retries: 0,
            logs: Vec::new(),
            tokens: String::new(),
            usage: None,
            origin: None,
            fault: None,
        }
    }
}

/// What started a run that no one started by hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunTrigger {
    /// The trigger node's kind, e.g. `trigger.webhook`.
    pub kind: String,
    /// The trigger node's id.
    pub node: String,
    /// A one-line description for the history, e.g. `POST /hooks/digest`.
    pub detail: String,
    /// Set when another workflow's Call workflow node started the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent: Option<RunParent>,
}

/// The run and node that started a sub-workflow run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunParent {
    pub run_id: String,
    /// The Call workflow node in the parent run.
    pub node_id: String,
    /// How deep the call chain is: 1 for a workflow called by a top-level
    /// run, 2 for one called from that, and so on.
    pub depth: u32,
}

/// A finished run: what went in, the graph it ran, and every node's trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunRecord {
    pub id: String,
    pub workflow_id: String,
    /// Milliseconds since the Unix epoch.
    #[ts(type = "number")]
    pub started_at: i64,
    #[ts(type = "number")]
    pub duration_ms: u64,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    /// The run's input payload (the Manual trigger's form).
    pub input: Value,
    /// For a re-run: the node it started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from_node: Option<String>,
    /// Set when a schedule, webhook or file watcher started the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trigger: Option<RunTrigger>,
    /// The workflow as it was when the run started.
    pub workflow: Workflow,
    pub nodes: BTreeMap<String, NodeTrace>,
    /// The waits still open: what a `waiting` run is paused on.
    #[serde(default)]
    pub waits: Vec<Wait>,
}

impl RunRecord {
    /// Input plus output tokens over every node.
    pub fn total_tokens(&self) -> u64 {
        self.nodes
            .values()
            .filter_map(|n| n.usage.as_ref())
            .map(|u| u.input_tokens + u.output_tokens)
            .sum()
    }

    pub fn summary(&self) -> RunSummary {
        RunSummary {
            id: self.id.clone(),
            workflow_id: self.workflow_id.clone(),
            started_at: self.started_at,
            duration_ms: self.duration_ms,
            status: self.status,
            error: self.error.clone(),
            input: self.input.clone(),
            from_node: self.from_node.clone(),
            tokens: self.total_tokens(),
            trigger: self.trigger.clone(),
        }
    }
}

/// A history row: a run without its traces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunSummary {
    pub id: String,
    pub workflow_id: String,
    #[ts(type = "number")]
    pub started_at: i64,
    #[ts(type = "number")]
    pub duration_ms: u64,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    pub input: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from_node: Option<String>,
    #[ts(type = "number")]
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trigger: Option<RunTrigger>,
}
