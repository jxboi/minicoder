//! `.minicoder` bundles and the templates gallery. The `_file` commands
//! show the system's save and open dialogs and read or write the file the
//! user picked; the rest match `flow-server`'s commands of the same names.

use std::path::PathBuf;

use flow_app::Db;
use flow_app::mail::Mail;
use flow_core::{BUNDLE_EXTENSION, Bundle, ImportReport, Template};
use serde_json::Value;
use tauri::{AppHandle, Runtime, State};
use tauri_plugin_dialog::DialogExt;

use crate::CmdResult;

#[tauri::command]
pub async fn bundle_export(
    db: State<'_, Db>,
    id: String,
    description: Option<String>,
    include_tests: Option<bool>,
) -> CmdResult<Bundle> {
    flow_app::bundle::export_with_tests(
        &db,
        &id,
        description.as_deref().unwrap_or_default(),
        include_tests.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn bundle_import(db: State<'_, Db>, bundle: Value) -> CmdResult<ImportReport> {
    flow_app::bundle::import(&db, flow_app::bundle::from_value(bundle)?).await
}

#[tauri::command]
pub fn template_list() -> Vec<Template> {
    flow_app::templates::list()
}

#[tauri::command]
pub async fn template_use(
    db: State<'_, Db>,
    mail: State<'_, Mail>,
    id: String,
) -> CmdResult<ImportReport> {
    flow_app::templates::use_template(&db, &mail, &id).await
}

/// Asks where to save the workflow's bundle, then saves it there. Resolves
/// with the path, or `null` if the user cancelled.
#[tauri::command]
pub async fn bundle_export_file<R: Runtime>(
    app: AppHandle<R>,
    db: State<'_, Db>,
    id: String,
    description: Option<String>,
) -> CmdResult<Option<String>> {
    let bundle =
        flow_app::bundle::export(&db, &id, description.as_deref().unwrap_or_default()).await?;
    save_bundle(app, bundle).await
}

#[tauri::command]
pub async fn bundle_save_reviewed<R: Runtime>(
    app: AppHandle<R>,
    bundle: Bundle,
) -> CmdResult<Option<String>> {
    save_bundle(app, bundle).await
}

async fn save_bundle<R: Runtime>(app: AppHandle<R>, bundle: Bundle) -> CmdResult<Option<String>> {
    let name = format!("{}.{BUNDLE_EXTENSION}", file_stem(&bundle.name));
    let Some(path) = pick(move || {
        app.dialog()
            .file()
            .set_title("Export workflow")
            .set_file_name(name)
            .add_filter("Minicoder bundle", &[BUNDLE_EXTENSION])
            .blocking_save_file()
    })
    .await?
    else {
        return Ok(None);
    };
    flow_app::bundle::write_file(&path, &bundle)?;
    Ok(Some(path.display().to_string()))
}

/// Asks for a bundle to open, then imports it. Resolves with the report,
/// or `null` if the user cancelled.
#[tauri::command]
pub async fn bundle_import_file<R: Runtime>(
    app: AppHandle<R>,
    db: State<'_, Db>,
) -> CmdResult<Option<ImportReport>> {
    let Some(path) = pick(move || {
        app.dialog()
            .file()
            .set_title("Import workflow")
            .add_filter("Minicoder bundle", &[BUNDLE_EXTENSION, "json"])
            .blocking_pick_file()
    })
    .await?
    else {
        return Ok(None);
    };
    let bundle = flow_app::bundle::read_file(&path)?;
    flow_app::bundle::import(&db, bundle).await.map(Some)
}

/// Runs a blocking dialog off the async workers.
pub(crate) async fn pick(
    dialog: impl FnOnce() -> Option<tauri_plugin_dialog::FilePath> + Send + 'static,
) -> CmdResult<Option<PathBuf>> {
    let picked = tauri::async_runtime::spawn_blocking(dialog)
        .await
        .map_err(|e| e.to_string())?;
    picked
        .map(|p| p.into_path().map_err(|e| e.to_string()))
        .transpose()
}

/// A workflow name as a file name: no path separators or reserved marks.
pub(crate) fn file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| if "/\\:*?\"<>|".contains(c) { '-' } else { c })
        .collect();
    match stem.trim() {
        "" => "workflow".into(),
        s => s.into(),
    }
}
