//! The workflow engine: validates a workflow, then runs it as a DAG on
//! tokio. Nodes start as soon as their inputs are ready, so independent
//! branches run concurrently. Each node gets a timeout and retries from its
//! [`RunPolicy`](flow_nodes::RunPolicy), a run can be cancelled at any
//! time, and progress streams out as [`RunEvent`]s.

mod events;
mod plan;
mod run;

use std::sync::Arc;
use std::time::Instant;

use flow_core::Workflow;
use flow_nodes::Registry;
use serde_json::{Map, Value};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use events::{NodeStatus, RunEvent, RunStatus};
pub use plan::Invalid;
pub use run::EventSink;

use crate::plan::Plan;
use crate::run::Run;

#[derive(Clone)]
pub struct Engine {
    registry: Arc<Registry>,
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
        Self { registry }
    }

    /// An engine with every built-in node type.
    pub fn builtin() -> Self {
        Self::new(Arc::new(Registry::builtin()))
    }

    /// Everything that would stop `workflow` from running.
    pub fn check(&self, workflow: &Workflow) -> Result<(), Invalid> {
        Plan::build(workflow, &self.registry).map(|_| ())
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
        let plan = Plan::build(workflow, &self.registry)?;
        let run_id = uuid::Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        let all: Vec<usize> = (0..plan.nodes.len()).collect();
        sink(RunEvent::RunStarted {
            run_id: run_id.clone(),
            workflow_id: workflow.id.clone(),
            nodes: plan.nodes.iter().map(|n| n.id.clone()).collect(),
        });
        let run = Arc::new(Run {
            id: run_id.clone(),
            plan,
            input,
            cancel: cancel.clone(),
            sink,
        });
        let task = tokio::spawn(async move {
            let started = Instant::now();
            let results = run
                .clone()
                .run_set(all, Arc::default(), None, Map::new())
                .await;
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
        Ok(RunHandle {
            run_id,
            cancel,
            task,
        })
    }
}

#[cfg(test)]
mod tests;
