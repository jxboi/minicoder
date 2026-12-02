//! Schedule, webhook and file triggers.

use std::path::PathBuf;
use std::sync::Arc;

use flow_core::run::RunRecord;
use flow_runtime::Runtime;
use flow_trigger::{TriggerHost, TriggerHub, TriggerPreview, TriggerSettings, WorkflowTriggers};
use serde_json::Value;
use tauri::{Emitter, State};

use crate::CmdResult;
use crate::db::Db;

/// Schedule, webhook and file triggers for every enabled workflow. Its
/// settings (the webhook port) live in a JSON file next to the database.
pub struct Triggers {
    pub hub: TriggerHub,
    settings_path: Option<PathBuf>,
}

impl Triggers {
    pub fn new<R: tauri::Runtime>(
        app: tauri::AppHandle<R>,
        runtime: Runtime,
        dir: Option<PathBuf>,
    ) -> Self {
        let settings_path = dir.map(|d| d.join("trigger-settings.json"));
        let settings = settings_path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let host = Arc::new(AppHost { app });
        Self {
            hub: TriggerHub::new(runtime, host, settings),
            settings_path,
        }
    }
}

/// Tells the UI about the hub's runs and status changes (`trigger-run`,
/// `trigger-status`). The runtime has saved each run by then.
struct AppHost<R: tauri::Runtime> {
    app: tauri::AppHandle<R>,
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
    let id = workflow_id.clone();
    let (workflow, history) = db
        .call(move |s| Ok((s.load(&id)?, s.list_runs(&id)?)))
        .await?;
    let status = triggers
        .hub
        .enable(workflow, &history)
        .await
        .map_err(|e| e.to_string())?;
    db.call(move |s| s.set_triggers_enabled(&workflow_id, true))
        .await?;
    Ok(status)
}

#[tauri::command]
pub async fn triggers_disable(
    db: State<'_, Db>,
    triggers: State<'_, Triggers>,
    workflow_id: String,
) -> CmdResult<WorkflowTriggers> {
    let status = triggers.hub.disable(&workflow_id).await;
    db.call(move |s| s.set_triggers_enabled(&workflow_id, false))
        .await?;
    Ok(status)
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
    if let Some(path) = &triggers.settings_path {
        let json = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())?;
    }
    triggers.hub.set_settings(settings).await;
    Ok(())
}
