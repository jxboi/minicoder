//! `minicoder-cli run`: one run, through the same runtime the Run button
//! uses, so it lands in the run history like any other.

use std::path::Path;
use std::sync::Arc;

use clap::Args;
use flow_app::AppServices;
use flow_core::Workflow;
use flow_core::run::{RunStatus, Wait, WaitKind};
use flow_engine::RunEvent;
use flow_runtime::{RunRequest, WorkflowSource};
use serde_json::{Map, Value};

use crate::print::{self, Detail};
use crate::{Exit, Fail};

#[derive(Args)]
pub struct RunArgs {
    /// A workflow JSON file, or a saved workflow's id or exact name.
    workflow: String,
    /// The run's input (what the Manual trigger emits): JSON, `@file.json`,
    /// or `-` for stdin.
    #[arg(short, long, value_name = "JSON")]
    input: Option<String>,
    /// Sets one input field; repeatable. The value is parsed as JSON when
    /// it is valid JSON, else kept as text.
    #[arg(short, long = "set", value_name = "KEY=VALUE")]
    set: Vec<String>,
    /// Saves these workflow files first, so Call workflow nodes can find
    /// them by id or name. Repeatable.
    #[arg(long = "with", value_name = "FILE")]
    with: Vec<String>,
    /// Print the result as JSON: status, error, and what each Display
    /// node showed.
    #[arg(long)]
    json: bool,
    /// Print no progress, only the result.
    #[arg(short, long, conflicts_with = "verbose")]
    quiet: bool,
    /// Also print node logs and skipped nodes.
    #[arg(short, long)]
    verbose: bool,
}

pub async fn run(services: &AppServices, args: RunArgs, memory: bool) -> Result<Exit, Fail> {
    for file in &args.with {
        let wf = read_workflow(Path::new(file))?;
        services.db.with(|s| s.import(&wf))?;
    }
    let workflow = resolve(services, &args.workflow).await?;
    let input = input(args.input.as_deref(), &args.set)?;
    let detail = if args.quiet {
        Detail::Quiet
    } else if args.verbose {
        Detail::Verbose
    } else {
        Detail::Normal
    };

    let labels = print::labels(&workflow, &services.catalog());
    let name = workflow.name.clone();
    // A run that pauses (an approval, a webhook wait) can't be answered from
    // here: the sink says so, and the run stops waiting in this process.
    let (paused_tx, mut paused_rx) = tokio::sync::mpsc::unbounded_channel();
    let sink = Arc::new(move |event: RunEvent| {
        if let Some(line) = print::progress(&event, &labels, detail) {
            eprintln!("{line}");
        }
        if let RunEvent::NodeWaiting { node, wait, .. } = &event {
            let _ = paused_tx.send((node.clone(), wait.clone()));
        }
    });
    let runtime = &services.runtime;
    let started = runtime
        .start(RunRequest::new(workflow, input), sink)
        .map_err(|e| Fail::usage(format!("“{name}” can't run:\n  {}", e.0.join("\n  "))))?;
    let run_id = started.run_id.clone();
    if detail != Detail::Quiet {
        eprintln!("Running “{name}” (run {})", print::short(&run_id));
    }

    let wait = started.wait();
    tokio::pin!(wait);
    let mut interrupted = false;
    let record = tokio::select! {
        record = &mut wait => record,
        Some((node, wait)) = paused_rx.recv() => {
            services.mcp.shutdown().await;
            return paused(services, &run_id, &node, &wait, &args, memory);
        }
        _ = tokio::signal::ctrl_c() => {
            interrupted = true;
            eprintln!("Stopping…");
            runtime.cancel(&run_id);
            wait.await
        }
    };
    services.mcp.shutdown().await;
    let record =
        record.ok_or_else(|| Fail::from("the run stopped without finishing".to_string()))?;

    // A failure is reported even with --quiet: the exit code alone says too little.
    if detail != Detail::Quiet || record.status != RunStatus::Succeeded {
        eprintln!("{}", print::summary(&record));
    }
    let shown = flow_runtime::shown(&record);
    if args.json {
        println!("{}", print::result_json(&record, &shown));
    } else if !shown.is_empty() {
        println!("{}", print::shown_text(&shown));
    } else if record.status == RunStatus::Succeeded && detail != Detail::Quiet {
        eprintln!("(no Display node showed anything; --json prints the run's status)");
    }
    Ok(match record.status {
        RunStatus::Succeeded => Exit::Ok,
        RunStatus::Cancelled if interrupted => Exit::Interrupted,
        _ => Exit::Failed,
    })
}

/// The run paused. Its checkpoint is saved, so whatever next opens this
/// database (the desktop app, or `minicoder-cli serve`) picks it up and
/// takes the answer. Exits 3.
fn paused(
    services: &AppServices,
    run_id: &str,
    node: &str,
    wait: &Wait,
    args: &RunArgs,
    memory: bool,
) -> Result<Exit, Fail> {
    let record = services.runtime.history_run(run_id);
    let label = record
        .as_ref()
        .map(|r| print::labels(&r.workflow, &services.catalog()))
        .and_then(|l| l.get(node).cloned())
        .unwrap_or_else(|| node.to_string());
    let what = match wait.kind {
        WaitKind::Approval => "an approval",
        WaitKind::Form => "answers",
        WaitKind::Webhook => "a webhook request",
    };
    eprintln!(
        "paused at “{label}”, waiting for {what} (run {})",
        print::short(run_id)
    );
    if memory {
        eprintln!("--memory keeps nothing, so this run ends here.");
    } else {
        eprintln!(
            "The run is saved. Answer it in the desktop app's Preview, or run \
             `minicoder-cli serve` to pick it up and print its approval link."
        );
    }
    if args.json {
        if let Some(record) = &record {
            let mut result = print::result_json(record, &flow_runtime::shown(record));
            result["waits"] = serde_json::to_value(&record.waits).unwrap_or_default();
            println!("{result}");
        }
    }
    Ok(Exit::Paused)
}

/// A file if one exists at that path (or it ends in `.json`), else a saved
/// workflow by id or name.
pub async fn resolve(services: &AppServices, workflow: &str) -> Result<Workflow, Fail> {
    let path = Path::new(workflow);
    if path.is_file() || workflow.ends_with(".json") {
        return read_workflow(path);
    }
    services.db.load(workflow).await.map_err(Fail::usage)
}

fn read_workflow(path: &Path) -> Result<Workflow, Fail> {
    let bytes = std::fs::read(path)
        .map_err(|e| Fail::usage(format!("couldn't read {}: {e}", path.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| Fail::usage(format!("{} isn't a workflow: {e}", path.display())))
}

/// The run's input from `--input` and `--set`. With neither it's `null`,
/// as from the editor's Run button with an empty form.
fn input(raw: Option<&str>, set: &[String]) -> Result<Value, Fail> {
    let mut input = match raw {
        None => Value::Null,
        Some(raw) => {
            let text = match raw {
                "-" => std::io::read_to_string(std::io::stdin())
                    .map_err(|e| Fail::usage(format!("couldn't read stdin: {e}")))?,
                file if file.starts_with('@') => std::fs::read_to_string(&file[1..])
                    .map_err(|e| Fail::usage(format!("couldn't read {}: {e}", &file[1..])))?,
                json => json.to_string(),
            };
            serde_json::from_str(&text)
                .map_err(|e| Fail::usage(format!("--input isn't valid JSON: {e}")))?
        }
    };
    if set.is_empty() {
        return Ok(input);
    }
    if input.is_null() {
        input = Value::Object(Map::new());
    }
    let Value::Object(fields) = &mut input else {
        return Err(Fail::usage("--set needs --input to be a JSON object"));
    };
    for pair in set {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| Fail::usage(format!("--set {pair}: expected KEY=VALUE")))?;
        let value = serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.into()));
        fields.insert(key.trim().to_string(), value);
    }
    Ok(input)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn set(pairs: &[&str]) -> Vec<String> {
        pairs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn input_defaults_to_null_and_set_builds_an_object() {
        assert_eq!(input(None, &[]).ok(), Some(Value::Null));
        assert_eq!(
            input(None, &set(&["topic=rust", "n=3", "tags=[\"a\"]"])).ok(),
            Some(json!({ "topic": "rust", "n": 3, "tags": ["a"] }))
        );
    }

    #[test]
    fn set_adds_to_input_and_overrides_its_fields() {
        assert_eq!(
            input(Some(r#"{"a":1,"b":2}"#), &set(&["b=x"])).ok(),
            Some(json!({ "a": 1, "b": "x" }))
        );
        assert!(input(Some("[1]"), &set(&["a=1"])).is_err());
        assert!(input(Some("{nope"), &[]).is_err());
        assert!(input(None, &set(&["novalue"])).is_err());
    }
}
