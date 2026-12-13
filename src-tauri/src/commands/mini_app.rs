//! Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): the list, save, delete,
//! **Try it**, and the Records tab with its CSV; and the Events section
//! (Phase 1b).

use flow_app::events::{Event, EventDraft, Events};
use flow_app::mini_app_templates::{MiniAppTemplate, TemplateList};
use flow_app::mini_apps::MiniAppSettings;
use flow_app::mini_apps::{
    MiniApp, MiniAppDeleteResult, MiniAppDeleteState, MiniAppDraft, MiniAppSummary, MiniApps,
    RecordPage, RecordQuery, Submitted,
};
use flow_app::overview::{EventAppCount, ImportRow, MiniAppOverview, RecordImport, SummaryQuery};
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

/// The **Published** switch (Phase 5): the runner serves `/apps/<slug>`.
#[tauri::command]
pub async fn mini_app_publish(
    routines: State<'_, flow_app::routines::Routines>,
    id: String,
    published: bool,
) -> CmdResult<MiniApp> {
    routines.publish_app(&id, published).await
}

/// Where the page can be reached, for the **Share** panel.
#[tauri::command]
pub async fn mini_app_share(
    routines: State<'_, flow_app::routines::Routines>,
    id: String,
) -> CmdResult<flow_app::routines::AppShare> {
    routines.app_share(&id).await
}

/// **Test link**: fetches the page at the user's own public address.
#[tauri::command]
pub async fn mini_app_test_link(
    routines: State<'_, flow_app::routines::Routines>,
    id: String,
    event_id: Option<String>,
) -> CmdResult<flow_app::routines::LinkTest> {
    routines.test_app_link(&id, event_id).await
}

/// **Test link** for a published workflow's Form trigger: reads the page,
/// submits nothing (#259).
#[tauri::command]
pub async fn routine_test_form_link(
    routines: State<'_, flow_app::routines::Routines>,
    workflow_id: String,
    url: String,
) -> CmdResult<flow_app::routines::LinkTest> {
    routines.test_form_link(&workflow_id, &url).await
}

#[tauri::command]
pub async fn mini_app_delete_state(
    apps: State<'_, MiniApps>,
    id: String,
) -> CmdResult<MiniAppDeleteState> {
    apps.delete_state(&id).await
}

#[tauri::command]
pub async fn mini_app_delete(
    apps: State<'_, MiniApps>,
    id: String,
    confirmed: MiniAppDeleteState,
) -> CmdResult<MiniAppDeleteResult> {
    apps.delete(&id, confirmed).await
}

#[tauri::command]
pub async fn mini_app_submit(
    apps: State<'_, MiniApps>,
    id: String,
    values: Map<String, Value>,
) -> CmdResult<Submitted> {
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

#[tauri::command]
pub async fn event_list(events: State<'_, Events>) -> CmdResult<Vec<Event>> {
    events.list().await
}

#[tauri::command]
pub async fn event_get(events: State<'_, Events>, id: String) -> CmdResult<Event> {
    events.get(&id).await
}

/// Creates (no id) or saves an event, including closing it by hand.
#[tauri::command]
pub async fn event_save(events: State<'_, Events>, event: EventDraft) -> CmdResult<Event> {
    events.save(event).await
}

#[tauri::command]
pub async fn event_set_closed(
    events: State<'_, Events>,
    id: String,
    closed: bool,
) -> CmdResult<Event> {
    events.set_closed(&id, closed).await
}

#[tauri::command]
pub async fn event_delete(events: State<'_, Events>, id: String) -> CmdResult<()> {
    events.delete(&id).await
}

/// An event's waitlist, in order (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4).
#[tauri::command]
pub async fn event_waitlist(
    events: State<'_, Events>,
    id: String,
) -> CmdResult<Vec<flow_app::lists::Member>> {
    events.waitlist(&id).await
}

/// **Promote** by hand.
#[tauri::command]
pub async fn event_promote(
    events: State<'_, Events>,
    id: String,
    person_id: String,
) -> CmdResult<Event> {
    events.promote(&id, &person_id).await
}

/// **Overview** (Phase 1c): totals, the chart, counts per answer and seats.
#[tauri::command]
pub async fn mini_app_summary(
    apps: State<'_, MiniApps>,
    id: String,
    query: Option<SummaryQuery>,
) -> CmdResult<MiniAppOverview> {
    apps.summary(&id, query.unwrap_or_default()).await
}

/// Adds records that arrived earlier, with source `import`.
#[tauri::command]
pub async fn mini_app_import(
    apps: State<'_, MiniApps>,
    id: String,
    records: Vec<ImportRow>,
) -> CmdResult<RecordImport> {
    apps.import(&id, records).await
}

/// An event's records per mini app, for its page in **Events**.
#[tauri::command]
pub async fn event_apps(apps: State<'_, MiniApps>, id: String) -> CmdResult<Vec<EventAppCount>> {
    apps.event_apps(&id).await
}

/// Overview's **Export CSV**: the breakdown table, made by the page, saved
/// where the user picks. Resolves with the path, or `null` if cancelled.
#[tauri::command]
pub async fn mini_app_overview_csv_file<R: Runtime>(
    app: AppHandle<R>,
    name: String,
    csv: String,
) -> CmdResult<Option<String>> {
    let file = format!("{} overview.csv", file_stem(&name));
    let Some(path) = pick(move || {
        app.dialog()
            .file()
            .set_title("Export overview")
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

/// **Download PNG** (Phase 5): saves a mini app's QR code, made in the UI.
#[tauri::command]
pub async fn mini_app_qr_png_file<R: Runtime>(
    app: AppHandle<R>,
    name: String,
    png: Vec<u8>,
) -> CmdResult<Option<String>> {
    if !png.starts_with(b"\x89PNG") {
        return Err("That isn't a PNG".into());
    }
    let file = format!("{} QR code.png", file_stem(&name));
    let Some(path) = pick(move || {
        app.dialog()
            .file()
            .set_title("Save QR code")
            .set_file_name(file)
            .add_filter("PNG image", &["png"])
            .blocking_save_file()
    })
    .await?
    else {
        return Ok(None);
    };
    std::fs::write(&path, png).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

/// **New mini app**'s gallery: the built-in templates and the user's own.
#[tauri::command]
pub async fn mini_app_template_list(apps: State<'_, MiniApps>) -> CmdResult<TemplateList> {
    apps.templates().await
}

/// **Save as template**.
#[tauri::command]
pub async fn mini_app_template_save(
    apps: State<'_, MiniApps>,
    name: String,
    fields: Value,
    settings: MiniAppSettings,
) -> CmdResult<MiniAppTemplate> {
    apps.save_template(name, fields, settings).await
}

#[tauri::command]
pub async fn mini_app_template_rename(
    apps: State<'_, MiniApps>,
    id: String,
    name: String,
) -> CmdResult<MiniAppTemplate> {
    apps.rename_template(id, name).await
}

#[tauri::command]
pub async fn mini_app_template_delete(apps: State<'_, MiniApps>, id: String) -> CmdResult<()> {
    apps.delete_template(id).await
}
