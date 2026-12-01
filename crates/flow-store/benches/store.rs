//! SQLite store: saving and loading a 500-node workflow, the sidebar list,
//! and run history (saving a run's record, listing 100 runs).
//! `cargo bench -p flow-store`.

use divan::Bencher;
use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::{Recorder, RunEvent, RunStatus};
use flow_store::Store;
use serde_json::json;

fn main() {
    divan::main();
}

fn big(store: &Store, n: usize) -> Workflow {
    let mut wf = store.create("Bench").unwrap();
    for i in 0..n {
        wf.nodes.push(Node {
            id: format!("n{i}"),
            kind: "data.transform".into(),
            label: Some(format!("Step {i}")),
            position: Position {
                x: (i % 25) as f64 * 320.0,
                y: (i / 25) as f64 * 200.0,
            },
            config: json!({ "template": "Hello {{ input.name }} — item {{ input.items[0] }}" }),
            pinned: None,
        });
        if i > 0 {
            wf.edges.push(Edge {
                id: format!("e{i}"),
                source: format!("n{}", i - 1),
                source_port: "out".into(),
                target: format!("n{i}"),
                target_port: "in".into(),
            });
        }
    }
    wf
}

fn temp_store() -> (Store, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("flow-store-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bench.db");
    let _ = std::fs::remove_file(&path);
    (Store::open(&path).unwrap(), dir)
}

#[divan::bench]
fn save_500_nodes(bencher: Bencher) {
    let (store, _dir) = temp_store();
    let wf = big(&store, 500);
    bencher.bench_local(|| store.save(divan::black_box(&wf)).unwrap());
}

#[divan::bench]
fn load_500_nodes(bencher: Bencher) {
    let (store, _dir) = temp_store();
    let wf = big(&store, 500);
    store.save(&wf).unwrap();
    bencher.bench_local(|| store.load(divan::black_box(&wf.id)).unwrap());
}

#[divan::bench]
fn list_50_workflows(bencher: Bencher) {
    let (store, _dir) = temp_store();
    for _ in 0..50 {
        let wf = big(&store, 20);
        store.save(&wf).unwrap();
    }
    bencher.bench_local(|| store.list().unwrap());
}

fn record(wf: &Workflow, id: &str) -> flow_engine::RunRecord {
    let mut rec = Recorder::new(wf.clone(), json!({ "name": "x" }), None);
    rec.apply(&RunEvent::RunStarted {
        run_id: id.into(),
        workflow_id: wf.id.clone(),
        nodes: wf.nodes.iter().map(|n| n.id.clone()).collect(),
    });
    for n in &wf.nodes {
        rec.apply(&RunEvent::NodeOutput {
            node: n.id.clone(),
            iteration: None,
            outputs: serde_json::Map::from_iter([("out".into(), json!("Hello x — item 1"))]),
        });
    }
    rec.apply(&RunEvent::RunFinished {
        run_id: id.into(),
        status: RunStatus::Succeeded,
        duration_ms: 12,
        error: None,
    });
    rec.finish()
}

#[divan::bench]
fn save_run_500_node_trace(bencher: Bencher) {
    let (store, _dir) = temp_store();
    let wf = big(&store, 500);
    let mut i = 0;
    bencher.bench_local(|| {
        i += 1;
        store.save_run(&record(&wf, &format!("r{i}"))).unwrap()
    });
}

#[divan::bench]
fn list_100_runs(bencher: Bencher) {
    let (store, _dir) = temp_store();
    let wf = big(&store, 20);
    for i in 0..100 {
        store.save_run(&record(&wf, &format!("r{i}"))).unwrap();
    }
    bencher.bench_local(|| store.list_runs(&wf.id).unwrap());
}
