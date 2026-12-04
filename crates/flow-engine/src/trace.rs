//! Run history: a [`Recorder`] folds a run's events into a [`RunRecord`],
//! the per-node trace that the Preview page shows and the store keeps.

use std::collections::BTreeMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use flow_core::Workflow;
use flow_core::run::{NodeTrace, RunRecord, RunStatus, RunTrigger, TokenUsage};
use serde_json::Value;

use crate::events::RunEvent;
use flow_core::run::NodeStatus;

/// Builds a [`RunRecord`] from a run's events, in order. Events inside a
/// loop's branch (with an `iteration`) only add logs, tokens and usage;
/// the branch node's final, combined events set its outputs and status.
pub struct Recorder {
    record: RunRecord,
    clock: Instant,
    /// For a resumed run: how long it had run before.
    before_ms: u64,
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
                waits: Vec::new(),
            },
            clock: Instant::now(),
            before_ms: 0,
        }
    }

    /// Carries on recording a run picked up from its last checkpoint.
    pub fn resume(record: RunRecord) -> Self {
        Self {
            before_ms: record.duration_ms,
            record,
            clock: Instant::now(),
        }
    }

    /// The run so far, saved as `waiting` while a wait is open, else
    /// `running`; resuming starts from it.
    pub fn checkpoint(&self) -> RunRecord {
        let mut record = self.record.clone();
        record.status = if record.waits.is_empty() {
            RunStatus::Running
        } else {
            RunStatus::Waiting
        };
        record.duration_ms = self.now();
        record
    }

    fn now(&self) -> u64 {
        self.before_ms + self.clock.elapsed().as_millis() as u64
    }

    /// Marks the run as started by a trigger rather than by hand.
    pub fn triggered_by(mut self, trigger: RunTrigger) -> Self {
        self.record.trigger = Some(trigger);
        self
    }

    fn node(&mut self, id: &str) -> &mut NodeTrace {
        self.record.nodes.entry(id.to_string()).or_default()
    }

    pub fn apply(&mut self, event: &RunEvent) {
        let now = self.now();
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
                // A later attempt that succeeded: whatever failed is fixed.
                if *status != NodeStatus::Failed {
                    n.fault = None;
                }
                n.reason = reason.clone();
                n.iterations = *iterations;
                n.origin = *origin;
            }
            // Per item of a loop it would describe one item: kept for the node.
            RunEvent::NodeFault { node, fault, .. } => self.node(node).fault = Some(fault.clone()),
            RunEvent::NodeWaiting { node, wait, .. } => {
                self.node(node).status = NodeStatus::Waiting;
                self.record.waits.retain(|w| w.key != wait.key);
                self.record.waits.push(wait.clone());
            }
            RunEvent::NodeResumed { key, .. } => self.record.waits.retain(|w| &w.key != key),
            RunEvent::RunFinished {
                run_id,
                status,
                duration_ms,
                error,
            } => {
                self.record.id = run_id.clone();
                self.record.status = *status;
                self.record.duration_ms = self.before_ms + *duration_ms;
                self.record.error = error.clone();
                self.record.waits.clear();
                for n in self.record.nodes.values_mut() {
                    let cut_off = *status == RunStatus::Cancelled
                        && n.started_ms.is_some()
                        && n.duration_ms.is_none();
                    if n.status == NodeStatus::Waiting || cut_off {
                        n.status = NodeStatus::Cancelled;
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
