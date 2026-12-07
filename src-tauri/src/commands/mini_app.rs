//! Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): the list, save, delete,
//! **Try it**, and the Records tab with its CSV.

use flow_app::mini_apps::{
    MiniApp, MiniAppDeleted, MiniAppDraft, MiniAppRecord, MiniAppSummary, MiniApps, RecordPage,
    RecordQuery,
};
use serde_json::{Map, Value};
use tauri::{AppHandle, Runtime, State};
use tauri_plugin_dialog::DialogExt;

use crate::commands::bundle::{file_stem, pick};

use crate::CmdResult;

#[tauri::command]
pub async fn mini_app_list(apps: State<'_, MiniApps>) -> CmdResult<Vec<MiniAppSummary>> {
    apps.list().await
}

#[tauri::command]
pub async fn mini_app_get(apps: State<'_, MiniApps>, id: String) -> CmdResult<MiniApp> {
    apps.get(&id).await
}

/// Creates (no id) or saves a mini app.
#[tauri::command]
pub async fn mini_app_save(apps: State<'_, MiniApps>, app: MiniAppDraft) -> CmdResult<MiniApp> {
    apps.save(app).await
}

#[tauri::command]
pub async fn mini_app_delete(apps: State<'_, MiniApps>, id: String) -> CmdResult<MiniAppDeleted> {
    apps.delete(&id).await
}

/// **Try it**: adds a record with source `page`.
#[tauri::command]
pub async fn mini_app_submit(
    apps: State<'_, MiniApps>,
    id: String,
    values: Map<String, Value>,
) -> CmdResult<MiniAppRecord> {
    apps.submit(&id, values).await
}

#[tauri::command]
pub async fn mini_app_records(
    apps: State<'_, MiniApps>,
    id: String,
    query: Option<RecordQuery>,
) -> CmdResult<RecordPage> {
    apps.records(&id, query.unwrap_or_default()).await
}

#[tauri::command]
pub async fn mini_app_records_csv(
    apps: State<'_, MiniApps>,
    id: String,
    query: Option<RecordQuery>,
) -> CmdResult<String> {
    apps.records_csv(&id, query.unwrap_or_default()).await
}

#[tauri::command]
pub async fn mini_app_record_delete(apps: State<'_, MiniApps>, id: String) -> CmdResult<()> {
    apps.delete_record(&id).await
}

/// **Export CSV**: asks where to save the records, then saves them there.
/// Resolves with the path, or `null` if the user cancelled.
#[tauri::command]
pub async fn mini_app_records_csv_file<R: Runtime>(
    app: AppHandle<R>,
    apps: State<'_, MiniApps>,
    id: String,
    query: Option<RecordQuery>,
) -> CmdResult<Option<String>> {
    let name = apps.get(&id).await?.name;
    let csv = apps.records_csv(&id, query.unwrap_or_default()).await?;
    let file = format!("{}.csv", file_stem(&name));
    let Some(path) = pick(move || {
        app.dialog()
            .file()
            .set_title("Export records")
            .set_file_name(file)
            .add_filter("CSV", &["csv"])
            .blocking_save_file()
    })
    .await?
    else {
        return Ok(None);
    };
    std::fs::write(&path, csv).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}
