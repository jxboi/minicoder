//! `minicoder-cli`: runs workflows, and serves their schedule, webhook and
//! file triggers, without the desktop window. It builds the same services
//! as the app ([`flow_app::AppServices`]) over the same database and
//! keychain, so a workflow saved in the app runs here by name.

mod bundle;
mod keys;
mod plugins;
mod print;
mod routines;
mod run;
mod serve;
mod tests_cmd;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Args, Parser, Subcommand};
use flow_ai::{KeyStore, SecretStore};
use flow_app::{AiState, AppConfig, AppServices, Vault};
use flow_store::Store;
use flow_trigger::TriggerHost;

#[derive(Parser)]
#[command(name = "minicoder-cli", version, about, long_about = None)]
struct Cli {
    #[command(flatten)]
    global: Global,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Global {
    /// The folder holding the database and settings. Defaults to the
    /// desktop app's, so both see the same workflows and history.
    #[arg(long, global = true, env = "MINICODER_DATA_DIR", value_name = "DIR")]
    data_dir: Option<PathBuf>,
    /// Use an empty in-memory database and no keychain: nothing is read
    /// from or saved to disk. Model keys come from the environment.
    #[arg(long, global = true, conflicts_with = "data_dir")]
    memory: bool,
    /// Don't use the OS keychain: model keys come from the environment, and
    /// connections that need a stored value fail. For CI and servers.
    #[arg(long, global = true)]
    no_keychain: bool,
    /// The folder plugins are installed in and loaded from. Defaults to
    /// `plugins` in the data folder; with --memory, to none (installs last
    /// for the command).
    #[arg(long, global = true, env = "MINICODER_PLUGINS_DIR", value_name = "DIR")]
    plugins_dir: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Run a workflow once and print what its Display nodes show.
    Run(run::RunArgs),
    /// Turn workflows' schedule, webhook, form and file triggers on and run them
    /// until interrupted (Ctrl-C). With --http, also serve the app's
    /// commands over HTTP for the UI.
    Serve(serve::ServeArgs),
    /// List saved workflows.
    List,
    /// Publish a workflow: its draft becomes the revision the background
    /// runner (`serve --published`) runs. Later edits stay drafts until
    /// the next publish.
    Publish(routines::PublishArgs),
    /// Pause a published routine: it admits no new runs, and runs already
    /// queued wait (they stay listed) until `resume`.
    Pause(routines::WorkflowArg),
    /// Resume a paused routine from now (times missed while paused are
    /// skipped).
    Resume(routines::WorkflowArg),
    /// Stop running a workflow in the background: its revisions and
    /// History stay, and the editor's triggers own it again.
    Unpublish(routines::WorkflowArg),
    /// Published routines' Live status and the runner (with a workflow,
    /// its History too).
    Routines(routines::RoutinesArgs),
    /// Queue a run that was interrupted again, on the same revision.
    Rerun(routines::RerunArgs),
    /// Run a workflow's saved tests against its draft (exit 1 if one
    /// fails), or list, save (from a History run) and delete them. Test
    /// runs are never saved to History or queued.
    Test(tests_cmd::TestArgs),
    /// List, install or remove plugin nodes (WebAssembly components).
    #[command(subcommand)]
    Plugins(plugins::PluginsCommand),
    /// Save a workflow, and the workflows it calls, as a `.minicoder`
    /// bundle. Connections and MCP servers go in by name only, never their
    /// values.
    Export(bundle::ExportArgs),
    /// Add the workflows in a `.minicoder` bundle (or a template), under
    /// new ids, and say what they need that isn't set up here.
    Import(bundle::ImportArgs),
    /// List the built-in templates `import --template` takes.
    Templates,
}

/// Exit codes: 0 the run succeeded, 1 it failed, 2 the command couldn't
/// start it (bad arguments, an unknown workflow, a graph that can't run),
/// 3 it paused to wait for an answer, 130 it was interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Ok = 0,
    Failed = 1,
    Usage = 2,
    Paused = 3,
    Interrupted = 130,
}

impl From<Exit> for ExitCode {
    fn from(e: Exit) -> Self {
        ExitCode::from(e as u8)
    }
}

/// An error worth stopping for, with the exit code to stop with.
pub struct Fail(pub Exit, pub String);

impl Fail {
    pub fn usage(message: impl Into<String>) -> Self {
        Self(Exit::Usage, message.into())
    }
}

impl From<String> for Fail {
    fn from(message: String) -> Self {
        Self(Exit::Failed, message)
    }
}

pub fn run_cli() -> ExitCode {
    let cli = Cli::parse();
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("error: couldn't start: {e}");
            return Exit::Failed.into();
        }
    };
    let result = rt.block_on(async {
        match cli.command {
            Command::Run(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                run::run(&services, args, cli.global.memory).await
            }
            Command::Serve(args) if args.published => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                let dir = data_dir(&cli.global)?;
                routines::serve(Arc::new(services), dir, args.hold_dispatch).await
            }
            Command::Serve(args) => {
                // With --http, the server hears what the desktop window would.
                let events = args.http.map(|_| flow_server::Events::new());
                let printer: Arc<dyn TriggerHost> = serve::Host::new();
                let (host, saved) = match &events {
                    Some(events) => (events.host(Some(printer)), Some(events.on_run_saved())),
                    None => (printer, None),
                };
                let services = open_with(&cli.global, host, saved)?;
                serve::serve(Arc::new(services), args, events).await
            }
            Command::List => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                list(&services)
            }
            Command::Publish(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                routines::publish(&services, args).await
            }
            Command::Pause(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                routines::control(&services, args, routines::Control::Pause).await
            }
            Command::Resume(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                routines::control(&services, args, routines::Control::Resume).await
            }
            Command::Unpublish(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                routines::control(&services, args, routines::Control::Unpublish).await
            }
            Command::Routines(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                routines::routines(&services, args).await
            }
            Command::Rerun(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                routines::rerun(&services, args).await
            }
            Command::Test(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                tests_cmd::test(&services, args).await
            }
            Command::Plugins(command) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                plugins::run(&services, command)
            }
            Command::Export(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                bundle::export(&services, args).await
            }
            Command::Import(args) => {
                let services = open(&cli.global, Arc::new(serve::Quiet))?;
                bundle::import(&services, args).await
            }
            Command::Templates => bundle::templates(),
        }
    });
    // Don't wait on stragglers (a hung MCP server, a slow HTTP call).
    rt.shutdown_timeout(std::time::Duration::from_secs(2));
    match result {
        Ok(exit) => exit.into(),
        Err(Fail(exit, message)) => {
            eprintln!("error: {message}");
            exit.into()
        }
    }
}

/// The desktop executable starts only this dispatcher in its launch agent.
#[cfg(target_os = "macos")]
pub async fn serve_desktop_routines(
    dir: PathBuf,
    notion_keys: flow_nodes::nodes::notion::ReadToken,
) -> Result<(), String> {
    let store = Store::open(flow_app::database_path(&dir)).map_err(|e| e.to_string())?;
    let memory = Arc::new(keys::EnvKeys::new(flow_ai::MemoryKeys::default()));
    let config = AppConfig {
        store,
        ai: AiState::load(Some(dir.clone()), memory.clone()),
        vault: Vault(memory),
        plugins_dir: None,
        home: None,
        data_dir: Some(dir.clone()),
        notifier: Some(Arc::new(print::StderrNotifier)),
        host: Arc::new(serve::Quiet),
        on_run_saved: None,
        supervisor: flow_app::supervisor::Supervisor::off("background dispatcher"),
        github_api: flow_nodes::nodes::github::api_from_env(),
        microsoft: Default::default(),
        google: Default::default(),
        // Never send a Keychain credential to a stand-in or an environment override.
        notion_api: flow_nodes::nodes::notion::NOTION_API.into(),
    };
    let services = AppServices::build_with_notion_reader(config, Some(notion_keys));
    routines::serve(Arc::new(services), Some(dir), false)
        .await
        .map(|_| ())
        .map_err(|e| e.1)
}

/// Builds the services over the app's database, or an in-memory one.
fn open(global: &Global, host: Arc<dyn TriggerHost>) -> Result<AppServices, Fail> {
    open_with(global, host, None)
}

/// [`open`], calling `saved` after each save of a run.
fn open_with(
    global: &Global,
    host: Arc<dyn TriggerHost>,
    saved: Option<flow_app::OnRunSaved>,
) -> Result<AppServices, Fail> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);
    if global.memory {
        let store = Store::open_in_memory().map_err(|e| e.to_string())?;
        let keys = keys::EnvKeys::new(flow_ai::MemoryKeys::default());
        let plugins = global.plugins_dir.clone();
        return Ok(build(store, keys, None, plugins, home, host, saved));
    }
    let dir = data_dir(global)?.expect("not --memory");
    std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;
    let plugins = Some(
        global
            .plugins_dir
            .clone()
            .unwrap_or_else(|| flow_app::plugins::default_dir(&dir)),
    );
    let path = flow_app::database_path(&dir);
    let store = Store::open(&path).map_err(|e| format!("couldn't open {}: {e}", path.display()))?;
    if global.no_keychain {
        let keys = keys::EnvKeys::new(flow_ai::MemoryKeys::default());
        return Ok(build(store, keys, Some(dir), plugins, home, host, saved));
    }
    let keys = keys::EnvKeys::new(flow_ai::Keychain::new(flow_app::APP_ID));
    Ok(build(store, keys, Some(dir), plugins, home, host, saved))
}

/// The data folder in use; `None` with --memory.
fn data_dir(global: &Global) -> Result<Option<PathBuf>, Fail> {
    if global.memory {
        return Ok(None);
    }
    global
        .data_dir
        .clone()
        .or_else(flow_app::default_data_dir)
        .map(Some)
        .ok_or_else(|| Fail::usage("can't tell where the data folder is; pass --data-dir"))
}

fn build<K: KeyStore + SecretStore + 'static>(
    store: Store,
    keys: K,
    data_dir: Option<PathBuf>,
    plugins_dir: Option<PathBuf>,
    home: Option<PathBuf>,
    host: Arc<dyn TriggerHost>,
    on_run_saved: Option<flow_app::OnRunSaved>,
) -> AppServices {
    let keys = Arc::new(keys);
    AppServices::build(AppConfig {
        github_api: flow_nodes::nodes::github::api_from_env(),
        microsoft: flow_nodes::oauth::Microsoft::from_env(),
        google: flow_nodes::oauth::Google::from_env(),
        notion_api: flow_nodes::nodes::notion::api_from_env(),
        store,
        ai: AiState::load(data_dir.clone(), keys.clone()),
        vault: Vault(keys),
        data_dir,
        home,
        notifier: Some(Arc::new(print::StderrNotifier)),
        host,
        on_run_saved,
        plugins_dir,
        supervisor: flow_app::supervisor::Supervisor::platform(),
    })
}

fn list(services: &AppServices) -> Result<Exit, Fail> {
    let workflows = services.db.with(|s| s.list())?;
    if workflows.is_empty() {
        eprintln!("No saved workflows.");
        return Ok(Exit::Ok);
    }
    let width = workflows
        .iter()
        .map(|w| w.name.chars().count())
        .max()
        .unwrap_or(0);
    let published = services.db.with(|s| s.published_all())?;
    for w in workflows {
        let mut state = String::new();
        if let Some(p) = published.iter().find(|p| p.workflow_id == w.id) {
            state.push_str(&format!("  published r{}", p.number));
            if p.paused_at.is_some() {
                state.push_str(" (paused)");
            }
        }
        if w.triggers_enabled {
            state.push_str("  triggers on");
        }
        println!(
            "{}  {:<width$}  {:>3} nodes{state}",
            w.id, w.name, w.node_count
        );
    }
    Ok(Exit::Ok)
}
