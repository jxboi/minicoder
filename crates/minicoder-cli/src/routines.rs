//! Published routines from the command line (docs/PUBLISHED-ROUTINES-PLAN.md):
//! `publish` stores a workflow's draft as its active revision (once its
//! saved tests pass on it: exit 1 and nothing published if one fails), and
//! `serve --published` is the background runner that runs published
//! schedules with the desktop app closed. One runner per data folder.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Local;
use clap::Args;
use flow_app::AppServices;
use flow_app::routines::{
    AdmitReport, CheckOutcome, RoutineSettings, Runner, RunnerHost, RunnerLock, RunnerOptions,
};
use flow_core::run::RunRecord;
use flow_runtime::WorkflowSource;
use flow_store::routines::{Admitted, QueuedRun};
use flow_trigger::admission::Delivery;
use tokio_util::sync::CancellationToken;

use crate::print;
use crate::{Exit, Fail};

#[derive(Args)]
pub struct PublishArgs {
    /// A saved workflow's id or name, or a workflow JSON file (saved
    /// first, as its draft).
    workflow: String,
}

/// `minicoder-cli publish`: the draft becomes the active revision, and
/// the runner's agent is installed if this is the first routine.
pub async fn publish(services: &AppServices, args: PublishArgs) -> Result<Exit, Fail> {
    let wf = crate::run::resolve(services, &args.workflow).await?;
    if PathBuf::from(&args.workflow).is_file() {
        let draft = wf.clone();
        services.db.call(move |s| s.import(&draft)).await?;
    }
    let tests = services.routines.tests(&wf.id).await?.len();
    if tests > 0 {
        eprintln!(
            "Running {tests} saved test{} against the draft of “{}”…",
            if tests == 1 { "" } else { "s" },
            wf.name
        );
    }
    let result = services.routines.publish(&wf.id).await.map_err(|e| {
        Fail::usage(format!(
            "couldn't publish “{}”:\n  {}",
            wf.name,
            e.replace('\n', "\n  ")
        ))
    })?;
    if let Some(check) = &result.check {
        if check.outcome == CheckOutcome::Failed {
            for case in &check.report.cases {
                crate::tests_cmd::print_result(case);
            }
        }
        if !result.published {
            // A failed test or an edit during the check: the active
            // revision stays, and the message says how to retry.
            return Err(Fail(
                Exit::Failed,
                format!(
                    "didn't publish “{}”:\n  {}",
                    wf.name,
                    check.message.replace('\n', "\n  ")
                ),
            ));
        }
        eprintln!("{}.", check.message);
    }
    let status = result.status;
    let revision = status
        .revision
        .as_ref()
        .ok_or_else(|| format!("“{}” isn't published", wf.name))?;
    let id = revision.id.clone();
    let revision = services.db.call(move |s| s.revision(&id)).await?;
    eprintln!(
        "Published “{}” as revision {} ({}).",
        revision.workflow.name,
        revision.number,
        print::short(&revision.id)
    );
    for line in triggers(&revision.workflow, &services.routines.settings()) {
        eprintln!("  {line}");
    }
    for b in flow_app::routines::bindings(&revision.workflow) {
        eprintln!("  {}", binding_line(&b));
    }
    if status.paused_at.is_some() {
        eprintln!("It is paused: `minicoder-cli resume` runs it again.");
    }
    eprintln!("{}", runner_line(&status.runner));
    Ok(Exit::Ok)
}

#[derive(Args)]
pub struct WorkflowArg {
    /// A published workflow's id or name.
    workflow: String,
}

/// What `pause`, `resume` and `unpublish` do.
#[derive(Clone, Copy)]
pub enum Control {
    Pause,
    Resume,
    Unpublish,
}

/// `minicoder-cli pause|resume|unpublish`.
pub async fn control(
    services: &AppServices,
    args: WorkflowArg,
    what: Control,
) -> Result<Exit, Fail> {
    let wf = services
        .db
        .load(&args.workflow)
        .await
        .map_err(Fail::usage)?;
    let routines = &services.routines;
    let status = match what {
        Control::Pause => routines.pause(&wf.id).await,
        Control::Resume => routines.resume(&wf.id).await,
        Control::Unpublish => routines.unpublish(&wf.id).await,
    }
    .map_err(Fail::usage)?;
    let queued = status.queue.iter().filter(|q| q.state == "queued").count();
    match what {
        Control::Pause => eprintln!(
            "Paused “{}”: it admits nothing new{}.",
            wf.name,
            match queued {
                0 => String::new(),
                n => format!("; {n} queued run(s) wait for Resume"),
            }
        ),
        Control::Resume => eprintln!("Resumed “{}”.", wf.name),
        Control::Unpublish => eprintln!(
            "Unpublished “{}”: its revisions and History stay; the editor's triggers own it again.",
            wf.name
        ),
    }
    eprintln!("{}", runner_line(&status.runner));
    Ok(Exit::Ok)
}

#[derive(Args)]
pub struct RoutinesArgs {
    /// Show one workflow's Live status and History.
    workflow: Option<String>,
    /// Install, reload or remove the runner's agent to match the routines.
    #[arg(long)]
    repair: bool,
    /// Let the runner serve published Webhook triggers (on, the default)
    /// or not (off). Saved in the data folder; a running runner picks it
    /// up within 5 seconds.
    #[arg(long, value_name = "on|off", value_parser = on_off)]
    published_webhooks: Option<bool>,
    /// The runner's webhook port on 127.0.0.1 (saved; default 8788).
    #[arg(long, value_name = "PORT")]
    webhook_port: Option<u16>,
    /// Runs a routine may have queued or going before webhook requests
    /// are refused with 429 (saved; default 32).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    queue_capacity: Option<u32>,
}

fn on_off(text: &str) -> Result<bool, String> {
    match text {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        _ => Err("expected on or off".into()),
    }
}

/// Saves the settings flags given, and says what they are now.
fn settings(services: &AppServices, args: &RoutinesArgs) -> Result<bool, Fail> {
    if args.published_webhooks.is_none()
        && args.webhook_port.is_none()
        && args.queue_capacity.is_none()
    {
        return Ok(false);
    }
    let mut s = services.routines.settings();
    if let Some(on) = args.published_webhooks {
        s.published_webhooks = on;
    }
    if let Some(port) = args.webhook_port {
        s.webhook_port = port;
    }
    if let Some(n) = args.queue_capacity {
        s.queue_capacity = n;
    }
    services
        .routines
        .save_settings(s.clone())
        .map_err(Fail::usage)?;
    eprintln!("{}", settings_line(&s));
    Ok(true)
}

fn settings_line(s: &RoutineSettings) -> String {
    format!(
        "Published webhooks: {}; the runner's port {}, at most {} run(s) queued per routine.",
        if s.published_webhooks { "on" } else { "off" },
        s.webhook_port,
        s.queue_capacity
    )
}

/// `minicoder-cli routines`: Live for every routine (or one, with its
/// History), and the runner.
pub async fn routines(services: &AppServices, args: RoutinesArgs) -> Result<Exit, Fail> {
    let routines = &services.routines;
    let changed = settings(services, &args)?;
    if args.repair {
        let runner = routines.repair().await;
        eprintln!("{}", runner_line(&runner));
    }
    let statuses = match &args.workflow {
        Some(key) => {
            let wf = services.db.load(key).await.map_err(Fail::usage)?;
            vec![routines.status(&wf.id).await?]
        }
        None => routines.statuses().await?,
    };
    if statuses.is_empty() {
        eprintln!("No published routines.");
    }
    for status in &statuses {
        let id = status.workflow_id.clone();
        let name = services.db.call(move |s| s.load(&id)).await?.name;
        println!("{name}");
        for line in live_lines(status) {
            println!("  {line}");
        }
    }
    if let (Some(_), [status]) = (&args.workflow, statuses.as_slice()) {
        let history = routines.history(&status.workflow_id).await?;
        if !history.is_empty() {
            println!("History");
        }
        for run in history {
            let when = chrono::DateTime::from_timestamp_millis(run.run.started_at)
                .map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            let detail = run
                .run
                .trigger
                .as_ref()
                .map(|t| t.detail.as_str())
                .unwrap_or("");
            let rerun = if run.can_rerun {
                "  (rerun: `minicoder-cli rerun <id>`)"
            } else {
                ""
            };
            println!(
                "  {when}  {}  r{}  {:?}  {detail}{rerun}",
                print::short(&run.run.id),
                run.revision,
                run.run.status
            );
            for shown in &run.shown {
                let text = match &shown.value {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                println!("      {}", text.replace('\n', "\n      "));
            }
        }
    }
    if args.workflow.is_none() && !args.repair {
        eprintln!("{}", runner_line(&routines.runner().await));
        if !changed {
            eprintln!("{}", settings_line(&routines.settings()));
        }
    }
    Ok(Exit::Ok)
}

#[derive(Args)]
pub struct RerunArgs {
    /// The interrupted run's id (or its first 8 characters).
    run: String,
}

/// `minicoder-cli rerun`: queue an interrupted run again.
pub async fn rerun(services: &AppServices, args: RerunArgs) -> Result<Exit, Fail> {
    let key = args.run.clone();
    let id = services
        .db
        .call(move |s| {
            let all = s.queue(None)?;
            Ok(all
                .into_iter()
                .map(|q| q.run_id)
                .find(|id| *id == key || (key.len() >= 8 && id.starts_with(&key))))
        })
        .await?
        .ok_or_else(|| {
            Fail::usage(format!(
                "no run `{}` was run by the background runner",
                args.run
            ))
        })?;
    let queued = services.routines.rerun(&id).await.map_err(Fail::usage)?;
    eprintln!(
        "Queued run {} (revision {}) to rerun {}. The runner dispatches it next.",
        print::short(&queued.run_id),
        queued.revision,
        print::short(&id)
    );
    Ok(Exit::Ok)
}

fn live_lines(s: &flow_app::routines::RoutineStatus) -> Vec<String> {
    let at = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms)
            .map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    match (&s.revision, s.paused_at) {
        (None, _) => out.push("Not published".into()),
        (Some(r), None) => out.push(format!(
            "Revision {} (published {})",
            r.number,
            at(r.published_at)
        )),
        (Some(r), Some(p)) => out.push(format!("Revision {}, paused since {}", r.number, at(p))),
    }
    if let Some(r) = &s.revision {
        out.extend(r.bindings.iter().map(binding_line));
    }
    if s.unpublished_edits {
        out.push("The draft has edits that aren't published".into());
    }
    if let Some(next) = s.next_run {
        out.push(format!("Next run {}", at(next)));
    }
    if let Some(due) = s.overdue_since {
        out.push(format!(
            "Overdue since {} (the runner wasn't there)",
            at(due)
        ));
    }
    if let Some(last) = &s.last_run {
        out.push(format!(
            "Last run {} r{}: {:?}",
            at(last.run.started_at),
            last.revision,
            last.run.status
        ));
    }
    for q in &s.queue {
        out.push(format!(
            "{} {} r{}: {}",
            q.state,
            print::short(&q.run_id),
            q.revision,
            q.detail
        ));
    }
    out
}

fn runner_line(r: &flow_app::routines::RunnerStatus) -> String {
    format!(
        "Runner: {}. {}",
        if r.online { "online" } else { "offline" },
        r.agent.detail
    )
}

/// One line per trigger: a schedule's expression, zone and next time; a
/// webhook's URL on the runner's port.
/// One outside read a revision is bound to.
fn binding_line(b: &flow_app::routines::Binding) -> String {
    if b.permission == "read" {
        format!(
            "{}: reads {} {} with connection `{}` (read only)",
            b.label, b.service, b.resource, b.connection
        )
    } else if b.permission == "labels" {
        format!(
            "{}: adds labels you approve to issues in {} {} with connection `{}`",
            b.label, b.service, b.resource, b.connection
        )
    } else {
        format!(
            "{}: asks {} {} via {}, {}",
            b.label, b.service, b.resource, b.connection, b.permission
        )
    }
}

fn triggers(workflow: &flow_core::Workflow, settings: &RoutineSettings) -> Vec<String> {
    let mut out = schedules(workflow);
    for n in workflow
        .nodes
        .iter()
        .filter(|n| n.kind == flow_trigger::WEBHOOK)
    {
        let name = n.label.as_deref().unwrap_or(&n.id);
        let path = flow_trigger::route_path(n.config["path"].as_str().unwrap_or(""), &workflow.id);
        let method = n.config["method"].as_str().unwrap_or("POST").to_uppercase();
        let dedup = n.config["deliveryIdHeader"]
            .as_str()
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(|h| format!(" (retries deduplicated by {h})"))
            .unwrap_or_default();
        out.push(if settings.published_webhooks {
            format!(
                "{name}: {method} {}{dedup}",
                flow_trigger::webhook_url(settings.webhook_port, &path)
            )
        } else {
            format!("{name}: /hooks/{path} (published webhooks are off)")
        });
    }
    out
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
            settings: services.routines.settings_source(),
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
    let settings = services.routines.settings();
    for (published, revision) in &routines {
        eprintln!("{} (revision {})", revision.workflow.name, published.number);
        for line in triggers(&revision.workflow, &settings) {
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
    stopped().await?;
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
            Admitted::NotPublished
            | Admitted::Paused
            | Admitted::Full { .. }
            | Admitted::Duplicate { .. } => {}
        }
    }

    fn delivered(&self, delivery: &Delivery, admitted: &Admitted) {
        let when = Local::now().format("%H:%M:%S");
        let name = self.name(&delivery.workflow_id);
        let what = match admitted {
            Admitted::Queued { run_id, .. } | Admitted::Coalesced { run_id } => {
                format!("saved, queued run {}", print::short(run_id))
            }
            Admitted::Duplicate { run_id, .. } => format!(
                "a retry of delivery {}: answered with run {}",
                delivery.delivery_id.as_deref().unwrap_or("?"),
                print::short(run_id)
            ),
            Admitted::Full { waiting } => format!("refused (429): {waiting} run(s) already queued"),
            Admitted::Paused => "refused (503): paused".into(),
            Admitted::NotPublished => "refused (404): not published".into(),
        };
        eprintln!("{when}  {name}: {} {what}", delivery.detail);
    }

    fn webhooks(&self, port: Option<u16>) {
        match port {
            Some(port) => {
                eprintln!("Serving published webhooks on http://127.0.0.1:{port}/hooks/…")
            }
            None => eprintln!("Stopped serving published webhooks (the setting is off)."),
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

/// Waits for Ctrl-C, or (on Unix) SIGTERM, which `launchctl bootout`
/// sends when the agent is removed.
async fn stopped() -> Result<(), Fail> {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|e| format!("couldn't wait for SIGTERM: {e}"))?;
        tokio::select! {
            r = tokio::signal::ctrl_c() => r.map_err(|e| format!("couldn't wait for Ctrl-C: {e}"))?,
            _ = term.recv() => {}
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .map_err(|e| Fail::from(format!("couldn't wait for Ctrl-C: {e}")))
    }
}
