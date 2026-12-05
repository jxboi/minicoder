//! What a published routine's last successful run left for the next one:
//! a versioned value per routine and node (a digest's baseline, a mail
//! folder's sync state). A node reads it, compares, and proposes the next
//! one in its output as `checkpoint: { basedOn, baseline }`; the app saves
//! the proposal with the run, in one transaction, only for a routine run
//! that succeeded, and only if the stored version is still `basedOn`.
//!
//! A node whose result must not be produced twice (a mail sync that shows
//! each new message once) also [`hold`]s its checkpoint: a second run of
//! the same routine and node waits until the first is saved, so it starts
//! from what the first committed rather than from the same point.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::NodeContext;

/// Where checkpoints are read. Calls block; nodes make them off the async
/// workers with [`load`] and [`hold`].
pub trait Checkpoints: Send + Sync {
    /// The checkpoint for a workflow's node and its version, if there is one.
    fn load(&self, workflow_id: &str, node_id: &str) -> Result<Option<(i64, Value)>, String>;

    /// Claims the checkpoint of `workflow_id`'s `node_id` for `run_id`
    /// until that run is saved finished. False while another unfinished
    /// run holds it. Claiming again for the same run is true.
    fn hold(&self, _workflow_id: &str, _node_id: &str, _run_id: &str) -> bool {
        true
    }
}

/// No checkpoints: every run is a first run.
pub struct NoCheckpoints;

impl Checkpoints for NoCheckpoints {
    fn load(&self, _: &str, _: &str) -> Result<Option<(i64, Value)>, String> {
        Ok(None)
    }
}

/// [`Checkpoints::load`] for the running node, off the async workers.
pub async fn load(
    checkpoints: &Arc<dyn Checkpoints>,
    ctx: &NodeContext,
) -> Result<Option<(i64, Value)>, String> {
    let (c, wf, node) = (
        checkpoints.clone(),
        ctx.workflow_id.clone(),
        ctx.node_id.clone(),
    );
    tokio::task::spawn_blocking(move || c.load(&wf, &node))
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
}

/// How often a waiting run asks again.
const POLL: Duration = Duration::from_millis(200);

/// Holds the running node's checkpoint for its run, waiting up to `wait`
/// for another run of the routine to be saved. False if it's still held
/// then, or the run was cancelled: the caller goes on, and the versioned
/// save still keeps an older result from replacing a newer one.
pub async fn hold(checkpoints: &Arc<dyn Checkpoints>, ctx: &NodeContext, wait: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let (c, wf, node, run) = (
            checkpoints.clone(),
            ctx.workflow_id.clone(),
            ctx.node_id.clone(),
            ctx.run_id.clone(),
        );
        let held = tokio::task::spawn_blocking(move || c.hold(&wf, &node, &run))
            .await
            .unwrap_or(true);
        if held {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::select! {
            _ = ctx.cancel.cancelled() => return false,
            _ = tokio::time::sleep(POLL) => {}
        }
    }
}
