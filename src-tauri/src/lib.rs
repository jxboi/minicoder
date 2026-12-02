//! The desktop app: builds the services (store, AI, runtime, copilot,
//! triggers), hands them to Tauri's state, and registers the IPC commands
//! in [`commands`]. No business logic lives here.

mod commands;
mod db;
mod notify;

use std::path::PathBuf;
use std::sync::Arc;

use flow_copilot::Copilot;
use flow_engine::Engine;
use flow_mcp::McpHub;
use flow_nodes::{FsPolicy, NodeDeps, Registry};
use flow_runtime::{Runtime, SubRuns};
use flow_store::Store;
use tauri::Manager;

use crate::commands::ai::AiState;
use crate::commands::connection::Vault;
use crate::commands::copilot::CopilotState;
use crate::commands::trigger::Triggers;
use crate::commands::{ai, connection, copilot, mcp, run, trigger, workflow};
use crate::db::Db;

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
    let db = Db::new(store);
    // Call workflow nodes run saved workflows on the runtime built below.
    let calls = SubRuns::new(Arc::new(db.clone()));
    let secrets = connection::secrets(&db, &vault);
    let home = dir.as_ref().and_then(|_| app.path().home_dir().ok());
    // MCP servers start lazily, in ~/Minicoder so relative paths in their
    // arguments land there.
    let hub = match &home {
        Some(home) => {
            let cwd = home.join("Minicoder");
            let _ = std::fs::create_dir_all(&cwd);
            McpHub::with_cwd(secrets.clone(), cwd)
        }
        None => McpHub::new(secrets.clone()),
    }
    .with_servers(db.with(|s| s.mcp_servers()).unwrap_or_default());
    let mut deps = NodeDeps::new(ai.ai.clone())
        .with_secrets(secrets)
        .with_workflows(calls.clone())
        .with_vectors(Arc::new(db.clone()))
        .with_kv(Arc::new(db.clone()))
        .with_mcp(Arc::new(hub.clone()));
    if dir.is_some() {
        if let Some(home) = &home {
            deps = deps.with_fs(FsPolicy::home(home));
        }
        deps = deps.with_notifier(Arc::new(notify::DesktopNotifier(app.clone())));
    }
    let engine = Engine::new(Arc::new(Registry::with_deps(&deps)));
    let runtime = Runtime::new(engine, Arc::new(db.clone()));
    calls.attach(&runtime);
    let triggers = Triggers::new(app.clone(), runtime.clone(), dir);
    let copilot = Copilot::new(ai.ai.clone())
        .with_connections({
            let db = db.clone();
            Arc::new(move || connection::names(&db))
        })
        .with_workflows({
            let db = db.clone();
            Arc::new(move || {
                db.with(|s| s.list())
                    .map(|list| list.into_iter().map(|w| w.name).collect())
                    .unwrap_or_default()
            })
        })
        .with_mcp_servers({
            let hub = hub.clone();
            Arc::new(move || mcp::names(&hub))
        });
    app.manage(db.clone());
    app.manage(runtime);
    app.manage(CopilotState(copilot));
    app.manage(ai);
    app.manage(vault);
    app.manage(hub);
    (db, triggers)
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
                let ids = db.call(|s| s.triggers_enabled()).await.unwrap_or_default();
                for id in ids {
                    let key = id.clone();
                    let Ok((wf, history)) = db
                        .call(move |s| Ok((s.load(&key)?, s.list_runs(&key)?)))
                        .await
                    else {
                        continue;
                    };
                    if let Err(e) = hub.enable(wf, &history).await {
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
