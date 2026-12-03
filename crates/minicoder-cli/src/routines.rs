//! Published routines from the command line (docs/PUBLISHED-ROUTINES-PLAN.md):
//! `publish` stores a workflow's draft as its active revision, and
//! `serve --published` is the background runner that runs published
//! schedules with the desktop app closed. One runner per data folder.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Local;
use clap::Args;
use flow_app::AppServices;
use flow_app::routines::{AdmitReport, Runner, RunnerHost, RunnerLock, RunnerOptions};
use flow_core::run::RunRecord;
use flow_store::routines::{Admitted, QueuedRun};
use tokio_util::sync::CancellationToken;

use crate::print;
use crate::{Exit, Fail};

#[derive(Args)]
pub struct PublishArgs {
    /// A saved workflow's id or name, or a workflow JSON file (saved
    /// first, as its draft).
    workflow: String,
}

/// `minicoder-cli publish`: the draft becomes the active revision.
pub async fn publish(services: &AppServices, args: PublishArgs) -> Result<Exit, Fail> {
    let wf = crate::run::resolve(services, &args.workflow).await?;
    if PathBuf::from(&args.workflow).is_file() {
        let draft = wf.clone();
        services.db.call(move |s| s.import(&draft)).await?;
    }
    let revision = flow_app::routines::publish(&services.db, services.runtime.engine(), &wf.id)
        .await
        .map_err(|e| {
            Fail::usage(format!(
                "couldn't publish “{}”:\n  {}",
                wf.name,
                e.replace('\n', "\n  ")
            ))
        })?;
    eprintln!(
        "Published “{}” as revision {} ({}).",
        revision.workflow.name,
        revision.number,
        print::short(&revision.id)
    );
    for line in schedules(&revision.workflow) {
        eprintln!("  {line}");
    }
    eprintln!("`minicoder-cli serve --published` runs it in the background.");
    Ok(Exit::Ok)
}

/// One line per schedule: its expression, zone and next time.
fn schedules(workflow: &flow_core::Workflow) -> Vec<String> {
    workflow
        .nodes
        .iter()
        .filter(|n| n.kind == flow_trigger::SCHEDULE)
        .map(|n| {
            let name = n.label.as_deref().unwrap_or(&n.id);
            let expr = n.config["cron"].as_str().unwrap_or("");
            let zone = n.config["timezone"].as_str().unwrap_or("local");
            let next = flow_trigger::CronSpec::parse(expr, zone)
                .ok()
                .and_then(|spec| spec.next_after(chrono::Utc::now()))
                .map(|at| {
                    format!(
                        ", next at {}",
                        at.with_timezone(&Local).format("%Y-%m-%d %H:%M")
                    )
                })
                .unwrap_or_default();
            format!("{name}: {expr} ({zone}){next}")
        })
        .collect()
}

/// `serve --published`: hold the data folder's runner lock, recover the
/// queue, and run published schedules until Ctrl-C.
pub async fn serve(
    services: Arc<AppServices>,
    data_dir: Option<PathBuf>,
    hold_dispatch: bool,
) -> Result<Exit, Fail> {
    let dir = data_dir.ok_or_else(|| {
        Fail::usage("--published needs a data folder (it can't run with --memory)")
    })?;
    let _lock = RunnerLock::acquire(&dir).map_err(Fail::usage)?;
    let runner = Runner::new(
        services.db.clone(),
        services.runtime.clone(),
        Arc::new(Printer(services.clone())),
        RunnerOptions {
            hold_dispatch,
            ..RunnerOptions::default()
        },
    );
    let recovered = runner.recover().await?;
    for id in &recovered.interrupted {
        eprintln!(
            "Interrupted: run {} was going when the runner stopped.",
            print::short(id)
        );
    }
    if !recovered.queued.is_empty() {
        let ids: Vec<&str> = recovered.queued.iter().map(|id| print::short(id)).collect();
        eprintln!("Resuming {} queued run(s): {}", ids.len(), ids.join(", "));
    }
    let routines = flow_app::routines::list(&services.db).await?;
    for (published, revision) in &routines {
        eprintln!("{} (revision {})", revision.workflow.name, published.number);
        for line in schedules(&revision.workflow) {
            eprintln!("  {line}");
        }
    }
    if hold_dispatch {
        eprintln!("Dispatch is held: runs are admitted and stay queued.");
    }
    eprintln!(
        "Serving {} published routine(s) from {}. Ctrl-C to stop.",
        routines.len(),
        dir.display()
    );

    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let (runner, cancel) = (runner.clone(), cancel.clone());
        async move { runner.run(cancel).await }
    });
    tokio::signal::ctrl_c()
        .await
        .map_err(|e| format!("couldn't wait for Ctrl-C: {e}"))?;
    eprintln!("Stopping…");
    cancel.cancel();
    let _ = task.await;
    // Runs still going after this end up Interrupted on the next start.
    runner.drain(std::time::Duration::from_secs(5)).await;
    services.mcp.shutdown().await;
    Ok(Exit::Ok)
}

/// Prints admissions, finished runs (with what they showed) and problems.
struct Printer(Arc<AppServices>);

impl Printer {
    fn name(&self, workflow_id: &str) -> String {
        let id = workflow_id.to_string();
        self.0
            .db
            .with(|s| s.load(&id))
            .map(|w| w.name)
            .unwrap_or_else(|_| workflow_id.to_string())
    }
}

impl RunnerHost for Printer {
    fn admitted(&self, report: &AdmitReport) {
        let when = Local::now().format("%H:%M:%S");
        let due = report.scheduled_at.with_timezone(&Local).format("%H:%M");
        let name = self.name(&report.workflow_id);
        let missed = match report.missed {
            0 => String::new(),
            n => format!(", standing for {} missed times", n + 1),
        };
        match &report.admitted {
            Admitted::Queued {
                run_id,
                revision_id,
            } => {
                let number = self
                    .0
                    .db
                    .with(|s| s.revision(revision_id))
                    .map(|r| r.number.to_string())
                    .unwrap_or_else(|_| "?".into());
                eprintln!(
                    "{when}  {name}: queued run {} for {due} (revision {number}{missed})",
                    print::short(run_id)
                );
            }
            Admitted::Coalesced { run_id } => eprintln!(
                "{when}  {name}: {due} folded into queued run {}",
                print::short(run_id)
            ),
            Admitted::NotPublished => {}
        }
    }

    fn finished(&self, run: &QueuedRun, record: &RunRecord) {
        let when = Local::now().format("%H:%M:%S");
        let number = self
            .0
            .db
            .with(|s| s.revision(&run.revision_id))
            .map(|r| r.number.to_string())
            .unwrap_or_else(|_| "?".into());
        eprintln!(
            "{when}  {} (revision {number}, {}): {}",
            record.workflow.name,
            run.detail,
            print::summary(record)
        );
        let shown = flow_runtime::shown(record);
        if !shown.is_empty() {
            println!("{}", print::shown_text(&shown));
        }
    }

    fn problem(&self, workflow_id: &str, message: &str) {
        match workflow_id {
            "" => eprintln!("  ! {message}"),
            id => eprintln!("  ! {}: {message}", self.name(id)),
        }
    }
}
