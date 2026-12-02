//! Starting and cancelling runs, and the run history.

use std::sync::Arc;

use flow_core::Workflow;
use flow_core::run::{RunRecord, RunSummary};
use flow_engine::{RunEvent, RunOptions};
use flow_runtime::{RunRequest, Runtime};
use serde_json::Value;
use tauri::State;
use tauri::ipc::Channel;

use crate::CmdResult;
use crate::db::Db;

/// Validates and starts a run (or, with `options.from`, a re-run from one
/// node); returns its id. Events stream over `on_event` until
/// `runFinished`, by which time the run is in the history. Validation
/// problems come back as the error, one per line.
#[tauri::command]
pub async fn run_workflow(
    runtime: State<'_, Runtime>,
    workflow: Workflow,
    input: Option<Value>,
    options: Option<RunOptions>,
    on_event: Channel<RunEvent>,
) -> CmdResult<String> {
    let request = RunRequest::new(workflow, input.unwrap_or(Value::Null))
        .with_options(options.unwrap_or_default());
    // The window may be gone; the run carries on regardless.
    let sink = Arc::new(move |event: RunEvent| {
        let _ = on_event.send(event);
    });
    let started = runtime.start(request, sink).map_err(|e| e.0.join("\n"))?;
    Ok(started.run_id)
}

/// Cancels a run, whoever started it. Returns false if it already ended.
#[tauri::command]
pub fn cancel_run(runtime: State<'_, Runtime>, run_id: String) -> bool {
    runtime.cancel(&run_id)
}

/// A workflow's past runs, newest first.
#[tauri::command]
pub async fn run_list(db: State<'_, Db>, workflow_id: String) -> CmdResult<Vec<RunSummary>> {
    db.call(move |s| s.list_runs(&workflow_id)).await
}

/// One past run with its per-node traces.
#[tauri::command]
pub async fn run_load(db: State<'_, Db>, id: String) -> CmdResult<RunRecord> {
    db.call(move |s| s.load_run(&id)).await
}

#[tauri::command]
pub async fn run_delete(db: State<'_, Db>, id: String) -> CmdResult<()> {
    db.call(move |s| s.delete_run(&id)).await
}
