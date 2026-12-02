//! Serves a webhook workflow on the real trigger hub, for trying it with
//! curl: `cargo run -p flow-trigger --example webhook [port]`, then
//! `curl -X POST http://127.0.0.1:8787/hooks/orders -d '{"id": 1, "total": 740}'`.
//! Each finished run is printed with what started it.

use std::sync::Arc;

use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::{Engine, RunRecord};
use flow_trigger::{TriggerHost, TriggerHub, TriggerSettings, WorkflowTriggers};
use serde_json::{Value, json};

struct Print;

impl TriggerHost for Print {
    fn run_finished(&self, r: &RunRecord) {
        let shown = r
            .nodes
            .get("show")
            .and_then(|t| t.outputs.as_ref())
            .map(|o| o["display"]["value"].clone());
        let t = r.trigger.as_ref().map(|t| t.detail.as_str()).unwrap_or("-");
        println!(
            "run {} · {:?} · {t} · {}",
            &r.id[..8],
            r.status,
            shown.unwrap_or(Value::Null)
        );
    }
    fn status_changed(&self, s: &WorkflowTriggers) {
        for t in &s.triggers {
            println!(
                "status: {} {:?} url={:?} fired={}",
                t.name, t.state, t.url, t.fired
            );
        }
    }
}

fn node(id: &str, kind: &str, config: Value) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        label: None,
        position: Position::default(),
        config,
        pinned: None,
    }
}

fn wire(source: &str, target: &str) -> Edge {
    Edge {
        id: format!("{source}-{target}"),
        source: source.into(),
        source_port: "out".into(),
        target: target.into(),
        target_port: "in".into(),
    }
}

#[tokio::main]
async fn main() {
    let port = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(8787);
    let wf = Workflow {
        id: "example".into(),
        name: "Order intake".into(),
        nodes: vec![
            node(
                "hook",
                "trigger.webhook",
                json!({ "path": "orders", "respond": "after run" }),
            ),
            node(
                "shape",
                "data.transform",
                json!({ "template": "Order {{ input.body.id }}: {{ input.body.total }} EUR" }),
            ),
            node("show", "output.display", json!({ "title": "Order" })),
        ],
        edges: vec![wire("hook", "shape"), wire("shape", "show")],
        frames: Vec::new(),
    };
    let hub = TriggerHub::new(
        Engine::builtin(),
        Arc::new(Print),
        TriggerSettings { webhook_port: port },
    );
    hub.enable(wf, &[]).await.expect("enable");
    println!("listening; Ctrl-C to stop");
    tokio::signal::ctrl_c().await.ok();
    hub.shutdown().await;
}
