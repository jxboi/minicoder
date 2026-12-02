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
use crate::commands::{ai, connection, copilot, mcp, run, trigger, workflow};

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
    let services = AppServices::build(AppConfig {
        store,
        ai,
        vault,
        data_dir: dir,
        home,
        notifier,
        host: Arc::new(AppHost { app: app.clone() }),
    });
    let AppServices {
        db,
        ai,
        vault,
        mcp,
        runtime,
        copilot,
        triggers,
        trigger_settings_path,
    } = services;
    app.manage(db.clone());
    app.manage(runtime);
    app.manage(CopilotState(copilot));
    app.manage(ai);
    app.manage(vault);
    app.manage(mcp);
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
        workflow::workflow_load,
        workflow::workflow_save,
        workflow::workflow_rename,
        workflow::workflow_delete,
        run::run_workflow,
        run::cancel_run,
        run::run_list,
        run::run_load,
        run::run_delete,
        ai::ai_settings,
        ai::ai_save_settings,
        ai::ai_providers,
        ai::ai_set_key,
        ai::ai_clear_key,
        connection::connection_list,
        connection::connection_create,
        connection::connection_update,
        connection::connection_delete,
        mcp::mcp_list,
        mcp::mcp_save,
        mcp::mcp_delete,
        mcp::mcp_tools,
        copilot::copilot_validate,
        copilot::copilot_describe,
        copilot::copilot_edit,
        copilot::copilot_fix,
        copilot::copilot_suggest,
        copilot::copilot_explain,
        copilot::copilot_test_inputs,
        trigger::triggers_enable,
        trigger::triggers_disable,
        trigger::triggers_status,
        trigger::trigger_preview,
        trigger::trigger_settings,
        trigger::trigger_save_settings,
    ])
}

pub fn run() {
    with_commands(tauri::Builder::default())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let store = Store::open(dir.join("minicoder.db"))?;
            let keys = Arc::new(flow_ai::Keychain::new(app.config().identifier.clone()));
            let ai = AiState::load(Some(dir.clone()), keys.clone());
            let (db, triggers) = manage_services(app.handle(), store, ai, Vault(keys), Some(dir));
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
        .build(tauri::generate_context!())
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
