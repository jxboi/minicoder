//! The desktop app: builds the services with [`flow_app::AppServices`],
//! hands them to Tauri's state, and registers the IPC commands in
//! [`commands`]. No business logic lives here.

mod commands;
mod notify;

use std::path::PathBuf;
use std::sync::Arc;

use flow_app::{AiState, AppConfig, AppServices, Db, Vault};
use flow_mcp::McpHub;
use flow_store::Store;
use tauri::Manager;

use crate::commands::copilot::CopilotState;
use crate::commands::trigger::{AppHost, Triggers};
use crate::commands::{
    ai, bundle, connection, copilot, mail, mcp, mini_app, notion, people, plugin, routine, run,
    trigger, waits, workflow,
};

/// Errors cross IPC as plain messages; the UI shows them in a toast.
type CmdResult<T> = Result<T, String>;

/// Builds every service and puts it in Tauri's state. `dir` holds the
/// settings files; tests pass none, and then file nodes have no folders
/// and notifications are dropped. `vault` holds connection values.
/// Returns what startup needs next.
fn manage_services<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    store: Store,
    ai: AiState,
    vault: Vault,
    dir: Option<PathBuf>,
) -> (Db, Triggers) {
    let home = dir.as_ref().and_then(|_| app.path().home_dir().ok());
    let notifier = dir
        .as_ref()
        .map(|_| Arc::new(notify::DesktopNotifier(app.clone())) as Arc<dyn flow_nodes::Notifier>);
    // The UI hears `run-saved` after each save (a checkpoint or the end), so
    // history shows paused runs as they pause.
    let saved = {
        let app = app.clone();
        Arc::new(move |record: &flow_core::run::RunRecord| {
            let _ = tauri::Emitter::emit(&app, "run-saved", record.summary());
        })
    };
    let services = AppServices::build(AppConfig {
        github_api: flow_nodes::nodes::github::api_from_env(),
        microsoft: flow_nodes::oauth::Microsoft::from_env(),
        google: flow_nodes::oauth::Google::from_env(),
        notion_api: flow_nodes::nodes::notion::api_from_env(),
        store,
        ai,
        vault,
        data_dir: dir.clone(),
        home,
        notifier: notifier.clone(),
        host: Arc::new(AppHost { app: app.clone() }),
        on_run_saved: Some(saved),
        plugins_dir: dir.as_deref().map(flow_app::plugins::default_dir),
        // Tests have no data folder, and must never touch LaunchAgents.
        supervisor: match dir {
            Some(_) => flow_app::supervisor::Supervisor::desktop(),
            None => flow_app::supervisor::Supervisor::off("no data folder"),
        },
    });
    let AppServices {
        db,
        ai,
        vault,
        mcp,
        runtime,
        copilot,
        triggers,
        plugins,
        routines,
        mail,
        notion,
        mini_apps,
        events,
        people,
        lists,
        trigger_settings_path,
    } = services;
    waits::watch(app, &runtime, notifier);
    flow_app::sign_approval_links(&triggers, &vault);
    app.manage(db.clone());
    app.manage(runtime);
    app.manage(CopilotState(copilot));
    app.manage(ai);
    app.manage(vault);
    app.manage(mcp);
    app.manage(plugins);
    app.manage(routines);
    app.manage(mail);
    app.manage(notion);
    app.manage(mini_apps);
    app.manage(events);
    app.manage(people);
    app.manage(lists);
    (
        db,
        Triggers {
            hub: triggers,
            settings_path: trigger_settings_path,
        },
    )
}

/// Registers the IPC commands.
fn with_commands<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        workflow::node_catalog,
        workflow::workflow_list,
        workflow::workflow_create,
        workflow::workflow_duplicate,
        workflow::workflow_load,
        workflow::workflow_save,
        workflow::workflow_rename,
        workflow::workflow_delete,
        bundle::bundle_export,
        bundle::bundle_import,
        bundle::bundle_export_file,
        bundle::bundle_save_reviewed,
        bundle::bundle_import_file,
        bundle::template_list,
        bundle::template_use,
        run::run_workflow,
        run::cancel_run,
        run::run_list,
        run::run_load,
        run::run_delete,
        waits::waits_list,
        waits::run_answer,
        ai::ai_settings,
        ai::ai_save_settings,
        ai::ai_providers,
        ai::ai_set_key,
        ai::ai_clear_key,
        connection::connection_list,
        mail::outlook_setup,
        mail::outlook_connect,
        mail::outlook_connect_wait,
        mail::outlook_connect_cancel,
        mail::outlook_folders,
        mail::gmail_setup,
        mail::gmail_connect,
        mail::gmail_labels,
        notion::notion_connect,
        notion::notion_data_sources,
        notion::notion_properties,
        notion::notion_resolve_write_target,
        mini_app::mini_app_list,
        mini_app::mini_app_get,
        mini_app::mini_app_save,
        mini_app::mini_app_delete_state,
        mini_app::mini_app_delete,
        mini_app::mini_app_submit,
        mini_app::mini_app_records,
        mini_app::mini_app_records_csv,
        mini_app::mini_app_records_csv_file,
        mini_app::mini_app_record_delete,
        mini_app::mini_app_publish,
        mini_app::mini_app_share,
        mini_app::mini_app_test_link,
        mini_app::routine_test_form_link,
        mini_app::mini_app_qr_png_file,
        mini_app::event_list,
        mini_app::event_get,
        mini_app::event_save,
        mini_app::event_set_closed,
        mini_app::event_delete,
        mini_app::event_waitlist,
        mini_app::event_promote,
        mini_app::mini_app_summary,
        mini_app::mini_app_import,
        mini_app::mini_app_overview_csv_file,
        mini_app::event_apps,
        mini_app::mini_app_template_list,
        mini_app::mini_app_template_save,
        mini_app::mini_app_template_rename,
        mini_app::mini_app_template_delete,
        people::people_list,
        people::person_get,
        people::person_forget_preview,
        people::person_forget,
        people::customer_id_format,
        people::customer_id_format_save,
        people::lists_list,
        people::list_get,
        people::list_save,
        people::list_delete,
        people::list_rule_save,
        people::list_members,
        people::list_add,
        people::list_remove,
        people::list_move,
        people::list_history,
        connection::connection_create,
        connection::connection_update,
        connection::connection_delete,
        mcp::mcp_list,
        mcp::mcp_save,
        mcp::mcp_delete,
        mcp::mcp_tools,
        plugin::plugin_list,
        plugin::plugin_install,
        plugin::plugin_remove,
        copilot::chat,
        copilot::copilot_validate,
        copilot::copilot_describe,
        copilot::copilot_edit,
        copilot::copilot_fix,
        copilot::copilot_cancel,
        copilot::copilot_suggest,
        copilot::copilot_explain,
        copilot::copilot_test_inputs,
        trigger::triggers_enable,
        trigger::triggers_disable,
        trigger::triggers_status,
        trigger::trigger_preview,
        trigger::trigger_settings,
        trigger::trigger_save_settings,
        routine::routine_publish,
        routine::routine_pause,
        routine::routine_resume,
        routine::routine_unpublish,
        routine::routine_status,
        routine::routine_list,
        routine::routine_history,
        routine::label_proposals,
        routine::label_decide,
        routine::reply_review,
        routine::page_review,
        routine::reply_draft,
        routine::reply_draft_save,
        routine::reply_draft_discard,
        routine::reply_propose,
        routine::email_approve,
        routine::email_reject,
        routine::email_send_again,
        routine::email_check_sent,
        routine::email_edit,
        routine::inbox,
        routine::routine_rerun,
        routine::routine_settings,
        routine::routine_save_settings,
        routine::runner_status,
        routine::runner_repair,
        routine::test_capture,
        routine::test_save,
        routine::test_list,
        routine::test_delete,
        routine::test_run,
    ])
}

#[cfg(target_os = "macos")]
fn run_published(service: &str) -> Result<(), String> {
    // Hold the process-wide guard until dispatch and shutdown finish. Never
    // request Keychain interaction, change ACLs, or persist another token.
    let _guard = security_framework::os::macos::keychain::SecKeychain::disable_user_interaction()
        .map_err(|e| format!("could not disable Keychain prompts: {e}"))?;
    let dir = dirs::data_dir()
        .ok_or("could not locate Application Support")?
        .join(service);
    let keys = flow_ai::Keychain::new(service);
    tauri::async_runtime::block_on(minicoder_cli::serve_desktop_routines(
        dir,
        Arc::new(move |id| flow_ai::SecretStore::get_secret(&keys, id)),
    ))
}

pub fn run() {
    let context = tauri::generate_context!();
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--published-runner")) {
        if let Err(error) = run_published(&context.config().identifier) {
            eprintln!("Background runner: {error}");
            std::process::exit(1);
        }
        return;
    }
    with_commands(tauri::Builder::default())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let store = Store::open(dir.join("minicoder.db"))?;
            let keys = Arc::new(flow_ai::Keychain::new(app.config().identifier.clone()));
            let ai = AiState::load(Some(dir.clone()), keys.clone());
            let (db, triggers) = manage_services(app.handle(), store, ai, Vault(keys), Some(dir));
            // Runs paused when the app quit pick up where they were.
            let runtime = app.state::<flow_runtime::Runtime>().inner().clone();
            tauri::async_runtime::spawn(async move {
                let restored = flow_app::restore_paused(&runtime, Arc::new(|_| {}));
                if !restored.is_empty() {
                    eprintln!("picked up {} paused run(s)", restored.len());
                }
            });
            // Workflows left on last time start again.
            let hub = triggers.hub.clone();
            tauri::async_runtime::spawn(async move {
                for (id, result) in flow_app::triggers::restore(&db, &hub).await {
                    if let Err(e) = result {
                        eprintln!("couldn't turn triggers back on for {id}: {e}");
                    }
                }
            });
            app.manage(triggers);
            Ok(())
        })
        .build(context)
        .expect("error while building Minicoder")
        .run(|app, event| {
            // The app owns MCP server processes: stop them on the way out.
            if let tauri::RunEvent::Exit = event {
                let hub = app.state::<McpHub>().inner().clone();
                tauri::async_runtime::block_on(hub.shutdown());
            }
        });
}

#[cfg(test)]
mod tests;
