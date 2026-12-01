//! Runs Manual trigger → HTTP request → Transform → Display on the real
//! engine and prints each event as it arrives:
//!
//! ```sh
//! cargo run -p flow-engine --example demo [url]
//! ```

use std::sync::Arc;

use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::Engine;
use serde_json::json;

fn node(id: &str, kind: &str, config: serde_json::Value) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        label: None,
        position: Position::default(),
        config,
        pinned: None,
    }
}

fn edge(source: &str, target: &str) -> Edge {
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
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://api.github.com/repos/{{ input.repo }}".into());
    let workflow = Workflow {
        id: "demo".into(),
        name: "Demo".into(),
        frames: Vec::new(),
        nodes: vec![
            node(
                "form",
                "trigger.manual",
                json!({ "fields": [{ "name": "repo", "type": "text", "value": "tauri-apps/tauri" }] }),
            ),
            node(
                "fetch",
                "data.http",
                json!({ "method": "GET", "url": url, "timeoutSeconds": 15 }),
            ),
            node(
                "summary",
                "data.transform",
                json!({
                    "template": "{{ nodes.fetch.output.out.body.full_name }} has {{ nodes.fetch.output.out.body.stargazers_count }} stars"
                }),
            ),
            node("show", "output.display", json!({ "title": "Summary" })),
        ],
        edges: vec![
            edge("form", "fetch"),
            edge("fetch", "summary"),
            edge("summary", "show"),
        ],
    };
    let started = std::time::Instant::now();
    let handle = Engine::builtin()
        .start(
            &workflow,
            serde_json::Value::Null,
            Arc::new(move |event| {
                let mut line = serde_json::to_string(&event).unwrap();
                if line.len() > 220 {
                    line.truncate(220);
                    line.push('…');
                }
                println!("{:>6} ms  {line}", started.elapsed().as_millis());
            }),
        )
        .expect("valid workflow");
    handle.wait().await;
}
