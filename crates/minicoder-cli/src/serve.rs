//! `minicoder-cli serve`: the desktop app's trigger hub without the window.
//! With no workflows named it turns on the ones whose triggers were left on
//! in the app; named workflows run for this session only, and the saved
//! on/off switches are never changed.
//!
//! With `--http <port>` it also serves the app's commands over HTTP
//! ([`flow_server`]), so the UI (`pnpm dev:ui` starts one, or a built
//! `dist/` passed with `--ui`) runs on this process: the desktop app
//! without its window. `--seed` adds example workflows first.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::{Local, TimeZone};
use clap::Args;
use flow_app::AppServices;
use flow_core::run::{RunRecord, WaitKind};
use flow_nodes::WaitChange;
use flow_trigger::{TriggerHost, TriggerSettings, TriggerState, WorkflowTriggers};

use crate::print;
use crate::{Exit, Fail};

#[derive(Args)]
pub struct ServeArgs {
    /// Workflow JSON files, or saved workflows' ids or names. Defaults to
    /// every workflow whose triggers are on in the app.
    workflows: Vec<String>,
    /// The webhook server's port for this session (the saved setting is
    /// left alone; 0 picks a free port).
    #[arg(long)]
    port: Option<u16>,
    /// Also serve the app's commands over HTTP on this port (0 picks a
    /// free one), for the UI. See docs/PHASE-7-SERVER.md.
    #[arg(long, value_name = "PORT")]
    pub http: Option<u16>,
    /// The address the HTTP server listens on. Anything but a loopback
    /// address needs --token.
    #[arg(long, value_name = "IP", default_value_t = IpAddr::V4(Ipv4Addr::LOCALHOST), requires = "http")]
    host: IpAddr,
    /// A token every HTTP request must carry (`Authorization: Bearer …`).
    #[arg(
        long,
        env = "MINICODER_SERVER_TOKEN",
        hide_env_values = true,
        requires = "http"
    )]
    token: Option<String>,
    /// A built UI folder (`pnpm build:ui` makes `dist/`) to serve at `/`.
    #[arg(long, value_name = "DIR", requires = "http")]
    ui: Option<PathBuf>,
    /// Be the background runner: run the published routines' schedules
    /// (see `minicoder-cli publish`), with the desktop app closed. One
    /// runner per data folder; a second one refuses to start.
    #[arg(long, conflicts_with_all = ["workflows", "http", "port"])]
    pub published: bool,
    /// With --published: admit runs but don't dispatch them (for tests of
    /// stopping between the two).
    #[arg(long, hide = true, requires = "published")]
    pub hold_dispatch: bool,
    /// Workflow files, or folders of them, to add before serving. One is
    /// skipped if a workflow with its id or name is already saved, so
    /// later edits are kept. `pnpm dev:ui` seeds `docs/examples/cli`.
    #[arg(long, value_name = "PATH", requires = "http")]
    seed: Vec<PathBuf>,
}

/// A host for commands that start no triggers.
pub struct Quiet;

impl TriggerHost for Quiet {
    fn run_finished(&self, _: &RunRecord) {}
    fn status_changed(&self, _: &WorkflowTriggers) {}
}

/// Prints each trigger-started run as it finishes, and triggers that
/// newly fail.
pub struct Host {
    /// The last error printed per (workflow, trigger node).
    errors: Mutex<HashMap<(String, String), String>>,
}

impl Host {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            errors: Mutex::default(),
        })
    }
}

impl TriggerHost for Host {
    fn run_finished(&self, record: &RunRecord) {
        let when = Local::now().format("%H:%M:%S");
        let by = record
            .trigger
            .as_ref()
            .map(|t| format!(" ({})", t.detail))
            .unwrap_or_default();
        eprintln!(
            "{when}  {}{by}: {}",
            record.workflow.name,
            print::summary(record)
        );
    }

    fn status_changed(&self, status: &WorkflowTriggers) {
        let Ok(mut errors) = self.errors.lock() else {
            return;
        };
        for t in &status.triggers {
            let key = (status.workflow_id.clone(), t.node.clone());
            match &t.error {
                Some(e) if errors.get(&key) != Some(e) => {
                    eprintln!("  ! {}: {e}", t.name);
                    errors.insert(key, e.clone());
                }
                Some(_) => {}
                None => {
                    errors.remove(&key);
                }
            }
        }
    }
}

pub async fn serve(
    services: Arc<AppServices>,
    args: ServeArgs,
    events: Option<Arc<flow_server::Events>>,
) -> Result<Exit, Fail> {
    let hub = &services.triggers;
    if let Some(port) = args.port {
        hub.set_settings(TriggerSettings { webhook_port: port })
            .await;
    }

    if !args.seed.is_empty() {
        let seeded = flow_app::seed::seed(&services.db, &args.seed).map_err(Fail::usage)?;
        let added = seeded
            .iter()
            .filter(|(_, s)| *s == flow_app::seed::Seeded::Added)
            .count();
        eprintln!(
            "Seeded {added} workflow(s); {} already there.",
            seeded.len() - added
        );
    }
    flow_app::sign_approval_links(hub, &services.vault);
    // Print where to answer each wait as it opens, including the ones of
    // runs picked up below.
    watch_waits(&services);
    // Resumed runs aren't trigger-started, so the host doesn't hear them
    // finish: print them here, from their saved record.
    let finished = {
        let runtime = services.runtime.clone();
        let host = Host::new();
        Arc::new(move |event: flow_engine::RunEvent| {
            if let flow_engine::RunEvent::RunFinished { run_id, .. } = &event
                && let Some(record) = runtime.history_run(run_id)
            {
                host.run_finished(&record);
            }
        })
    };
    let resumed = flow_app::restore_paused(&services.runtime, finished);

    let mut enabled: Vec<(String, WorkflowTriggers)> = Vec::new();
    if args.workflows.is_empty() {
        for (id, result) in flow_app::triggers::restore(&services.db, hub).await {
            match result {
                Ok(status) => enabled.push((name_of(&services, &id), status)),
                Err(e) => eprintln!("couldn't turn on {id}: {e}"),
            }
        }
    } else {
        for arg in &args.workflows {
            let wf = crate::run::resolve(&services, arg).await?;
            let (id, name) = (wf.id.clone(), wf.name.clone());
            let key = id.clone();
            if services.db.call(move |s| s.is_published(&key)).await? {
                return Err(Fail::usage(format!(
                    "“{name}” is published: `minicoder-cli serve --published` runs it"
                )));
            }
            let history = services.db.with(|s| s.list_runs(&id)).unwrap_or_default();
            let status = hub
                .enable(wf, &history)
                .await
                .map_err(|e| Fail::usage(format!("“{name}”: {e}")))?;
            enabled.push((name, status));
        }
    }
    let http = match (args.http, events) {
        (Some(port), Some(events)) => Some(start_http(&services, events, port, &args).await?),
        _ => None,
    };
    if enabled.is_empty() && resumed.is_empty() && http.is_none() {
        return Err(Fail::usage(
            "no workflow has its triggers on; name one, e.g. `minicoder-cli serve digest.json`",
        ));
    }
    for (name, status) in &enabled {
        eprintln!("{name}");
        for line in describe(status) {
            eprintln!("  {line}");
        }
    }
    if !resumed.is_empty() {
        eprintln!("Picked up {} paused run(s).", resumed.len());
    }
    eprintln!("Serving {} workflow(s). Ctrl-C to stop.", enabled.len());

    tokio::signal::ctrl_c()
        .await
        .map_err(|e| format!("couldn't wait for Ctrl-C: {e}"))?;
    eprintln!("Stopping…");
    if let Some((stop, server)) = http {
        let _ = stop.send(());
        // Open event streams don't end on their own: don't wait long.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), server).await;
    }
    for (_, status) in &enabled {
        // Not flow_app::triggers::disable: the saved switch stays as it was.
        hub.disable(&status.workflow_id).await;
    }
    services.mcp.shutdown().await;
    Ok(Exit::Ok)
}

/// Starts the HTTP server; returns its stop switch and task.
async fn start_http(
    services: &Arc<AppServices>,
    events: Arc<flow_server::Events>,
    port: u16,
    args: &ServeArgs,
) -> Result<
    (
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ),
    Fail,
> {
    let options = flow_server::Options {
        token: args.token.clone().filter(|t| !t.is_empty()),
        ui_dir: args.ui.clone(),
    };
    if let Some(dir) = &options.ui_dir
        && !dir.join("index.html").is_file()
    {
        return Err(Fail::usage(format!(
            "{} has no index.html; build the UI with `pnpm build:ui`",
            dir.display()
        )));
    }
    let listener = flow_server::bind(SocketAddr::new(args.host, port), &options)
        .await
        .map_err(Fail::usage)?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("couldn't read the server's address: {e}"))?;
    let router = flow_server::router(services.clone(), events, options.clone());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let shutdown = async {
            let _ = stopped.await;
        };
        if let Err(e) = flow_server::serve(listener, router, shutdown).await {
            eprintln!("the HTTP server stopped: {e}");
        }
    });
    eprintln!("HTTP: http://{addr}/api");
    if options.ui_dir.is_some() {
        eprintln!("UI:   http://{addr}/");
    }
    Ok((stop, server))
}

/// Prints each wait as it opens, with its approval link or webhook URL.
fn watch_waits(services: &AppServices) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let runtime = services.runtime.clone();
    let hub = services.triggers.clone();
    services.runtime.waits().subscribe(move |change| {
        let WaitChange::Opened { run_id, wait } = change else {
            return;
        };
        let (runtime, hub, run_id, wait) =
            (runtime.clone(), hub.clone(), run_id.clone(), wait.clone());
        rt.spawn(async move {
            let name = runtime
                .history_run(&run_id)
                .map(|r| r.workflow.name)
                .unwrap_or_else(|| "A workflow".into());
            if wait.is_notion_write() {
                eprintln!(
                    "{name} needs approval for a Notion write. Review it in Preview or Inbox."
                );
                return;
            }
            // The hub starts its server when a wait opens; give it a moment.
            let mut url = None;
            for _ in 0..20 {
                url = match wait.kind {
                    WaitKind::Approval => hub.approval_url(&run_id, &wait.key).await,
                    WaitKind::Form => hub.answer_url(&run_id, &wait.key).await,
                    WaitKind::Webhook => {
                        hub.wait_url(wait.correlation.as_deref().unwrap_or_default())
                            .await
                    }
                };
                if url.is_some() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            let when = Local::now().format("%H:%M:%S");
            let what = match wait.kind {
                WaitKind::Approval => "needs approval",
                WaitKind::Form => "needs answers",
                WaitKind::Webhook => "waits for a request",
            };
            eprintln!("{when}  {name} {what}: {}", wait.message);
            if let Some(url) = url {
                eprintln!("          {url}");
            }
        });
    });
}

fn name_of(services: &AppServices, id: &str) -> String {
    services
        .db
        .with(|s| s.load(id))
        .map(|w| w.name)
        .unwrap_or_else(|_| id.to_string())
}

/// One line per trigger: where it listens, or when it fires next.
fn describe(status: &WorkflowTriggers) -> Vec<String> {
    status
        .triggers
        .iter()
        .map(|t| {
            let what = if t.state == TriggerState::Error {
                format!("error: {}", t.error.as_deref().unwrap_or("couldn't start"))
            } else if let Some(url) = &t.url {
                url.clone()
            } else if let Some(folder) = &t.folder {
                format!("watching {folder}")
            } else if let Some(next) = t.next_runs.first() {
                match Local.timestamp_millis_opt(*next).single() {
                    Some(at) => format!("next at {}", at.format("%Y-%m-%d %H:%M")),
                    None => "scheduled".into(),
                }
            } else {
                "on".into()
            };
            format!("{}: {what}", t.name)
        })
        .collect()
}
