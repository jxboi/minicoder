use std::sync::{Arc, Mutex};

use flow_core::run::{RunRecord, RunStatus, RunTrigger};
use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::{Engine, RunEvent};
use serde_json::{Value, json};

use super::*;

#[derive(Default)]
struct Memory(Mutex<Vec<RunRecord>>);

impl RunHistory for Memory {
    fn save_run(&self, record: &RunRecord) {
        self.0.lock().unwrap().push(record.clone());
    }
}

fn node(id: &str, kind: &str, config: Value) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        label: None,
        position: Position { x: 0.0, y: 0.0 },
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

fn workflow(delay_seconds: f64) -> Workflow {
    Workflow {
        id: "wf".into(),
        name: "Test".into(),
        nodes: vec![
            node("start", flow_nodes::kinds::MANUAL, json!({})),
            node("wait", "logic.delay", json!({ "seconds": delay_seconds })),
            node(
                "show",
                flow_nodes::kinds::DISPLAY,
                json!({ "title": "Out" }),
            ),
        ],
        edges: vec![edge("start", "wait"), edge("wait", "show")],
        frames: Vec::new(),
    }
}

#[tokio::test]
async fn saves_the_run_before_reporting_it_finished() {
    let history = Arc::new(Memory::default());
    let runtime = Runtime::new(Engine::builtin(), history.clone());
    // What the history held when each RunFinished arrived.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = {
        let (history, seen) = (history.clone(), seen.clone());
        Arc::new(move |event: RunEvent| {
            if matches!(event, RunEvent::RunFinished { .. }) {
                seen.lock().unwrap().push(history.0.lock().unwrap().len());
            }
        })
    };
    let trigger = RunTrigger {
        kind: flow_nodes::kinds::WEBHOOK.into(),
        node: "start".into(),
        detail: "POST /hooks/test".into(),
    };
    let started = runtime
        .start(
            RunRequest::new(workflow(0.0), json!("hi")).triggered_by(trigger.clone()),
            sink,
        )
        .unwrap();
    let id = started.run_id.clone();
    let record = started.wait().await.expect("a record");

    assert_eq!(record.id, id);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(record.trigger, Some(trigger));
    assert_eq!(*seen.lock().unwrap(), vec![1]);
    assert_eq!(history.0.lock().unwrap()[0].id, id);
}

#[tokio::test]
async fn cancels_a_run_by_id_and_forgets_it_when_done() {
    let runtime = Runtime::new(Engine::builtin(), Arc::new(NoHistory));
    let started = runtime
        .start(
            RunRequest::new(workflow(30.0), Value::Null),
            Arc::new(|_| {}),
        )
        .unwrap();
    let id = started.run_id.clone();
    assert_eq!(runtime.active(), vec![id.clone()]);

    assert!(runtime.cancel(&id));
    let record = started.wait().await.expect("a record");
    assert_eq!(record.status, RunStatus::Cancelled);

    // The cleanup task runs right after the engine's task ends.
    for _ in 0..100 {
        if runtime.active().is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(runtime.active().is_empty());
    assert!(!runtime.cancel(&id));
}

#[tokio::test]
async fn an_invalid_workflow_does_not_start() {
    let history = Arc::new(Memory::default());
    let runtime = Runtime::new(Engine::builtin(), history.clone());
    let mut wf = workflow(0.0);
    wf.nodes.clear();
    wf.edges.clear();
    assert!(
        runtime
            .start(RunRequest::new(wf, Value::Null), Arc::new(|_| {}))
            .is_err()
    );
    assert!(runtime.active().is_empty());
    assert!(history.0.lock().unwrap().is_empty());
}
