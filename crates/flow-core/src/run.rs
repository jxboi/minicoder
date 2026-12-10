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
    /// For a form wait asking with a mini app (**Ask with mini app**):
    /// which app and revision its `fields` came from, and the answers the
    /// run already knew. Kept across a restart, so the answer is checked
    /// against the revision that was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mini_app: Option<Box<WaitMiniApp>>,
}

/// The mini app a form wait asks with (docs/MINI-APPS-PLAN.md, Phase 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WaitMiniApp {
    pub id: String,
    pub name: String,
    /// The revision whose fields are asked; the answer is checked
    /// against it.
    #[ts(type = "number")]
    pub revision: i64,
    /// Answers filled in to start with, keyed by field: what the run
    /// already knew, each one that passes its field's check.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    #[ts(as = "Option<Value>", optional)]
    pub prefill: Value,
    /// Whether the answer is added to the app as a record.
    #[serde(default)]
    pub save: bool,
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

/// Log marker written by Notion write nodes immediately after an explicit Approve choice.
pub const NOTION_WRITE_APPROVED_LOG: &str = "Approved Notion write.";
/// Log marker written when destination discovery is cancelled before write review.
pub const NOTION_DESTINATION_CANCELLED_LOG: &str =
    "Destination selection cancelled. Nothing was written to Notion.";

/// Summarizes Notion write approval outcomes in plain language for Preview and History.
pub fn notion_write_outcome(record: &RunRecord) -> Option<String> {
    let mut outcomes: Vec<(String, String)> = Vec::new();
    for node in &record.workflow.nodes {
        let is_create = node.kind == "output.notion_create_page";
        let is_update = node.kind == "output.notion_update_page";
        if !is_create && !is_update {
            continue;
        }
        let Some(trace) = record.nodes.get(&node.id) else {
            continue;
        };
        let label = node
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if is_create {
                "Create Notion page"
            } else {
                "Update Notion page"
            })
            .to_string();
        let outcome = match trace.status {
            NodeStatus::Done => {
                let status = trace
                    .outputs
                    .as_ref()
                    .and_then(|o| o.get("out"))
                    .and_then(|v| v.get("status"))
                    .and_then(Value::as_str);
                match status {
                    Some("written") => Some(if is_create {
                        "Approved · Notion page created".to_string()
                    } else {
                        "Approved · Notion page updated".to_string()
                    }),
                    Some("rejected") => {
                        if trace
                            .logs
                            .iter()
                            .any(|l| l == NOTION_DESTINATION_CANCELLED_LOG)
                        {
                            Some("Cancelled · nothing was written".to_string())
                        } else {
                            Some("Rejected · nothing was written".to_string())
                        }
                    }
                    _ => None,
                }
            }
            NodeStatus::Failed => {
                let was_approved = trace.logs.iter().any(|l| l == NOTION_WRITE_APPROVED_LOG);
                if was_approved {
                    if trace
                        .error
                        .as_deref()
                        .is_some_and(|e| e.contains("delivery is uncertain"))
                    {
                        Some("Approved · delivery uncertain".to_string())
                    } else {
                        Some("Approved · write failed".to_string())
                    }
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(outcome) = outcome {
            outcomes.push((label, outcome));
        }
    }
    match outcomes.len() {
        0 => None,
        1 => Some(outcomes.remove(0).1),
        _ => {
            if outcomes.windows(2).all(|w| w[0].1 == w[1].1) {
                Some(outcomes.remove(0).1)
            } else {
                Some(
                    outcomes
                        .into_iter()
                        .map(|(label, outcome)| format!("{label}: {outcome}"))
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            }
        }
    }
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
            outcome: notion_write_outcome(self),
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
    /// Plain-language outcome of any Notion write approval in this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Node, Position};
    use serde_json::json;

    fn notion_record(nodes: Vec<(&str, &str, Option<&str>, NodeTrace)>) -> RunRecord {
        let mut traces = BTreeMap::new();
        let wf_nodes = nodes
            .into_iter()
            .map(|(id, kind, label, trace)| {
                traces.insert(id.to_string(), trace);
                Node {
                    id: id.to_string(),
                    kind: kind.to_string(),
                    label: label.map(String::from),
                    position: Position { x: 0.0, y: 0.0 },
                    config: Value::Null,
                    pinned: None,
                }
            })
            .collect();
        RunRecord {
            id: "run-1".into(),
            workflow_id: "wf-1".into(),
            started_at: 100,
            duration_ms: 50,
            status: RunStatus::Succeeded,
            error: None,
            input: Value::Null,
            from_node: None,
            trigger: None,
            workflow: Workflow {
                id: "wf-1".into(),
                name: "Test".into(),
                nodes: wf_nodes,
                ..Default::default()
            },
            nodes: traces,
            waits: Vec::new(),
        }
    }

    fn written_trace() -> NodeTrace {
        let mut outputs = Ports::new();
        outputs.insert("out".into(), json!({ "status": "written", "pageId": "p1" }));
        NodeTrace {
            status: NodeStatus::Done,
            outputs: Some(outputs),
            ..Default::default()
        }
    }

    fn rejected_trace(logs: Vec<&str>) -> NodeTrace {
        let mut outputs = Ports::new();
        outputs.insert("out".into(), json!({ "status": "rejected" }));
        NodeTrace {
            status: NodeStatus::Done,
            outputs: Some(outputs),
            logs: logs.into_iter().map(String::from).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn notion_write_outcome_distinguishes_reject_cancel_write_and_failures() {
        assert_eq!(
            notion_write_outcome(&notion_record(vec![(
                "n1",
                "output.notion_create_page",
                None,
                written_trace()
            )]))
            .as_deref(),
            Some("Approved · Notion page created")
        );
        assert_eq!(
            notion_write_outcome(&notion_record(vec![(
                "n1",
                "output.notion_update_page",
                None,
                written_trace()
            )]))
            .as_deref(),
            Some("Approved · Notion page updated")
        );
        assert_eq!(
            notion_write_outcome(&notion_record(vec![(
                "n1",
                "output.notion_create_page",
                None,
                rejected_trace(vec![
                    "Rejected Notion write. Nothing was written to Notion."
                ])
            )]))
            .as_deref(),
            Some("Rejected · nothing was written")
        );
        assert_eq!(
            notion_write_outcome(&notion_record(vec![(
                "n1",
                "output.notion_create_page",
                None,
                rejected_trace(vec![NOTION_DESTINATION_CANCELLED_LOG])
            )]))
            .as_deref(),
            Some("Cancelled · nothing was written")
        );
        assert_eq!(
            notion_write_outcome(&notion_record(vec![(
                "n1",
                "output.notion_create_page",
                None,
                NodeTrace {
                    status: NodeStatus::Failed,
                    logs: vec![NOTION_WRITE_APPROVED_LOG.into()],
                    error: Some("delivery is uncertain: timed out".into()),
                    ..Default::default()
                }
            )]))
            .as_deref(),
            Some("Approved · delivery uncertain")
        );
        assert_eq!(
            notion_write_outcome(&notion_record(vec![(
                "n1",
                "output.notion_create_page",
                None,
                NodeTrace {
                    status: NodeStatus::Failed,
                    logs: vec![NOTION_WRITE_APPROVED_LOG.into()],
                    error: Some("403 Forbidden".into()),
                    ..Default::default()
                }
            )]))
            .as_deref(),
            Some("Approved · write failed")
        );
        assert_eq!(
            notion_write_outcome(&notion_record(vec![(
                "n1",
                "output.notion_create_page",
                None,
                NodeTrace {
                    status: NodeStatus::Failed,
                    error: Some("Select a parent first".into()),
                    ..Default::default()
                }
            )])),
            None
        );
        assert_eq!(
            notion_write_outcome(&notion_record(vec![
                (
                    "n1",
                    "output.notion_create_page",
                    Some("Create summary"),
                    written_trace(),
                ),
                (
                    "n2",
                    "output.notion_update_page",
                    Some("Archive old"),
                    rejected_trace(vec![]),
                ),
            ]))
            .as_deref(),
            Some(
                "Create summary: Approved · Notion page created; Archive old: Rejected · nothing was written"
            )
        );
    }
}
