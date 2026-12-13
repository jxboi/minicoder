//! The app's services, built once for whichever adapter runs them: the
//! desktop app (`src-tauri`), the headless CLI (`minicoder-cli`) and the
//! HTTP server (`flow-server`). Adapters map their own arguments onto
//! these services and add no business logic of their own.

mod ai;
pub mod bundle;
pub mod cases;
pub mod chat;
pub mod connections;
mod db;
pub mod events;
pub mod labels;
pub mod lists;
pub mod mail;
pub mod mcp;
pub mod mini_app_templates;
pub mod mini_apps;
pub mod notion;
pub mod outbox;
pub mod overview;
pub mod people;
pub mod plugins;
pub mod routines;
pub mod seed;
pub mod supervisor;
pub mod templates;
pub mod triggers;
pub mod waits;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use flow_copilot::Copilot;
use flow_core::run::RunRecord;
use flow_engine::Engine;
use flow_mcp::McpHub;
use flow_nodes::{FsPolicy, McpServers, NodeDeps, Notifier, Registry};
use flow_runtime::{RunHistory, Runtime, SubRuns};
use flow_store::Store;
use flow_trigger::{TriggerHost, TriggerHub, TriggerSettings};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub use ai::AiState;
pub use connections::{Vault, names as connection_names, secrets};
pub use db::{AppResult, Db};
pub use plugins::{PluginInfo, Plugins};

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

/// Called after each save of a run.
pub type OnRunSaved = Arc<dyn Fn(&RunRecord) + Send + Sync>;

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
    /// Called after each save of a run (each checkpoint, and the end), once
    /// it is in the database.
    pub on_run_saved: Option<OnRunSaved>,
    /// Where plugins are installed. `None` keeps installs in memory for
    /// this process. Usually [`plugins::default_dir`] of the data folder.
    pub plugins_dir: Option<PathBuf>,
    /// What keeps the background runner alive for published routines:
    /// [`supervisor::Supervisor::platform`], or
    /// [`supervisor::Supervisor::off`] (tests).
    pub supervisor: supervisor::Supervisor,
    /// The GitHub API `data.github_issues` reads:
    /// [`flow_nodes::nodes::github::GITHUB_API`], or a local stand-in
    /// (`MINICODER_GITHUB_API`, see
    /// [`flow_nodes::nodes::github::api_from_env`]).
    pub github_api: String,
    /// Where Outlook steps and **Connect Outlook** reach Microsoft:
    /// [`flow_nodes::oauth::Microsoft::from_env`], or local stand-ins.
    pub microsoft: flow_nodes::oauth::Microsoft,
    /// Where Gmail steps and **Connect Gmail** reach Google:
    /// [`flow_nodes::oauth::Google::from_env`], or local stand-ins.
    pub google: flow_nodes::oauth::Google,
    /// Where Notion steps and **Connect Notion** reach Notion:
    /// [`flow_nodes::nodes::notion::api_from_env`], or a local stand-in.
    pub notion_api: String,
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
    /// Plugin nodes: install, remove, and the catalog with them.
    pub plugins: Plugins,
    /// Published routines: publish, pause, **Live**, **History**, and the
    /// runner's agent.
    pub routines: routines::Routines,
    /// **Connect Outlook**, **Connect Gmail**, and the folder and label
    /// pickers.
    pub mail: mail::Mail,
    /// **Connect Notion** and the database picker.
    pub notion: notion::Notion,
    /// Mini apps and their records.
    pub mini_apps: mini_apps::MiniApps,
    /// Events and their seats, which mini apps link to.
    pub events: events::Events,
    /// People across forms, and their customer IDs.
    pub people: people::People,
    /// Lists of people.
    pub lists: lists::Lists,
    /// Where trigger settings (the webhook port) are saved.
    pub trigger_settings_path: Option<PathBuf>,
}

impl AppServices {
    /// Builds the services. Nothing starts until it's used: MCP servers
    /// start lazily and triggers when they're enabled.
    pub fn build(config: AppConfig) -> Self {
        Self::build_with_notion_reader(config, None)
    }

    /// The native dispatcher can supply a separate reader only to the Notion
    /// query executor. Templates, other nodes and management APIs keep the general vault.
    pub fn build_with_notion_reader(
        config: AppConfig,
        reader: Option<flow_nodes::nodes::notion::ReadToken>,
    ) -> Self {
        let AppConfig {
            store,
            ai,
            vault,
            data_dir,
            home,
            notifier,
            host,
            on_run_saved,
            plugins_dir,
            supervisor,
            github_api,
            microsoft,
            google,
            notion_api,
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
        // Mini app nodes add and read records through the service; it
        // starts their runs once the hub below exists.
        // One outbox for Inbox approvals and Email the patron, so they
        // share what's in flight.
        let outbox = outbox::Outbox::new(db.clone(), &vault, microsoft.clone());
        let mini_apps = mini_apps::MiniApps::new(db.clone()).with_outbox(outbox.clone());
        let labeler = flow_nodes::nodes::github::Labeler::new(secrets.clone(), github_api.clone());
        let mut deps = NodeDeps::new(ai.ai.clone())
            .with_secrets(secrets)
            .with_workflows(calls.clone())
            .with_vectors(Arc::new(db.clone()))
            .with_kv(Arc::new(db.clone()))
            .with_baselines(Arc::new(db.clone()))
            .with_mcp(Arc::new(mcp.clone()))
            .with_github_api(github_api.clone())
            .with_microsoft(microsoft.clone())
            .with_google(google.clone())
            .with_notion_api(notion_api.clone())
            .with_mini_apps(Arc::new(mini_apps.clone()));
        if data_dir.is_some() && reader.is_none() {
            deps.notion_writes = Some(Arc::new(db.clone()));
        }
        deps.notion_reader = reader;
        if let Some(home) = &home {
            deps = deps.with_fs(FsPolicy::home(home));
        }
        if let Some(notifier) = notifier {
            deps = deps.with_notifier(notifier);
        }
        let engine = Engine::new(Arc::new(Registry::with_deps(&deps)));
        let plugins = Plugins::load(plugins_dir, deps, engine.clone());
        let routines =
            routines::Routines::new(db.clone(), engine.clone(), data_dir.clone(), supervisor)
                .with_github_api(github_api)
                .with_labels(labels::Labels::new(db.clone(), labeler))
                .with_outbox(outbox);
        let history = History {
            db: db.clone(),
            on_saved: on_run_saved,
        };
        let runtime = Runtime::new(engine, Arc::new(history));
        calls.attach(&runtime);

        let mail =
            mail::Mail::new(db.clone(), &vault, microsoft, data_dir.clone()).with_google(google);
        let notion = notion::Notion::new(db.clone(), &vault, notion_api);
        let events = events::Events::new(db.clone()).with_apps(mini_apps.clone());
        let people = people::People::new(db.clone());
        let lists = lists::Lists::new(db.clone(), mini_apps.clone());
        let trigger_settings_path = data_dir.map(|d| d.join("trigger-settings.json"));
        let triggers = TriggerHub::new(
            runtime.clone(),
            host,
            read_settings(trigger_settings_path.as_deref()),
        );
        // Published workflows belong to the background runner: this hub
        // checks before admitting each event.
        triggers::guard(&db, &triggers);
        mini_apps.attach(triggers.clone());

        let copilot = Copilot::new(ai.ai.clone())
            .with_catalog_source({
                let plugins = plugins.clone();
                Arc::new(move || plugins.catalog())
            })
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
            })
            .with_templates(Arc::new(templates::list))
            .with_publishing(routines::ALLOWED_KINDS, {
                let db = db.clone();
                Arc::new(move || {
                    db.with(|s| {
                        s.published_all()?
                            .into_iter()
                            .map(|p| s.load(&p.workflow_id).map(|w| w.name))
                            .collect()
                    })
                    .unwrap_or_default()
                })
            })
            .with_tests({
                let db = db.clone();
                Arc::new(move || {
                    db.with(|s| {
                        s.case_counts()?
                            .into_iter()
                            .map(|(id, n)| s.load(&id).map(|w| (w.name, n)))
                            .collect()
                    })
                    .unwrap_or_default()
                })
            });

        Self {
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
        }
    }

    /// Every node type the palette offers: the built-ins and the plugins'.
    pub fn catalog(&self) -> Vec<flow_core::NodeDescriptor> {
        self.plugins.catalog()
    }
}

/// Picks up runs that were paused (or still going) when the last process
/// using this database stopped. Paused runs wait again; runs cut off
/// mid-step are saved as cancelled. The resumed runs' events go to
/// `on_event`. Returns their ids.
pub fn restore_paused(runtime: &Runtime, on_event: flow_engine::EventSink) -> Vec<String> {
    runtime.restore(on_event)
}

/// Runs go to the database; the adapter hears about each save.
struct History {
    db: Db,
    on_saved: Option<OnRunSaved>,
}

impl RunHistory for History {
    fn save_run(&self, record: &RunRecord) {
        self.db.save_run(record);
        if let Some(on_saved) = &self.on_saved {
            on_saved(record);
        }
    }

    fn load_run(&self, id: &str) -> Option<RunRecord> {
        self.db.load_run(id)
    }

    fn unfinished_runs(&self) -> Vec<RunRecord> {
        self.db.unfinished_runs()
    }
}

/// Signs approval links with the key kept in the vault, so links sent
/// before a restart still work, and a link sent by the desktop app works
/// when the CLI serves it (and the other way round). Call it where links
/// are served: it reads the vault (the OS keychain), which may prompt.
pub fn sign_approval_links(hub: &TriggerHub, vault: &Vault) {
    hub.set_link_secret(&link_secret(vault));
}

/// The approval-link key from the vault, made on first use.
fn link_secret(vault: &Vault) -> Vec<u8> {
    const ID: &str = "approval-links";
    if let Ok(Some(secret)) = vault.0.get_secret(ID) {
        return secret.into_bytes();
    }
    let secret = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    if let Err(e) = vault.0.set_secret(ID, &secret) {
        eprintln!("couldn't keep the approval link key; links last until this process stops: {e}");
    }
    secret.into_bytes()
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
pub(crate) fn read_settings<T: DeserializeOwned + Default>(path: Option<&Path>) -> T {
    path.and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn write_settings<T: Serialize>(path: Option<&Path>, settings: &T) -> AppResult<()> {
    if let Some(path) = path {
        let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
