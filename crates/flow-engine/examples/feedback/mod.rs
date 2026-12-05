//! The Feedback Router workflow (docs/PHASE-1-WORKFLOWS.md), shared by the
//! `feedback_router` example and the test that runs it offline.

use std::path::Path;
use std::sync::{Arc, Mutex};

use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::{Engine, RunEvent};
use flow_nodes::{FsPolicy, NodeDeps, Notifier, Registry};
use serde_json::{Value, json};

fn node(id: &str, kind: &str, label: &str, (x, y): (f64, f64), config: Value) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        label: Some(label.into()),
        position: Position { x, y },
        config,
        pinned: None,
    }
}

fn edge(source: &str, source_port: &str, target: &str) -> Edge {
    Edge {
        id: format!("{source}.{source_port}-{target}"),
        source: source.into(),
        source_port: source_port.into(),
        target: target.into(),
        target_port: "in".into(),
    }
}

/// Who owns each kind of feedback; the workflow reads it from
/// `feedback/owners.json` in the sandbox folder.
pub const OWNERS: &str = r#"{ "bug": "platform team", "idea": "product team" }"#;

/// Puts `owners.json` where the workflow expects it.
pub fn seed(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder.join("feedback"))?;
    std::fs::write(folder.join("feedback/owners.json"), OWNERS)
}

/// Manual trigger → Read file (owners) → Transform (record) → Switch on
/// kind: bugs are appended to `bugs.jsonl`, ideas to `ideas.md`, anything
/// else raises a desktop notification.
pub fn workflow() -> Workflow {
    Workflow {
        id: "phase1-feedback-router".into(),
        name: "Feedback Router".into(),
        frames: Vec::new(),
        nodes: vec![
            node(
                "start",
                "trigger.manual",
                "Feedback",
                (40.0, 200.0),
                json!({ "fields": [
                    { "name": "kind", "type": "text", "value": "bug" },
                    { "name": "message", "type": "text", "value": "Export crashes on files over 2 GB" },
                    { "name": "from", "type": "text", "value": "sam@example.com" },
                ] }),
            ),
            node(
                "owners",
                "data.read_file",
                "Load owners",
                (320.0, 200.0),
                json!({ "path": "feedback/owners.json", "format": "auto" }),
            ),
            node(
                "record",
                "data.transform",
                "Build record",
                (600.0, 200.0),
                json!({ "template": "{{ { \"kind\": nodes.start.output.out.kind, \"message\": nodes.start.output.out.message, \"from\": nodes.start.output.out.from, \"owner\": input[nodes.start.output.out.kind] | default(\"triage\") } }}" }),
            ),
            node(
                "route",
                "logic.switch",
                "Route by kind",
                (880.0, 200.0),
                json!({ "value": "{{ input.kind }}", "cases": ["bug", "idea"] }),
            ),
            node(
                "bugs",
                "output.write_file",
                "Append to bug log",
                (1160.0, 60.0),
                json!({ "path": "feedback/bugs.jsonl", "append": true, "format": "json" }),
            ),
            node(
                "idea_line",
                "data.transform",
                "Format idea",
                (1160.0, 220.0),
                json!({ "template": "- {{ input.message }} ({{ input.from }}, for the {{ input.owner }})" }),
            ),
            node(
                "ideas",
                "output.write_file",
                "Append to ideas",
                (1440.0, 220.0),
                json!({ "path": "feedback/ideas.md", "append": true, "format": "text" }),
            ),
            node(
                "ping",
                "output.notify",
                "Ask for triage",
                (1160.0, 380.0),
                json!({ "title": "Unrouted feedback ({{ input.kind }})", "body": "{{ input.from }}: {{ input.message }}" }),
            ),
        ],
        edges: vec![
            edge("start", "out", "owners"),
            edge("owners", "out", "record"),
            edge("record", "out", "route"),
            edge("route", "case:bug", "bugs"),
            edge("route", "case:idea", "idea_line"),
            edge("idea_line", "out", "ideas"),
            edge("route", "default", "ping"),
        ],
    }
}

/// Notifications the run asked for, instead of showing them.
#[derive(Default)]
pub struct Collected(pub Mutex<Vec<(String, String)>>);

impl Notifier for Collected {
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        self.0.lock().unwrap().push((title.into(), body.into()));
        Ok(())
    }
}

/// An engine whose file nodes are confined to `folder` and whose
/// notifications go to `notifier`. No AI keys, no network.
pub fn engine(folder: &Path, notifier: Arc<dyn Notifier>) -> Engine {
    let deps = NodeDeps::offline()
        .with_fs(FsPolicy::sandbox(folder))
        .with_notifier(notifier);
    Engine::new(Arc::new(Registry::with_deps(&deps)))
}

/// Runs the workflow once with `input` (the Manual trigger's fields) and
/// returns its events.
pub async fn run(engine: &Engine, input: Value) -> Vec<RunEvent> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let handle = engine
        .start(
            &workflow(),
            input,
            Arc::new(move |e| sink.lock().unwrap().push(e)),
        )
        .unwrap_or_else(|e| panic!("workflow is invalid: {e}"));
    handle.wait().await;
    events.lock().unwrap().clone()
}
