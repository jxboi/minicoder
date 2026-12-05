//! Running other workflows from a node. `flow-nodes` can't start runs
//! itself (runs belong to `flow-runtime`, saved workflows to the store), so
//! the Call workflow node goes through [`WorkflowCaller`], which the app
//! implements on top of its runtime and store.

use async_trait::async_trait;
use flow_core::{RunParent, RunRecord, Workflow};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// A sub-workflow run to start.
pub struct ChildRun {
    pub workflow: Workflow,
    /// The child's run input (what its Manual trigger merges into its form).
    pub input: Value,
    pub parent: RunParent,
    /// Cancelled when the calling node is: the child run should stop too.
    pub cancel: CancellationToken,
}

/// Loads saved workflows and runs them as children of the current run.
#[async_trait]
pub trait WorkflowCaller: Send + Sync {
    /// The saved workflow with this id (or, failing that, this exact name).
    async fn load(&self, workflow: &str) -> Result<Workflow, String>;

    /// Runs `call` to the end and returns its record, already saved to the
    /// history with its parent link.
    async fn run(&self, call: ChildRun) -> Result<RunRecord, String>;
}

/// No saved workflows: tests and runs outside the app.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoWorkflows;

const UNAVAILABLE: &str = "calling other workflows isn't available here";

#[async_trait]
impl WorkflowCaller for NoWorkflows {
    async fn load(&self, _workflow: &str) -> Result<Workflow, String> {
        Err(UNAVAILABLE.into())
    }

    async fn run(&self, _call: ChildRun) -> Result<RunRecord, String> {
        Err(UNAVAILABLE.into())
    }
}
