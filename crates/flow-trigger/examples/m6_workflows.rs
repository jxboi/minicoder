//! Offline M6 workflow examples. See docs/M6-WORKFLOWS.md for smoke checks.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;

use flow_core::{Edge, Frame, Node, Position, Workflow};
use flow_engine::{Engine, RunRecord};
use flow_store::Store;
use flow_trigger::{TriggerHost, TriggerHub, TriggerSettings, TriggerState, WorkflowTriggers};
use serde_json::{Value, json};

fn node(id: &str, kind: &str, label: &str, x: f64, y: f64, config: Value) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        label: Some(label.into()),
        position: Position { x, y },
        config,
        pinned: None,
    }
}

fn display(id: &str, title: &str, x: f64, y: f64) -> Node {
    node(id, "output.display", title, x, y, json!({ "title": title }))
}

fn edge(source: &str, port: &str, target: &str) -> Edge {
    Edge {
        id: format!("{source}.{port}-{target}"),
        source: source.into(),
        source_port: port.into(),
        target: target.into(),
        target_port: "in".into(),
    }
}

fn shipment_intake() -> Workflow {
    Workflow {
        id: "m6-shipment-intake".into(),
        name: "M6 · Shipment Intake".into(),
        nodes: vec![
            node(
                "hook",
                "trigger.webhook",
                "Shipment request",
                60.0,
                240.0,
                json!({
                    "method": "POST",
                    "path": "m6-shipments",
                    "secret": "m6-demo",
                    "respond": "after run",
                    "testBody": r#"{"id":"SH-42","weightKg":20}"#,
                }),
            ),
            node(
                "validate",
                "logic.code",
                "Validate shipment",
                380.0,
                140.0,
                json!({
                    "script": r#"
if type_of(input.body) != "map" { throw "Expected a JSON shipment"; }
let shipment = input.body;
if type_of(shipment.id) != "string" || shipment.id == "" {
    throw "Shipment id is required";
}
let weight = shipment.weightKg;
if (type_of(weight) != "i64" && type_of(weight) != "f64") || weight <= 0 {
    throw "weightKg must be a positive number";
}
#{ id: shipment.id, weightKg: weight, depot: input.query.depot ?? "preview" }
"#.trim(),
                }),
            ),
            node(
                "threshold",
                "logic.if",
                "20 kg or heavier?",
                720.0,
                260.0,
                json!({ "condition": "{{ input.weightKg >= 20 }}" }),
            ),
            display("review", "Manual handling", 1050.0, 100.0),
            display("standard", "Standard handling", 1380.0, 300.0),
        ],
        edges: vec![
            edge("hook", "out", "validate"),
            edge("validate", "out", "threshold"),
            edge("threshold", "true", "review"),
            edge("threshold", "false", "standard"),
        ],
        frames: vec![
            Frame {
                id: "intake-frame".into(),
                title: "Receive and validate".into(),
                color: "blue".into(),
                position: Position { x: 20.0, y: 60.0 },
                width: 620.0,
                height: 320.0,
            },
            Frame {
                id: "routing-frame".into(),
                title: "Route shipment".into(),
                color: "orange".into(),
                position: Position { x: 680.0, y: 20.0 },
                width: 960.0,
                height: 420.0,
            },
        ],
    }
}

fn shift_brief() -> Workflow {
    Workflow {
        id: "m6-shift-brief".into(),
        name: "M6 · Singapore Shift Brief".into(),
        nodes: vec![
            node(
                "clock",
                "trigger.schedule",
                "Singapore minute tick",
                60.0,
                80.0,
                json!({ "cron": "* * * * *", "timezone": "Asia/Singapore" }),
            ),
            node(
                "brief",
                "data.transform",
                "Format scheduled brief",
                380.0,
                80.0,
                json!({ "template": "Shift pulse at {{ input.time }} ({{ input.timezone }})" }),
            ),
            display("scheduled", "Scheduled shift pulse", 700.0, 80.0),
            node(
                "desk",
                "trigger.manual",
                "Handover form",
                60.0,
                260.0,
                json!({ "fields": [{ "name": "note", "type": "text", "value": "Night shift handed over" }] }),
            ),
            node(
                "handover",
                "data.transform",
                "Format desk handover",
                380.0,
                260.0,
                json!({ "template": "Desk handover: {{ input.note }}" }),
            ),
            display("manual", "Manual handover", 700.0, 260.0),
        ],
        edges: vec![
            edge("clock", "out", "brief"),
            edge("brief", "out", "scheduled"),
            edge("desk", "out", "handover"),
            edge("handover", "out", "manual"),
        ],
        frames: Vec::new(),
    }
}

fn transcript_inbox(folder: &str) -> Workflow {
    Workflow {
        id: "m6-transcript-inbox".into(),
        name: "M6 · Transcript Inbox".into(),
        nodes: vec![
            node(
                "watch",
                "trigger.file_watch",
                "Watch transcript drops",
                60.0,
                80.0,
                json!({
                    "folder": folder,
                    "pattern": "*.vtt",
                    "recursive": true,
                    "onCreate": true,
                    "onModify": false,
                    "onDelete": false,
                    "debounceMs": 1200,
                }),
            ),
            node(
                "batch",
                "data.transform",
                "Summarize arrival batch",
                380.0,
                80.0,
                json!({
                    "template": "New transcripts ({{ input.count }}):{% for file in input.events %}\n- {{ file.name }}{% endfor %}",
                }),
            ),
            display("arrivals", "New transcripts", 700.0, 80.0),
        ],
        edges: vec![
            edge("watch", "out", "batch"),
            edge("batch", "out", "arrivals"),
        ],
        frames: Vec::new(),
    }
}

struct PrintRuns;

impl TriggerHost for PrintRuns {
    fn status_changed(&self, _: &WorkflowTriggers) {}

    fn run_finished(&self, run: &RunRecord) {
        let displays: Vec<_> = run
            .nodes
            .values()
            .filter_map(|trace| trace.outputs.as_ref()?.get("display"))
            .collect();
        println!(
            "{}",
            json!({
                "workflow": run.workflow_id,
                "runId": run.id,
                "status": run.status,
                "error": run.error,
                "trigger": run.trigger,
                "outputs": displays,
            })
        );
    }
}

async fn serve(workflows: Vec<Workflow>) -> Result<(), Box<dyn Error>> {
    let hub = TriggerHub::new(
        Engine::builtin(),
        Arc::new(PrintRuns),
        TriggerSettings { webhook_port: 0 },
    );
    for workflow in workflows {
        let name = workflow.name.clone();
        let status = hub.enable(workflow, &[]).await?;
        for trigger in status.triggers {
            if trigger.state == TriggerState::Error {
                return Err(format!("{name}: {}", trigger.error.unwrap_or_default()).into());
            }
            println!("{name}: {}", serde_json::to_string(&trigger)?);
        }
    }
    println!("All triggers active. Press Ctrl-C to stop.");
    tokio::signal::ctrl_c().await?;
    hub.shutdown().await;
    Ok(())
}

fn install(workflows: Vec<Workflow>, database: &Path) -> Result<(), Box<dyn Error>> {
    let store = Store::open(database)?;
    let existing = store.list()?;
    for mut workflow in workflows {
        if existing.iter().any(|saved| saved.name == workflow.name) {
            println!("Already present: {}", workflow.name);
            continue;
        }
        workflow.id = store.create(&workflow.name)?.id;
        store.save(&workflow)?;
        println!("Installed: {}", workflow.name);
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (folder, database) = match args.as_slice() {
        [mode, folder] if mode == "serve" => (folder, None),
        [mode, folder, database] if mode == "install" => (folder, Some(Path::new(database))),
        _ => return Err("usage: m6_workflows serve <inbox> | install <inbox> <database>".into()),
    };
    let folder = Path::new(folder).canonicalize()?;
    if !folder.is_dir() {
        return Err("inbox must be a directory".into());
    }
    let folder = folder.to_str().ok_or("inbox path must be valid UTF-8")?;
    let workflows = vec![shipment_intake(), shift_brief(), transcript_inbox(folder)];
    match database {
        Some(database) => install(workflows, database),
        None => serve(workflows).await,
    }
}
