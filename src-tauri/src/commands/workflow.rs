//! The node catalog and workflow CRUD.

use flow_core::{NodeDescriptor, Workflow};
use flow_store::WorkflowSummary;
use tauri::State;

use crate::CmdResult;
use crate::commands::trigger::Triggers;
use flow_app::Db;

/// Node types the palette can offer: the built-ins and the plugins'.
#[tauri::command]
pub fn node_catalog(plugins: State<flow_app::Plugins>) -> Vec<NodeDescriptor> {
    plugins.catalog()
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
    flow_app::triggers::save_workflow(&db, &triggers.hub, workflow).await
}

#[tauri::command]
pub async fn workflow_rename(db: State<'_, Db>, id: String, name: String) -> CmdResult<()> {
    db.call(move |s| s.rename(&id, &name)).await
}

#[tauri::command]
pub async fn workflow_duplicate(
    db: State<'_, Db>,
    plugins: State<'_, flow_app::Plugins>,
    id: String,
) -> CmdResult<Workflow> {
    flow_app::bundle::duplicate(&db, id, plugins.catalog()).await
}

#[tauri::command]
pub async fn workflow_delete(
    db: State<'_, Db>,
    triggers: State<'_, Triggers>,
    id: String,
) -> CmdResult<()> {
    flow_app::triggers::delete_workflow(&db, &triggers.hub, &id).await
}
