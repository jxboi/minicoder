//! Run history: a [`Recorder`] folds a run's events into a [`RunRecord`],
//! the per-node trace that the Preview page shows and the store keeps.

use std::collections::BTreeMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use flow_core::Workflow;
use flow_nodes::Ports;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::events::{NodeStatus, Origin, RunEvent, RunStatus};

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
}

impl NodeTrace {
    fn new() -> Self {
        Self {
            // Until it finishes; a run that ends first leaves it skipped.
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

/// Builds a [`RunRecord`] from a run's events, in order. Events inside a
/// loop's branch (with an `iteration`) only add logs, tokens and usage;
/// the branch node's final, combined events set its outputs and status.
pub struct Recorder {
    record: RunRecord,
    clock: Instant,
}

const MAX_LOG_LINES: usize = 500;

impl Recorder {
    pub fn new(workflow: Workflow, input: Value, from_node: Option<String>) -> Self {
        let started_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or_default();
        Self {
            record: RunRecord {
                id: String::new(),
                workflow_id: workflow.id.clone(),
                started_at,
                duration_ms: 0,
                status: RunStatus::Cancelled,
                error: None,
                input,
                from_node,
                trigger: None,
                workflow,
                nodes: BTreeMap::new(),
            },
            clock: Instant::now(),
        }
    }

    /// Marks the run as started by a trigger rather than by hand.
    pub fn triggered_by(mut self, trigger: RunTrigger) -> Self {
        self.record.trigger = Some(trigger);
        self
    }

    fn node(&mut self, id: &str) -> &mut NodeTrace {
        self.record
            .nodes
            .entry(id.to_string())
            .or_insert_with(NodeTrace::new)
    }

    pub fn apply(&mut self, event: &RunEvent) {
        let now = self.clock.elapsed().as_millis() as u64;
        match event {
            RunEvent::RunStarted { run_id, nodes, .. } => {
                self.record.id = run_id.clone();
                for id in nodes {
                    self.node(id);
                }
            }
            RunEvent::NodeStarted {
                node,
                iteration,
                inputs,
            } => {
                let n = self.node(node);
                if n.started_ms.is_none() {
                    n.started_ms = Some(now);
                }
                if iteration.is_none() || n.inputs.is_none() {
                    n.inputs = Some(inputs.clone());
                }
            }
            RunEvent::NodeToken { node, text, .. } => self.node(node).tokens.push_str(text),
            RunEvent::NodeLog { node, line, .. } => {
                let logs = &mut self.node(node).logs;
                if logs.len() < MAX_LOG_LINES {
                    logs.push(line.clone());
                }
            }
            RunEvent::NodeUsage {
                node,
                model,
                input_tokens,
                output_tokens,
                ..
            } => {
                let usage = self
                    .node(node)
                    .usage
                    .get_or_insert_with(TokenUsage::default);
                usage.model = model.clone();
                usage.input_tokens += input_tokens;
                usage.output_tokens += output_tokens;
                usage.calls += 1;
            }
            RunEvent::NodeOutput {
                node,
                iteration: None,
                outputs,
            } => self.node(node).outputs = Some(outputs.clone()),
            RunEvent::NodeOutput { .. } => {}
            RunEvent::NodeError {
                node,
                message,
                will_retry,
                ..
            } => {
                let n = self.node(node);
                if *will_retry {
                    n.retries += 1;
                } else {
                    n.error = Some(message.clone());
                }
            }
            RunEvent::NodeFinished {
                node,
                iteration,
                status,
                duration_ms,
                reason,
                iterations,
                origin,
            } => {
                // One item of a loop: the combined event comes later.
                if iteration.is_some() && iterations.is_none() {
                    return;
                }
                let n = self.node(node);
                n.status = *status;
                n.duration_ms = Some(*duration_ms);
                n.reason = reason.clone();
                n.iterations = *iterations;
                n.origin = *origin;
            }
            RunEvent::RunFinished {
                run_id,
                status,
                duration_ms,
                error,
            } => {
                self.record.id = run_id.clone();
                self.record.status = *status;
                self.record.duration_ms = *duration_ms;
                self.record.error = error.clone();
                if *status == RunStatus::Cancelled {
                    for n in self.record.nodes.values_mut() {
                        if n.started_ms.is_some() && n.duration_ms.is_none() {
                            n.status = NodeStatus::Cancelled;
                        }
                    }
                }
            }
        }
    }

    pub fn record(&self) -> &RunRecord {
        &self.record
    }

    pub fn finish(self) -> RunRecord {
        self.record
    }
}
