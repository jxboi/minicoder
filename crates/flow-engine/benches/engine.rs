//! Engine throughput on large DAGs: planning, and whole runs of a long
//! chain, a wide fan-out and a layered grid of Transform nodes (cheap
//! template work, so this measures scheduling and event overhead).
//! `cargo bench -p flow-engine`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use divan::Bencher;
use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::{Engine, RunStatus};
use serde_json::json;

fn main() {
    divan::main();
}

fn node(id: String, kind: &str) -> Node {
    let config = match kind {
        "data.transform" => json!({ "template": "{{ input }}" }),
        _ => json!({}),
    };
    Node {
        id,
        kind: kind.into(),
        label: None,
        position: Position::default(),
        config,
        pinned: None,
    }
}

fn edge(i: usize, source: &str, target: &str) -> Edge {
    Edge {
        id: format!("e{i}"),
        source: source.into(),
        source_port: "out".into(),
        target: target.into(),
        target_port: "in".into(),
    }
}

fn workflow(nodes: Vec<Node>, edges: Vec<Edge>) -> Workflow {
    Workflow {
        id: "bench".into(),
        name: "bench".into(),
        nodes,
        edges,
        frames: Vec::new(),
    }
}

/// start → t1 → t2 → … → tN
fn chain(n: usize) -> Workflow {
    let mut nodes = vec![node("start".into(), "trigger.manual")];
    let mut edges = Vec::new();
    for i in 1..=n {
        nodes.push(node(format!("t{i}"), "data.transform"));
        let prev = if i == 1 {
            "start".into()
        } else {
            format!("t{}", i - 1)
        };
        edges.push(edge(i, &prev, &format!("t{i}")));
    }
    workflow(nodes, edges)
}

/// start → N transforms in parallel.
fn fan(n: usize) -> Workflow {
    let mut nodes = vec![node("start".into(), "trigger.manual")];
    let mut edges = Vec::new();
    for i in 0..n {
        nodes.push(node(format!("t{i}"), "data.transform"));
        edges.push(edge(i, "start", &format!("t{i}")));
    }
    workflow(nodes, edges)
}

/// `layers` × `width` transforms; each node reads one node of the layer
/// before (shifted, so the graph criss-crosses).
fn grid(layers: usize, width: usize) -> Workflow {
    let mut nodes = vec![node("start".into(), "trigger.manual")];
    let mut edges = Vec::new();
    for l in 0..layers {
        for w in 0..width {
            let id = format!("n{l}_{w}");
            nodes.push(node(id.clone(), "data.transform"));
            let src = if l == 0 {
                "start".to_string()
            } else {
                format!("n{}_{}", l - 1, (w * 7 + 3) % width)
            };
            edges.push(edge(edges.len(), &src, &id));
        }
    }
    workflow(nodes, edges)
}

fn shapes() -> [(&'static str, Workflow); 3] {
    [
        ("chain_200", chain(200)),
        ("fan_500", fan(500)),
        ("grid_20x25", grid(20, 25)),
    ]
}

#[divan::bench(args = ["chain_200", "fan_500", "grid_20x25"])]
fn plan(bencher: Bencher, shape: &str) {
    let engine = Engine::builtin();
    let wf = shapes().into_iter().find(|(n, _)| *n == shape).unwrap().1;
    bencher.bench(|| engine.check(divan::black_box(&wf)).unwrap());
}

#[divan::bench(args = ["chain_200", "fan_500", "grid_20x25"], sample_count = 30)]
fn run(bencher: Bencher, shape: &str) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let engine = Engine::builtin();
    let wf = shapes().into_iter().find(|(n, _)| *n == shape).unwrap().1;
    bencher.bench(|| {
        rt.block_on(async {
            let events = Arc::new(AtomicUsize::new(0));
            let count = events.clone();
            let handle = engine
                .start(
                    &wf,
                    json!({ "x": 1 }),
                    Arc::new(move |_| {
                        count.fetch_add(1, Ordering::Relaxed);
                    }),
                )
                .unwrap();
            assert_eq!(handle.wait().await, RunStatus::Succeeded);
            events.load(Ordering::Relaxed)
        })
    });
}
