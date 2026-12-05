//! Schedule, webhook and file triggers.

use std::path::PathBuf;

use flow_app::Db;
use flow_core::run::RunRecord;
use flow_trigger::{TriggerHost, TriggerHub, TriggerPreview, TriggerSettings, WorkflowTriggers};
use serde_json::Value;
use tauri::{Emitter, State};

use crate::CmdResult;

/// Schedule, webhook and file triggers for every enabled workflow. Its
/// settings (the webhook port) live in a JSON file next to the database.
pub struct Triggers {
    pub hub: TriggerHub,
    pub settings_path: Option<PathBuf>,
}

/// Tells the UI about the hub's runs and status changes (`trigger-run`,
/// `trigger-status`). The runtime has saved each run by then.
pub struct AppHost<R: tauri::Runtime> {
    pub app: tauri::AppHandle<R>,
}

impl<R: tauri::Runtime> TriggerHost for AppHost<R> {
    fn run_finished(&self, record: &RunRecord) {
        let _ = self.app.emit("trigger-run", record.summary());
    }

    fn status_changed(&self, status: &WorkflowTriggers) {
        let _ = self.app.emit("trigger-status", status);
    }
}

/// Turns a workflow's triggers on (saved, so they come back next launch).
/// Fails if it can't run or has no schedule, webhook or file trigger.
#[tauri::command]
pub async fn triggers_enable(
    db: State<'_, Db>,
    triggers: State<'_, Triggers>,
    workflow_id: String,
) -> CmdResult<WorkflowTriggers> {
    flow_app::triggers::enable(&db, &triggers.hub, &workflow_id).await
}

#[tauri::command]
pub async fn triggers_disable(
    db: State<'_, Db>,
    triggers: State<'_, Triggers>,
    workflow_id: String,
) -> CmdResult<WorkflowTriggers> {
    flow_app::triggers::disable(&db, &triggers.hub, &workflow_id).await
}

/// Every enabled workflow's triggers: next fire times, URLs, last fired.
#[tauri::command]
pub fn triggers_status(triggers: State<'_, Triggers>) -> Vec<WorkflowTriggers> {
    triggers.hub.statuses()
}

/// What a trigger node would do with this config (for the Inspector).
#[tauri::command]
pub async fn trigger_preview(
    triggers: State<'_, Triggers>,
    workflow_id: String,
    kind: String,
    config: Value,
) -> CmdResult<TriggerPreview> {
    Ok(triggers.hub.preview(&workflow_id, &kind, &config).await)
}

#[tauri::command]
pub fn trigger_settings(triggers: State<'_, Triggers>) -> TriggerSettings {
    triggers.hub.settings()
}

#[tauri::command]
pub async fn trigger_save_settings(
    triggers: State<'_, Triggers>,
    settings: TriggerSettings,
) -> CmdResult<()> {
    flow_app::save_trigger_settings(&triggers.hub, triggers.settings_path.as_deref(), settings)
        .await
}
