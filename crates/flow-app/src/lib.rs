//! The app's services, built once for whichever adapter runs them: the
//! desktop app (`src-tauri`), the headless CLI (`minicoder-cli`), and later
//! an HTTP server. Adapters map their own arguments onto these services
//! and add no business logic of their own.

mod ai;
mod connections;
mod db;
pub mod triggers;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use flow_copilot::Copilot;
use flow_engine::Engine;
use flow_mcp::McpHub;
use flow_nodes::{FsPolicy, McpServers, NodeDeps, Notifier, Registry};
use flow_runtime::{Runtime, SubRuns};
use flow_store::Store;
use flow_trigger::{TriggerHost, TriggerHub, TriggerSettings};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub use ai::AiState;
pub use connections::{Vault, names as connection_names, secrets};
pub use db::{AppResult, Db};

/// The app's identifier: its data folder's name and its keychain service.
/// Matches `identifier` in `src-tauri/tauri.conf.json`, so the desktop app
/// and the CLI share workflows, run history and keys.
pub const APP_ID: &str = "dev.minicoder.desktop";

/// Where the desktop app keeps its database and settings files on this OS
/// (the same folder Tauri's `app_data_dir` resolves to).
pub fn default_data_dir() -> Option<PathBuf> {
    platform_data_dir().map(|d| d.join(APP_ID))
}

fn platform_data_dir() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        var("APPDATA")
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))
    }
}

/// The database file inside a data folder.
pub fn database_path(data_dir: &Path) -> PathBuf {
    data_dir.join("minicoder.db")
}

/// What an adapter supplies to build the services.
pub struct AppConfig {
    pub store: Store,
    pub ai: AiState,
    pub vault: Vault,
    /// Holds the settings files (trigger settings). `None` keeps settings
    /// in memory only.
    pub data_dir: Option<PathBuf>,
    /// The user's home folder: file nodes may read and write under it, and
    /// MCP servers start in `~/Minicoder`. `None` gives file nodes no
    /// folders at all.
    pub home: Option<PathBuf>,
    /// Where `output.notify` goes. `None` drops notifications.
    pub notifier: Option<Arc<dyn Notifier>>,
    /// Hears about trigger-started runs and trigger status changes.
    pub host: Arc<dyn TriggerHost>,
}

/// Every service, ready to use. Fields are public so an adapter can hand
/// each one to its own state container.
pub struct AppServices {
    pub db: Db,
    pub ai: AiState,
    pub vault: Vault,
    pub mcp: McpHub,
    pub runtime: Runtime,
    pub copilot: Copilot,
    pub triggers: TriggerHub,
    /// Where trigger settings (the webhook port) are saved.
    pub trigger_settings_path: Option<PathBuf>,
}

impl AppServices {
    /// Builds the services. Nothing starts until it's used: MCP servers
    /// start lazily and triggers when they're enabled.
    pub fn build(config: AppConfig) -> Self {
        let AppConfig {
            store,
            ai,
            vault,
            data_dir,
            home,
            notifier,
            host,
        } = config;
        let db = Db::new(store);
        // Call workflow nodes run saved workflows on the runtime built below.
        let calls = SubRuns::new(Arc::new(db.clone()));
        let secrets = connections::secrets(&db, &vault);
        // MCP servers start lazily, in ~/Minicoder so relative paths in
        // their arguments land there.
        let mcp = match &home {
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
            .with_mcp(Arc::new(mcp.clone()));
        if let Some(home) = &home {
            deps = deps.with_fs(FsPolicy::home(home));
        }
        if let Some(notifier) = notifier {
            deps = deps.with_notifier(notifier);
        }
        let engine = Engine::new(Arc::new(Registry::with_deps(&deps)));
        let runtime = Runtime::new(engine, Arc::new(db.clone()));
        calls.attach(&runtime);

        let trigger_settings_path = data_dir.map(|d| d.join("trigger-settings.json"));
        let triggers = TriggerHub::new(
            runtime.clone(),
            host,
            read_settings(trigger_settings_path.as_deref()),
        );

        let copilot = Copilot::new(ai.ai.clone())
            .with_connections({
                let db = db.clone();
                Arc::new(move || connections::names(&db))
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
                let mcp = mcp.clone();
                Arc::new(move || mcp.names())
            });

        Self {
            db,
            ai,
            vault,
            mcp,
            runtime,
            copilot,
            triggers,
            trigger_settings_path,
        }
    }
}

/// Saves trigger settings (if there's a file for them) and applies them.
pub async fn save_trigger_settings(
    hub: &TriggerHub,
    path: Option<&Path>,
    settings: TriggerSettings,
) -> AppResult<()> {
    write_settings(path, &settings)?;
    hub.set_settings(settings).await;
    Ok(())
}

/// A settings file's contents, or the defaults if it's missing or unreadable.
fn read_settings<T: DeserializeOwned + Default>(path: Option<&Path>) -> T {
    path.and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_settings<T: Serialize>(path: Option<&Path>, settings: &T) -> AppResult<()> {
    if let Some(path) = path {
        let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
