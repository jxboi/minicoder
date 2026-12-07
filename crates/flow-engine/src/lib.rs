//! The workflow engine: validates a workflow, then runs it as a DAG on
//! tokio. Nodes start as soon as their inputs are ready, so independent
//! branches run concurrently. Each node gets a timeout and retries from its
//! [`RunPolicy`](flow_nodes::RunPolicy), a run can be cancelled at any
//! time, and progress streams out as [`RunEvent`]s.

mod events;
mod plan;
mod run;
mod trace;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use flow_core::Workflow;
use flow_nodes::{Ports, Redactor, Registry};
use serde_json::{Map, Value};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use events::RunEvent;
pub use flow_core::run::{
    NodeStatus, NodeTrace, Origin, RunRecord, RunStatus, RunSummary, RunTrigger, TokenUsage,
};
pub use flow_nodes::{WaitChange, Waits};
pub use plan::Invalid;
pub use run::EventSink;
pub use trace::Recorder;

use crate::plan::Plan;
use crate::run::{NodeResult, Results, Run};

/// How to run: everything (the default), or a re-run from one node.
#[derive(Debug, Clone, Default, serde::Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunOptions {
    /// Run only this node and what's downstream of it. Everything else
    /// keeps its outputs from `reuse`; nodes missing there count as
    /// skipped.
    #[serde(default)]
    #[ts(optional)]
    pub from: Option<String>,
    /// Outputs by node id, from the run being repeated.
    #[serde(default)]
    pub reuse: HashMap<String, flow_nodes::Ports>,
    /// The trigger node that started this run (a schedule, webhook or file
    /// watcher). It emits the run's input; the workflow's other trigger
    /// nodes, and what only they feed, are skipped.
    #[serde(default)]
    #[ts(optional)]
    pub trigger: Option<String>,
    /// For a sub-workflow run: the run and node that called it. Set by the
    /// runtime, never by the UI.
    #[serde(skip)]
    #[ts(skip)]
    pub parent: Option<flow_core::RunParent>,
    /// Picks up a run that stopped part-way (the app quit while it waited):
    /// same id, and the nodes that had settled keep their results instead
    /// of running again. Set by the runtime, never by the UI.
    #[serde(skip)]
    #[ts(skip)]
    pub resume: Option<Resume>,
    /// The new run's id, chosen before it starts (a published routine's
    /// queued run keeps the id it was admitted with). A fresh one if
    /// unset. Set by the runtime, never by the UI.
    #[serde(skip)]
    #[ts(skip)]
    pub run_id: Option<String>,
    /// Nodes that don't run this time: each emits the outputs given here
    /// instead (a saved test replaying the reads it recorded, offline).
    /// Set by the app, never by the UI.
    #[serde(skip)]
    #[ts(skip)]
    pub recorded: HashMap<String, flow_nodes::Ports>,
}

/// A run to pick up where it stopped; see [`RunOptions::resume`].
#[derive(Debug, Clone, Default)]
pub struct Resume {
    pub run_id: String,
    /// Nodes that had settled, by id: their status and outputs.
    pub settled: HashMap<String, (NodeStatus, Ports)>,
}

/// Whether a node kind starts runs (and so takes no inputs).
pub fn is_trigger(kind: &str) -> bool {
    kind.starts_with("trigger.")
}

#[derive(Clone)]
pub struct Engine {
    /// Shared by every clone, so [`Engine::set_registry`] reaches them all.
    registry: Arc<std::sync::RwLock<Arc<Registry>>>,
    waits: flow_nodes::Waits,
}

/// A run in progress.
pub struct RunHandle {
    pub run_id: String,
    cancel: CancellationToken,
    task: JoinHandle<RunStatus>,
}

impl RunHandle {
    /// A token that cancels this run; cheap to clone and keep elsewhere.
    pub fn canceller(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Waits for the run to end. `RunFinished` has been emitted by then.
    pub async fn wait(self) -> RunStatus {
        self.task.await.unwrap_or(RunStatus::Failed)
    }
}

impl Engine {
    pub fn new(registry: Arc<Registry>) -> Self {
        Self {
            registry: Arc::new(std::sync::RwLock::new(registry)),
            waits: flow_nodes::Waits::new(),
        }
    }

    /// The node types runs use from now on (plugins installed or removed).
    /// Runs already going keep the executors they started with.
    pub fn set_registry(&self, registry: Arc<Registry>) {
        *self.registry.write().unwrap_or_else(|e| e.into_inner()) = registry;
    }

    /// The node types runs use now.
    pub fn registry(&self) -> Arc<Registry> {
        self.registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Where this engine's runs open their waits: answer them here.
    pub fn waits(&self) -> &flow_nodes::Waits {
        &self.waits
    }

    /// An engine with every built-in node type.
    pub fn builtin() -> Self {
        Self::new(Arc::new(Registry::builtin()))
    }

    /// Everything that would stop `workflow` from running.
    pub fn check(&self, workflow: &Workflow) -> Result<(), Invalid> {
        Plan::build(workflow, &self.registry()).map(|_| ())
    }

    /// Validates `workflow` and starts running it on the current tokio
    /// runtime. `input` is the run's payload (what a Manual trigger emits).
    /// Events go to `sink`, from `RunStarted` to `RunFinished`.
    pub fn start(
        &self,
        workflow: &Workflow,
        input: Value,
        sink: EventSink,
    ) -> Result<RunHandle, Invalid> {
        self.start_with(workflow, input, RunOptions::default(), sink)
    }

    /// [`Engine::start`] with options: a re-run from one node reuses the
    /// earlier outputs of everything it doesn't execute.
    pub fn start_with(
        &self,
        workflow: &Workflow,
        input: Value,
        options: RunOptions,
        sink: EventSink,
    ) -> Result<RunHandle, Invalid> {
        let plan = Plan::build(workflow, &self.registry())?;
        if let Some(id) = &options.trigger {
            match plan.index_of(id) {
                Some(i) if is_trigger(&plan.nodes[i].kind) => {}
                _ => return Err(Invalid(vec![format!("there's no trigger `{id}`")])),
            }
        }
        if let Some(resume) = &options.resume {
            return Ok(self.resume(plan, workflow, input, resume, options.parent.clone(), sink));
        }
        let set: Vec<usize> = match &options.from {
            None => (0..plan.nodes.len()).collect(),
            Some(id) => {
                let start = plan.index_of(id).ok_or_else(|| {
                    Invalid(vec![format!("there's no node `{id}` to re-run from")])
                })?;
                plan.rerun_set(start).map_err(|e| Invalid(vec![e]))?
            }
        };
        let run_id = options
            .run_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let cancel = CancellationToken::new();
        // Every event passes through here, so a secret an executor resolved
        // is masked before anyone (the UI, the recorder) sees it.
        let redactor = Redactor::default();
        let sink: EventSink = {
            let redactor = redactor.clone();
            Arc::new(move |mut event: RunEvent| {
                event.redact(&redactor);
                sink(event)
            })
        };
        sink(RunEvent::RunStarted {
            run_id: run_id.clone(),
            workflow_id: workflow.id.clone(),
            nodes: plan.nodes.iter().map(|n| n.id.clone()).collect(),
        });

        // A re-run: what it doesn't execute settles now, from the last run.
        let mut base = Results::new();
        if options.from.is_some() {
            let running: HashSet<usize> = set.iter().copied().collect();
            for (i, node) in plan.nodes.iter().enumerate() {
                if running.contains(&i) || plan.is_tool[i] {
                    continue;
                }
                let finished = |status, reason: Option<&str>, origin| RunEvent::NodeFinished {
                    node: node.id.clone(),
                    iteration: None,
                    status,
                    duration_ms: 0,
                    reason: reason.map(Into::into),
                    iterations: None,
                    origin,
                };
                match options.reuse.get(&node.id) {
                    Some(outputs) => {
                        sink(RunEvent::NodeOutput {
                            node: node.id.clone(),
                            iteration: None,
                            outputs: outputs.clone(),
                        });
                        sink(finished(NodeStatus::Done, None, Some(Origin::Reused)));
                        base.insert(i, NodeResult::reused(outputs.clone()));
                    }
                    None => {
                        sink(finished(
                            NodeStatus::Skipped,
                            Some("didn't run last time"),
                            None,
                        ));
                        base.insert(i, NodeResult::skipped());
                    }
                }
            }
        }

        // Started by a trigger: its output is the run's input (the event it
        // saw), and the workflow's other triggers don't fire.
        let mut set = set;
        if let Some(fired) = &options.trigger {
            set.retain(|&i| {
                let node = &plan.nodes[i];
                if !is_trigger(&node.kind) {
                    return true;
                }
                let finished = |status, reason: Option<&str>| RunEvent::NodeFinished {
                    node: node.id.clone(),
                    iteration: None,
                    status,
                    duration_ms: 0,
                    reason: reason.map(Into::into),
                    iterations: None,
                    origin: None,
                };
                if &node.id == fired {
                    let outputs = if node.trigger_ports.is_empty() {
                        let port = node.first_output.clone().unwrap_or_else(|| "out".into());
                        Ports::from_iter([(port, input.clone())])
                    } else {
                        node.trigger_ports
                            .iter()
                            .map(|p| (p.clone(), input.get(p).cloned().unwrap_or(Value::Null)))
                            .collect()
                    };
                    sink(RunEvent::NodeStarted {
                        node: node.id.clone(),
                        iteration: None,
                        inputs: Ports::new(),
                    });
                    sink(RunEvent::NodeOutput {
                        node: node.id.clone(),
                        iteration: None,
                        outputs: outputs.clone(),
                    });
                    sink(finished(NodeStatus::Done, None));
                    base.insert(i, NodeResult::reused(outputs));
                } else {
                    sink(finished(
                        NodeStatus::Skipped,
                        Some("another trigger started this run"),
                    ));
                    base.insert(i, NodeResult::skipped());
                }
                false
            });
        }

        // Recorded nodes settle now, with what they emitted when recorded.
        if !options.recorded.is_empty() {
            set.retain(|&i| {
                let node = &plan.nodes[i];
                let Some(outputs) = options.recorded.get(&node.id) else {
                    return true;
                };
                sink(RunEvent::NodeStarted {
                    node: node.id.clone(),
                    iteration: None,
                    inputs: Ports::new(),
                });
                sink(RunEvent::NodeOutput {
                    node: node.id.clone(),
                    iteration: None,
                    outputs: outputs.clone(),
                });
                sink(RunEvent::NodeFinished {
                    node: node.id.clone(),
                    iteration: None,
                    status: NodeStatus::Done,
                    duration_ms: 0,
                    reason: Some("replayed from a recording".into()),
                    iterations: None,
                    origin: Some(Origin::Reused),
                });
                base.insert(i, NodeResult::reused(outputs.clone()));
                false
            });
        }

        let run = Arc::new(Run {
            id: run_id.clone(),
            workflow_id: workflow.id.clone(),
            plan,
            input,
            parent: options.parent.clone(),
            cancel: cancel.clone(),
            sink,
            redactor,
            waits: self.waits.clone(),
        });
        Ok(Self::spawn(run, set, base))
    }

    /// Picks a stopped run up: what had settled keeps its results, and the
    /// rest runs. No events are sent for the settled nodes; the caller
    /// already has them.
    fn resume(
        &self,
        plan: Plan,
        workflow: &Workflow,
        input: Value,
        resume: &Resume,
        parent: Option<flow_core::RunParent>,
        sink: EventSink,
    ) -> RunHandle {
        let mut base = Results::new();
        let mut set = Vec::new();
        for (i, node) in plan.nodes.iter().enumerate() {
            match resume.settled.get(&node.id) {
                Some((status, outputs)) if !plan.is_tool[i] => {
                    base.insert(
                        i,
                        NodeResult {
                            status: *status,
                            ..NodeResult::reused(outputs.clone())
                        },
                    );
                }
                _ => set.push(i),
            }
        }
        let redactor = Redactor::default();
        let sink: EventSink = {
            let redactor = redactor.clone();
            Arc::new(move |mut event: RunEvent| {
                event.redact(&redactor);
                sink(event)
            })
        };
        sink(RunEvent::RunStarted {
            run_id: resume.run_id.clone(),
            workflow_id: workflow.id.clone(),
            nodes: plan.nodes.iter().map(|n| n.id.clone()).collect(),
        });
        let run = Arc::new(Run {
            id: resume.run_id.clone(),
            workflow_id: workflow.id.clone(),
            plan,
            input,
            parent,
            cancel: CancellationToken::new(),
            sink,
            redactor,
            waits: self.waits.clone(),
        });
        Self::spawn(run, set, base)
    }

    fn spawn(run: Arc<Run>, set: Vec<usize>, base: Results) -> RunHandle {
        let run_id = run.id.clone();
        let cancel = run.cancel.clone();
        let task = tokio::spawn(async move {
            let started = Instant::now();
            let results = run
                .clone()
                .run_set(set, Arc::new(base), None, Map::new())
                .await;
            run.waits.forget(&run.id);
            let failure = run
                .plan
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| {
                    let r = results.get(&i)?;
                    (r.status == NodeStatus::Failed).then(|| (run.plan.rank[i], n, r))
                })
                .min_by_key(|(rank, ..)| *rank)
                .map(|(_, n, r)| format!("{}: {}", n.name, r.error.as_deref().unwrap_or("failed")));
            let status = if run.cancel.is_cancelled() {
                RunStatus::Cancelled
            } else if failure.is_some() {
                RunStatus::Failed
            } else {
                RunStatus::Succeeded
            };
            (run.sink)(RunEvent::RunFinished {
                run_id: run.id.clone(),
                status,
                duration_ms: started.elapsed().as_millis() as u64,
                error: failure,
            });
            status
        });
        RunHandle {
            run_id,
            cancel,
            task,
        }
    }
}

#[cfg(test)]
mod tests;
