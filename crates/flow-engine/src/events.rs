use flow_nodes::Ports;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RunStatus {
    Succeeded,
    Failed,
    Cancelled,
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

/// What the engine reports while a workflow runs, in order. Inside a loop,
/// events for the loop's branch carry the item's `iteration`; when the loop
/// is done, each node in the branch gets one more `nodeOutput` and
/// `nodeFinished` without an iteration, holding the results of every item.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum RunEvent {
    RunStarted {
        run_id: String,
        workflow_id: String,
        /// Every node id in the workflow; they all start out queued.
        nodes: Vec<String>,
    },
    NodeStarted {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        inputs: Ports,
    },
    /// Streamed output (LLM tokens) before the node finishes.
    NodeToken {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        text: String,
    },
    NodeLog {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        line: String,
    },
    /// Tokens used by one model call (an agent makes several).
    NodeUsage {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        model: String,
        #[ts(type = "number")]
        input_tokens: u64,
        #[ts(type = "number")]
        output_tokens: u64,
    },
    /// Values by output port. Only ports that got a value appear (an If
    /// node fills one of its two).
    NodeOutput {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        outputs: Ports,
    },
    NodeError {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        message: String,
        attempt: u32,
        will_retry: bool,
    },
    NodeFinished {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        status: NodeStatus,
        #[ts(type = "number")]
        duration_ms: u64,
        /// Why a node was skipped.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reason: Option<String>,
        /// For nodes inside a loop: how many items they ran for.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iterations: Option<u32>,
        /// Set when the node didn't execute: its outputs were pinned, or
        /// reused from the previous run.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        origin: Option<Origin>,
    },
    RunFinished {
        run_id: String,
        status: RunStatus,
        #[ts(type = "number")]
        duration_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        error: Option<String>,
    },
}

impl RunEvent {
    /// The node this event is about, if any.
    pub fn node(&self) -> Option<&str> {
        match self {
            RunEvent::NodeStarted { node, .. }
            | RunEvent::NodeToken { node, .. }
            | RunEvent::NodeLog { node, .. }
            | RunEvent::NodeUsage { node, .. }
            | RunEvent::NodeOutput { node, .. }
            | RunEvent::NodeError { node, .. }
            | RunEvent::NodeFinished { node, .. } => Some(node),
            RunEvent::RunStarted { .. } | RunEvent::RunFinished { .. } => None,
        }
    }
}
