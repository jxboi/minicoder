//! The node catalog and workflow CRUD.

use flow_core::{NodeDescriptor, Workflow};
use flow_store::WorkflowSummary;
use tauri::State;

use crate::CmdResult;
use crate::commands::trigger::Triggers;
use crate::db::Db;

/// Node types the palette can offer.
#[tauri::command]
pub fn node_catalog() -> Vec<NodeDescriptor> {
    flow_nodes::catalog()
}

#[tauri::command]
pub async fn workflow_list(db: State<'_, Db>) -> CmdResult<Vec<WorkflowSummary>> {
    db.call(|s| s.list()).await
}

#[tauri::command]
pub async fn workflow_create(db: State<'_, Db>, name: String) -> CmdResult<Workflow> {
    db.call(move |s| s.create(&name)).await
}

#[tauri::command]
pub async fn workflow_load(db: State<'_, Db>, id: String) -> CmdResult<Workflow> {
    db.call(move |s| s.load(&id)).await
}

/// Saves the graph. If the workflow's triggers are on, they pick up the
/// edit (and turn off if its last trigger node is gone).
#[tauri::command]
pub async fn workflow_save(
    db: State<'_, Db>,
    triggers: State<'_, Triggers>,
    workflow: Workflow,
) -> CmdResult<()> {
    let saved = workflow.clone();
    db.call(move |s| s.save(&saved)).await?;
    let hub = &triggers.hub;
    if hub.status(&workflow.id).enabled {
        hub.update(&workflow).await;
        if !hub.status(&workflow.id).enabled {
            let id = workflow.id.clone();
            db.call(move |s| s.set_triggers_enabled(&id, false)).await?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn workflow_rename(db: State<'_, Db>, id: String, name: String) -> CmdResult<()> {
    db.call(move |s| s.rename(&id, &name)).await
}

#[tauri::command]
pub async fn workflow_delete(
    db: State<'_, Db>,
    triggers: State<'_, Triggers>,
    id: String,
) -> CmdResult<()> {
    triggers.hub.disable(&id).await;
    db.call(move |s| s.delete(&id)).await
}
