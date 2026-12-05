use flow_core::run::{Answer, NodeStatus, Origin, Ports, RunStatus, Wait};
use serde::Serialize;
use ts_rs::TS;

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
    /// Why the node is failing, when a person can fix it (sent before its
    /// `nodeError`).
    NodeFault {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        fault: flow_core::Fault,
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
    /// The node paused until `wait` is answered; the run goes on elsewhere.
    NodeWaiting {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        wait: Wait,
    },
    /// A wait ended: answered, or with no answer when it timed out.
    NodeResumed {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        iteration: Option<u32>,
        key: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        answer: Option<Answer>,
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
    /// Masks every secret `redactor` knows in the event's values and text.
    pub fn redact(&mut self, redactor: &flow_nodes::Redactor) {
        if redactor.is_empty() {
            return;
        }
        match self {
            RunEvent::NodeStarted { inputs: ports, .. }
            | RunEvent::NodeOutput { outputs: ports, .. } => redactor.mask_map(ports),
            RunEvent::NodeToken { text, .. } => redactor.mask_string(text),
            RunEvent::NodeLog { line, .. } => redactor.mask_string(line),
            RunEvent::NodeError { message, .. } => redactor.mask_string(message),
            RunEvent::NodeFinished { reason, .. } => {
                if let Some(reason) = reason {
                    redactor.mask_string(reason)
                }
            }
            RunEvent::RunFinished { error, .. } => {
                if let Some(error) = error {
                    redactor.mask_string(error)
                }
            }
            RunEvent::NodeWaiting { wait, .. } => redactor.mask_string(&mut wait.message),
            RunEvent::NodeResumed { answer, .. } => {
                if let Some(answer) = answer {
                    if let Some(comment) = &mut answer.comment {
                        redactor.mask_string(comment);
                    }
                    redactor.mask_value(&mut answer.data);
                }
            }
            // A reason word and a connection id: nothing secret.
            RunEvent::RunStarted { .. }
            | RunEvent::NodeUsage { .. }
            | RunEvent::NodeFault { .. } => {}
        }
    }

    /// The node this event is about, if any.
    pub fn node(&self) -> Option<&str> {
        match self {
            RunEvent::NodeStarted { node, .. }
            | RunEvent::NodeToken { node, .. }
            | RunEvent::NodeLog { node, .. }
            | RunEvent::NodeUsage { node, .. }
            | RunEvent::NodeOutput { node, .. }
            | RunEvent::NodeError { node, .. }
            | RunEvent::NodeFault { node, .. }
            | RunEvent::NodeFinished { node, .. }
            | RunEvent::NodeWaiting { node, .. }
            | RunEvent::NodeResumed { node, .. } => Some(node),
            RunEvent::RunStarted { .. } | RunEvent::RunFinished { .. } => None,
        }
    }
}
