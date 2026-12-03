//! `minicoder-cli serve`: the desktop app's trigger hub without the window.
//! With no workflows named it turns on the ones whose triggers were left on
//! in the app; named workflows run for this session only, and the saved
//! on/off switches are never changed.

use std::collections::HashMap;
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

pub async fn serve(services: &AppServices, args: ServeArgs) -> Result<Exit, Fail> {
    let hub = &services.triggers;
    if let Some(port) = args.port {
        hub.set_settings(TriggerSettings { webhook_port: port })
            .await;
    }

    flow_app::sign_approval_links(hub, &services.vault);
    // Print where to answer each wait as it opens, including the ones of
    // runs picked up below.
    watch_waits(services);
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
                Ok(status) => enabled.push((name_of(services, &id), status)),
                Err(e) => eprintln!("couldn't turn on {id}: {e}"),
            }
        }
    } else {
        for arg in &args.workflows {
            let wf = crate::run::resolve(services, arg).await?;
            let (id, name) = (wf.id.clone(), wf.name.clone());
            let history = services.db.with(|s| s.list_runs(&id)).unwrap_or_default();
            let status = hub
                .enable(wf, &history)
                .await
                .map_err(|e| Fail::usage(format!("“{name}”: {e}")))?;
            enabled.push((name, status));
        }
    }
    if enabled.is_empty() && resumed.is_empty() {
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
    for (_, status) in &enabled {
        // Not flow_app::triggers::disable: the saved switch stays as it was.
        hub.disable(&status.workflow_id).await;
    }
    services.mcp.shutdown().await;
    Ok(Exit::Ok)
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
            // The hub starts its server when a wait opens; give it a moment.
            let mut url = None;
            for _ in 0..20 {
                url = match wait.kind {
                    WaitKind::Approval => hub.approval_url(&run_id, &wait.key).await,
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
