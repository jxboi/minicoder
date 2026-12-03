//! Published routines: publish, pause, resume, unpublish, rerun, and the
//! **Live** and **History** views (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 3).

use flow_app::routines::{
    QueueItem, RoutineRun, RoutineSettings, RoutineStatus, Routines, RunnerStatus,
};
use tauri::State;

use crate::CmdResult;

/// Publishes the workflow's saved draft as its active revision; the
/// background runner runs it from then on.
#[tauri::command]
pub async fn routine_publish(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.publish(&workflow_id).await
}

#[tauri::command]
pub async fn routine_pause(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.pause(&workflow_id).await
}

#[tauri::command]
pub async fn routine_resume(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.resume(&workflow_id).await
}

#[tauri::command]
pub async fn routine_unpublish(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.unpublish(&workflow_id).await
}

/// **Live** for one workflow (published or not).
#[tauri::command]
pub async fn routine_status(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.status(&workflow_id).await
}

/// **Live** for every published routine.
#[tauri::command]
pub async fn routine_list(routines: State<'_, Routines>) -> CmdResult<Vec<RoutineStatus>> {
    routines.statuses().await
}

#[tauri::command]
pub async fn routine_history(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<Vec<RoutineRun>> {
    routines.history(&workflow_id).await
}

/// Queues an interrupted run again.
#[tauri::command]
pub async fn routine_rerun(routines: State<'_, Routines>, run_id: String) -> CmdResult<QueueItem> {
    routines.rerun(&run_id).await
}

#[tauri::command]
pub async fn runner_status(routines: State<'_, Routines>) -> CmdResult<RunnerStatus> {
    Ok(routines.runner().await)
}

/// Installs, reloads or removes the runner's agent to match the routines.
#[tauri::command]
pub async fn runner_repair(routines: State<'_, Routines>) -> CmdResult<RunnerStatus> {
    Ok(routines.repair().await)
}

/// The development settings for published routines (published webhooks,
/// the runner's webhook port, the queue's capacity).
#[tauri::command]
pub fn routine_settings(routines: State<'_, Routines>) -> RoutineSettings {
    routines.settings()
}

/// Saves them; a running runner picks them up within 5 seconds.
#[tauri::command]
pub fn routine_save_settings(
    routines: State<'_, Routines>,
    settings: RoutineSettings,
) -> CmdResult<()> {
    routines.save_settings(settings)
}
