use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use flow_core::{Edge, Node, NodeCategory, NodeDescriptor, PortSpec, PortType, Position, Workflow};
use flow_nodes::{NodeContext, NodeError, NodeExecutor, Ports, Registry, RunPolicy};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;

/// A test node: logs when it starts, waits `ms`, then fails if `fail` (or
/// for its first `flaky` attempts), else emits `value` or its input.
struct Step {
    log: Arc<Mutex<Vec<String>>>,
    attempts: Mutex<u64>,
}

#[async_trait]
impl NodeExecutor for Step {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        self.log.lock().unwrap().push(ctx.node_id.clone());
        let attempt = {
            let mut a = self.attempts.lock().unwrap();
            *a += 1;
            *a
        };
        tokio::time::sleep(Duration::from_millis(config["ms"].as_u64().unwrap_or(0))).await;
        if config["fail"].as_bool() == Some(true) {
            return Err(NodeError::new("boom"));
        }
        if attempt <= config["flaky"].as_u64().unwrap_or(0) {
            return Err(NodeError::new(format!("flake {attempt}")));
        }
        let value = config
            .get("value")
            .cloned()
            .or_else(|| inputs.get("in").cloned())
            .unwrap_or(json!(ctx.node_id));
        let mut out = Ports::new();
        out.insert("out".into(), value);
        Ok(out)
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        RunPolicy {
            retry_delay: Duration::from_millis(10),
            ..RunPolicy::from_config(config)
        }
    }
}

fn descriptor(kind: &str, inputs: Vec<PortSpec>, outputs: Vec<PortSpec>) -> NodeDescriptor {
    NodeDescriptor {
        kind: kind.into(),
        label: kind.into(),
        category: NodeCategory::Data,
        description: String::new(),
        icon: "box".into(),
        inputs,
        outputs,
        outputs_from: None,
        inputs_from: None,
        config_schema: json!({ "type": "object", "properties": {} }),
    }
}

struct Harness {
    engine: Engine,
    log: Arc<Mutex<Vec<String>>>,
}

fn harness() -> Harness {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::builtin();
    let any = |id: &str| PortSpec::new(id, id, PortType::Any);
    for (kind, inputs) in [
        ("t.step", vec![any("in")]),
        ("t.join", vec![any("in").multiple()]),
    ] {
        registry.register(
            descriptor(kind, inputs, vec![any("out")]),
            Arc::new(Step {
                log: log.clone(),
                attempts: Mutex::new(0),
            }),
        );
    }
    registry.register(
        descriptor("t.ask", vec![any("in")], vec![any("out")]),
        Arc::new(Ask),
    );
    Harness {
        engine: Engine::new(Arc::new(registry)),
        log,
    }
}

/// A test node that pauses on an approval, then emits the choice. Its
/// timeout comes from the config, like any node's.
struct Ask;

#[async_trait]
impl NodeExecutor for Ask {
    async fn execute(
        &self,
        _inputs: Ports,
        _config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let answer = ctx
            .wait(flow_core::Wait {
                key: ctx.wait_key(None),
                node: String::new(),
                iteration: None,
                kind: flow_core::WaitKind::Approval,
                message: "go?".into(),
                options: vec!["Go".into(), "Stop".into()],
                correlation: None,
                fields: serde_json::Value::Null,
                since: flow_nodes::now_ms(),
                deadline: None,
                mini_app: None,
            })
            .await;
        let mut out = Ports::new();
        out.insert("out".into(), json!(answer.and_then(|a| a.choice)));
        Ok(out)
    }
}

fn go() -> flow_core::Answer {
    flow_core::Answer {
        choice: Some("Go".into()),
        via: "test".into(),
        ..Default::default()
    }
}

/// Waits until `waits` has an open wait and returns its run and key.
async fn opened(waits: &Waits) -> (String, String) {
    loop {
        if let Some((run, w)) = waits.open().into_iter().next() {
            return (run, w.key);
        }
        tokio::task::yield_now().await;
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

fn step(id: &str, config: Value) -> Node {
    node(id, "t.step", config)
}

fn edge(source: &str, source_port: &str, target: &str, target_port: &str) -> Edge {
    Edge {
        id: format!("{source}.{source_port}->{target}.{target_port}"),
        source: source.into(),
        source_port: source_port.into(),
        target: target.into(),
        target_port: target_port.into(),
    }
}

fn wire(source: &str, target: &str) -> Edge {
    edge(source, "out", target, "in")
}

#[test]
fn missing_agent_task_is_reported_before_execution() {
    let engine = Engine::builtin();
    let mut wf = workflow(
        vec![
            node("start", "trigger.manual", json!({})),
            node("agent", "ai.agent", json!({})),
        ],
        vec![],
    );
    assert!(
        engine
            .check(&wf)
            .unwrap_err()
            .to_string()
            .contains("Task port on “Agent”")
    );
    wf.nodes[1].pinned = Some(Ports::from_iter([("out".into(), json!("Mock result"))]));
    assert!(engine.check(&wf).is_ok());
    wf.nodes[1].pinned = None;
    wf.edges.push(wire("start", "agent"));
    assert!(engine.check(&wf).is_ok());
}

fn workflow(nodes: Vec<Node>, edges: Vec<Edge>) -> Workflow {
    Workflow {
        id: "wf".into(),
        name: "test".into(),
        frames: Vec::new(),
        nodes,
        edges,
    }
}

/// Runs to the end and returns every event.
async fn run(engine: &Engine, wf: &Workflow) -> Vec<RunEvent> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = engine
        .start(wf, Value::Null, Arc::new(move |e| drop(tx.send(e))))
        .unwrap();
    handle.wait().await;
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    events
}

fn position(events: &[RunEvent], pred: impl Fn(&RunEvent) -> bool) -> usize {
    events.iter().position(pred).expect("event")
}

fn started(events: &[RunEvent], id: &str) -> usize {
    position(
        events,
        |e| matches!(e, RunEvent::NodeStarted { node, iteration: None, .. } if node == id),
    )
}

fn finished(events: &[RunEvent], id: &str) -> (usize, NodeStatus) {
    let i = position(
        events,
        |e| matches!(e, RunEvent::NodeFinished { node, iteration: None, .. } if node == id),
    );
    let RunEvent::NodeFinished { status, .. } = &events[i] else {
        unreachable!()
    };
    (i, *status)
}

fn outputs(events: &[RunEvent], id: &str) -> Ports {
    events
        .iter()
        .find_map(|e| match e {
            RunEvent::NodeOutput {
                node,
                iteration: None,
                outputs,
            } if node == id => Some(outputs.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no output for {id}"))
}

fn run_finished(events: &[RunEvent]) -> (RunStatus, Option<String>) {
    match events.last() {
        Some(RunEvent::RunFinished { status, error, .. }) => (*status, error.clone()),
        other => panic!("last event is {other:?}"),
    }
}

#[tokio::test]
async fn runs_a_chain_in_order_and_passes_values() {
    let h = harness();
    let wf = workflow(
        vec![
            step("c", json!({})),
            step("b", json!({})),
            step("a", json!({ "value": 41 })),
        ],
        vec![wire("b", "c"), wire("a", "b")],
    );
    let events = run(&h.engine, &wf).await;
    assert!(matches!(&events[0], RunEvent::RunStarted { nodes, .. } if nodes.len() == 3));
    assert_eq!(*h.log.lock().unwrap(), ["a", "b", "c"]);
    assert!(finished(&events, "a").0 < started(&events, "b"));
    assert!(finished(&events, "b").0 < started(&events, "c"));
    assert_eq!(outputs(&events, "c")["out"], json!(41));
    let RunEvent::NodeStarted { inputs, .. } = &events[started(&events, "c")] else {
        unreachable!()
    };
    assert_eq!(inputs["in"], json!(41));
    assert_eq!(run_finished(&events), (RunStatus::Succeeded, None));
}

#[tokio::test(start_paused = true)]
async fn independent_branches_run_concurrently() {
    let h = harness();
    let wf = workflow(
        vec![
            step("src", json!({ "value": 1 })),
            step("left", json!({ "ms": 1000, "value": "L" })),
            step("right", json!({ "ms": 1000, "value": "R" })),
            node("join", "t.join", json!({})),
        ],
        vec![
            wire("src", "left"),
            wire("src", "right"),
            wire("left", "join"),
            wire("right", "join"),
        ],
    );
    let t = tokio::time::Instant::now();
    let events = run(&h.engine, &wf).await;
    // Both branches wait a second; together they took one, not two.
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    assert!(started(&events, "right") < finished(&events, "left").0);
    assert!(started(&events, "left") < finished(&events, "right").0);
    // A multi-edge input collects values in edge order.
    let RunEvent::NodeStarted { inputs, .. } = &events[started(&events, "join")] else {
        unreachable!()
    };
    assert_eq!(inputs["in"], json!(["L", "R"]));
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
}

#[tokio::test]
async fn a_failure_skips_dependents_but_not_other_branches() {
    let h = harness();
    let wf = workflow(
        vec![
            step("a", json!({})),
            step("bad", json!({ "fail": true })),
            step("after_bad", json!({})),
            step("after_that", json!({})),
            step("other", json!({})),
        ],
        vec![
            wire("a", "bad"),
            wire("bad", "after_bad"),
            wire("after_bad", "after_that"),
            wire("a", "other"),
        ],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(finished(&events, "bad").1, NodeStatus::Failed);
    assert_eq!(finished(&events, "after_bad").1, NodeStatus::Skipped);
    assert_eq!(finished(&events, "after_that").1, NodeStatus::Skipped);
    assert_eq!(finished(&events, "other").1, NodeStatus::Done);
    assert!(!h.log.lock().unwrap().contains(&"after_bad".to_string()));
    assert!(events.iter().any(|e| matches!(e,
        RunEvent::NodeError { node, message, will_retry: false, .. } if node == "bad" && message == "boom")));
    assert_eq!(
        run_finished(&events),
        (RunStatus::Failed, Some("t.step: boom".into()))
    );
}

#[tokio::test]
async fn cancelling_stops_running_nodes_and_starts_nothing_new() {
    let h = harness();
    let wf = workflow(
        vec![
            step("a", json!({})),
            step("slow", json!({ "ms": 60_000 })),
            step("never", json!({})),
        ],
        vec![wire("a", "slow"), wire("slow", "never")],
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = h
        .engine
        .start(&wf, Value::Null, Arc::new(move |e| drop(tx.send(e))))
        .unwrap();
    let mut events = Vec::new();
    while let Some(e) = rx.recv().await {
        let slow_started = matches!(&e, RunEvent::NodeStarted { node, .. } if node == "slow");
        events.push(e);
        if slow_started {
            break;
        }
    }
    handle.cancel();
    let status = tokio::time::timeout(Duration::from_secs(5), handle.wait())
        .await
        .expect("cancel is prompt");
    assert_eq!(status, RunStatus::Cancelled);
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    assert_eq!(finished(&events, "slow").1, NodeStatus::Cancelled);
    assert!(!events.iter().any(|e| e.node() == Some("never")));
    assert_eq!(run_finished(&events).0, RunStatus::Cancelled);
}

#[tokio::test(start_paused = true)]
async fn timeouts_fail_a_node_after_its_retries() {
    let h = harness();
    let wf = workflow(
        vec![step(
            "slow",
            json!({ "ms": 10_000, "timeoutSeconds": 1, "retries": 1 }),
        )],
        vec![],
    );
    let events = run(&h.engine, &wf).await;
    let errors: Vec<(u32, bool, String)> = events
        .iter()
        .filter_map(|e| match e {
            RunEvent::NodeError {
                attempt,
                will_retry,
                message,
                ..
            } => Some((*attempt, *will_retry, message.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        errors,
        [
            (1, true, "timed out after 1s".to_string()),
            (2, false, "timed out after 1s".to_string())
        ]
    );
    assert_eq!(finished(&events, "slow").1, NodeStatus::Failed);
    assert_eq!(run_finished(&events).0, RunStatus::Failed);
}

#[tokio::test]
async fn retries_recover_flaky_nodes() {
    let h = harness();
    let wf = workflow(
        vec![step("flaky", json!({ "flaky": 2, "retries": 3 }))],
        vec![],
    );
    let events = run(&h.engine, &wf).await;
    let retried = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                RunEvent::NodeError {
                    will_retry: true,
                    ..
                }
            )
        })
        .count();
    assert_eq!(retried, 2);
    assert_eq!(finished(&events, "flaky").1, NodeStatus::Done);
    assert_eq!(h.log.lock().unwrap().len(), 3);
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
}

#[tokio::test]
async fn if_skips_the_branch_not_taken() {
    let h = harness();
    let wf = workflow(
        vec![
            step("src", json!({ "value": { "status": 404 } })),
            node(
                "check",
                "logic.if",
                json!({ "condition": "{{ input.status == 200 }}" }),
            ),
            step("yes", json!({})),
            step("no", json!({})),
            step("after_no", json!({})),
        ],
        vec![
            wire("src", "check"),
            edge("check", "true", "yes", "in"),
            edge("check", "false", "no", "in"),
            wire("no", "after_no"),
        ],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(finished(&events, "yes").1, NodeStatus::Skipped);
    assert_eq!(finished(&events, "no").1, NodeStatus::Done);
    assert_eq!(
        outputs(&events, "after_no")["out"],
        json!({ "status": 404 })
    );
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
}

#[tokio::test]
async fn switch_runs_only_the_matching_case() {
    let h = harness();
    let wf = |kind: &str| {
        workflow(
            vec![
                step("src", json!({ "value": { "kind": kind } })),
                node(
                    "route",
                    "logic.switch",
                    json!({ "value": "{{ input.kind }}", "cases": ["bug", "idea"] }),
                ),
                step("bug", json!({})),
                step("idea", json!({})),
                step("other", json!({})),
            ],
            vec![
                wire("src", "route"),
                edge("route", "case:bug", "bug", "in"),
                edge("route", "case:idea", "idea", "in"),
                edge("route", "default", "other", "in"),
            ],
        )
    };
    let events = run(&h.engine, &wf("idea")).await;
    assert_eq!(finished(&events, "bug").1, NodeStatus::Skipped);
    assert_eq!(finished(&events, "idea").1, NodeStatus::Done);
    assert_eq!(finished(&events, "other").1, NodeStatus::Skipped);
    let events = run(&h.engine, &wf("chat")).await;
    assert_eq!(finished(&events, "other").1, NodeStatus::Done);
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);

    // A wire from a case that's no longer configured is caught up front.
    let mut stale = wf("bug");
    stale.edges[1].source_port = "case:question".into();
    let err = h.engine.check(&stale).unwrap_err();
    assert!(err.0[0].contains("case:question"), "{err}");
}

#[tokio::test]
async fn loops_run_their_branch_per_item_and_collect_results() {
    let h = harness();
    let wf = workflow(
        vec![
            step("src", json!({ "value": [1, 2, 3] })),
            node("each", "logic.loop", json!({ "concurrency": 2 })),
            node(
                "times",
                "data.transform",
                json!({ "template": "{{ item * 10 + index }}" }),
            ),
            node(
                "label",
                "data.transform",
                json!({ "template": "#{{ input }}" }),
            ),
            step("after", json!({})),
        ],
        vec![
            wire("src", "each"),
            edge("each", "item", "times", "in"),
            wire("times", "label"),
            edge("each", "done", "after", "in"),
        ],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(
        outputs(&events, "each")["done"],
        json!(["#10", "#21", "#32"])
    );
    assert_eq!(outputs(&events, "times")["out"], json!([10, 21, 32]));
    assert_eq!(
        outputs(&events, "after")["out"],
        json!(["#10", "#21", "#32"])
    );
    let per_item = events
        .iter()
        .filter(|e| matches!(e, RunEvent::NodeFinished { node, iteration: Some(_), .. } if node == "label"))
        .count();
    assert_eq!(per_item, 3);
    assert!(matches!(
        &events[finished(&events, "label").0],
        RunEvent::NodeFinished {
            iterations: Some(3),
            status: NodeStatus::Done,
            ..
        }
    ));
    // The loop finishes after its branch.
    assert!(finished(&events, "label").0 < finished(&events, "each").0);
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
}

#[tokio::test]
async fn a_failing_item_fails_the_loop() {
    let h = harness();
    let wf = workflow(
        vec![
            step("src", json!({ "value": [1, 0] })),
            node("each", "logic.loop", json!({})),
            node(
                "check",
                "logic.code",
                json!({ "script": "if input == 0 { throw \"zero\" } input" }),
            ),
            step("after", json!({})),
        ],
        vec![
            wire("src", "each"),
            edge("each", "item", "check", "in"),
            edge("each", "done", "after", "in"),
        ],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(finished(&events, "check").1, NodeStatus::Failed);
    assert_eq!(finished(&events, "each").1, NodeStatus::Failed);
    assert_eq!(finished(&events, "after").1, NodeStatus::Skipped);
    let (status, error) = run_finished(&events);
    assert_eq!(status, RunStatus::Failed);
    assert!(error.unwrap().contains("item 2 failed"));
}

#[tokio::test]
async fn an_error_output_catches_a_failure_and_the_run_goes_on() {
    let h = harness();
    let wf = workflow(
        vec![
            step("src", json!({ "value": "payload" })),
            step("flaky", json!({ "fail": true, "onError": true })),
            step("next", json!({})),
            step("handle", json!({})),
        ],
        vec![
            wire("src", "flaky"),
            wire("flaky", "next"),
            edge("flaky", "error", "handle", "in"),
        ],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(run_finished(&events), (RunStatus::Succeeded, None));
    assert_eq!(
        outputs(&events, "flaky")["error"],
        json!({ "error": "boom", "input": "payload" })
    );
    assert_eq!(finished(&events, "flaky").1, NodeStatus::Done);
    assert_eq!(finished(&events, "next").1, NodeStatus::Skipped);
    assert_eq!(
        outputs(&events, "handle")["out"],
        json!({ "error": "boom", "input": "payload" })
    );

    // The Recorder keeps the error and why the node still counts as done.
    let mut recorder = Recorder::new(wf.clone(), Value::Null, None);
    for e in &events {
        recorder.apply(e);
    }
    let trace = &recorder.record().nodes["flaky"];
    assert_eq!(trace.error.as_deref(), Some("boom"));
    assert_eq!(
        trace.reason.as_deref(),
        Some("failed; sent to its error output")
    );

    // Without the flag there's no error output to connect.
    let mut off = wf.clone();
    off.nodes[1].config = json!({ "fail": true });
    let err = h
        .engine
        .start(&off, Value::Null, Arc::new(|_| {}))
        .err()
        .unwrap();
    assert!(err.to_string().contains("missing port `error`"), "{err}");
}

#[tokio::test]
async fn a_successful_node_with_an_error_output_skips_the_error_branch() {
    let h = harness();
    let wf = workflow(
        vec![
            step("ok", json!({ "value": 1, "onError": true })),
            step("next", json!({})),
            step("handle", json!({})),
        ],
        vec![wire("ok", "next"), edge("ok", "error", "handle", "in")],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(outputs(&events, "next")["out"], json!(1));
    assert_eq!(finished(&events, "handle").1, NodeStatus::Skipped);
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
}

fn checking_loop(loop_config: Value) -> Workflow {
    workflow(
        vec![
            step("src", json!({ "value": [1, 0, 3, 4, 5] })),
            node("each", "logic.loop", loop_config),
            node(
                "check",
                "logic.code",
                json!({ "script": "if input == 0 || input == [3, 4] { throw \"zero\" } input" }),
            ),
            step("after", json!({})),
        ],
        vec![
            wire("src", "each"),
            edge("each", "item", "check", "in"),
            edge("each", "done", "after", "in"),
        ],
    )
}

#[tokio::test]
async fn loops_can_continue_past_failed_items() {
    let h = harness();
    let wf = checking_loop(json!({ "continueOnError": true }));
    let events = run(&h.engine, &wf).await;
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
    let done = outputs(&events, "each")["done"].clone();
    assert_eq!(done[0], json!(1));
    assert_eq!(done[1]["item"], json!(0));
    assert!(
        done[1]["error"].as_str().unwrap().contains("zero"),
        "{done}"
    );
    assert_eq!(
        done.as_array().unwrap()[2..],
        [json!(3), json!(4), json!(5)]
    );
    assert!(matches!(
        &events[finished(&events, "check").0],
        RunEvent::NodeFinished { status: NodeStatus::Done, reason: Some(r), .. } if r == "failed for 1 of 5 items"
    ));
    assert_eq!(finished(&events, "after").1, NodeStatus::Done);
}

#[tokio::test]
async fn loops_run_batches_and_can_flatten_or_pass_items_through() {
    let h = harness();
    // Batches of two: [1, 2], [3, 4], [5]; the branch sees each list.
    let wf = workflow(
        vec![
            step("src", json!({ "value": [1, 2, 3, 4, 5] })),
            node(
                "each",
                "logic.loop",
                json!({ "batchSize": 2, "collect": "flattened results" }),
            ),
            node(
                "double",
                "logic.code",
                json!({ "script": "input.map(|x| x * 2)" }),
            ),
        ],
        vec![wire("src", "each"), edge("each", "item", "double", "in")],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(
        outputs(&events, "double")["out"],
        json!([[2, 4], [6, 8], [10]])
    );
    assert_eq!(outputs(&events, "each")["done"], json!([2, 4, 6, 8, 10]));

    let mut items = wf.clone();
    items.nodes[1].config = json!({ "batchSize": 2, "collect": "the input items" });
    let events = run(&h.engine, &items).await;
    assert_eq!(outputs(&events, "each")["done"], json!([1, 2, 3, 4, 5]));

    // A failing batch names the batch.
    let wf = checking_loop(json!({ "batchSize": 2 }));
    let events = run(&h.engine, &wf).await;
    let (status, error) = run_finished(&events);
    assert_eq!(status, RunStatus::Failed);
    assert!(error.unwrap().contains("batch 2 failed"));
}

#[tokio::test]
async fn a_loop_with_an_error_output_routes_its_failure() {
    let h = harness();
    let mut wf = checking_loop(json!({ "onError": true }));
    wf.nodes.push(step("handle", json!({})));
    wf.edges.push(edge("each", "error", "handle", "in"));
    let events = run(&h.engine, &wf).await;
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
    let caught = outputs(&events, "handle")["out"].clone();
    assert!(
        caught["error"]
            .as_str()
            .unwrap()
            .starts_with("item 2 failed"),
        "{caught}"
    );
    assert_eq!(caught["input"], json!([1, 0, 3, 4, 5]));
    assert_eq!(finished(&events, "after").1, NodeStatus::Skipped);
}

#[tokio::test]
async fn transform_reads_any_finished_node_by_id() {
    let h = harness();
    let wf = workflow(
        vec![
            node(
                "form",
                "trigger.manual",
                json!({ "fields": [{ "name": "who", "type": "text", "value": "Ada" }] }),
            ),
            step(
                "fetch",
                json!({ "value": { "body": { "greeting": "hello" } } }),
            ),
            node(
                "say",
                "data.transform",
                json!({ "template": "{{ nodes.fetch.output.out.body.greeting }}, {{ nodes.form.output.out.who }}" }),
            ),
            node("show", "output.display", json!({ "title": "Says" })),
        ],
        vec![
            wire("form", "fetch"),
            wire("fetch", "say"),
            wire("say", "show"),
        ],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(outputs(&events, "say")["out"], json!("hello, Ada"));
    assert_eq!(
        outputs(&events, "show")["display"]["value"],
        json!("hello, Ada")
    );
}

#[tokio::test]
async fn merge_first_to_finish_starts_early() {
    let h = harness();
    let wf = workflow(
        vec![
            step("fast", json!({ "value": "fast" })),
            step("slow", json!({ "ms": 300, "value": "slow" })),
            node("m", "logic.merge", json!({ "mode": "first to finish" })),
        ],
        vec![wire("fast", "m"), wire("slow", "m")],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(outputs(&events, "m")["out"], json!(["fast"]));
    assert!(finished(&events, "m").0 < finished(&events, "slow").0);
}

#[test]
fn rejects_invalid_workflows_before_running() {
    let h = harness();
    let mut cyclic = workflow(
        vec![step("a", json!({})), step("b", json!({}))],
        vec![wire("a", "b"), wire("b", "a")],
    );
    cyclic.nodes[1].label = Some("Fetch".into());
    let err = h.engine.check(&cyclic).unwrap_err();
    assert_eq!(err.0, ["these nodes form a cycle: “t.step”, “Fetch”"]);

    let mut registry = Registry::builtin();
    registry.register_planned(descriptor("t.later", vec![], vec![]));
    let later = workflow(vec![node("p", "t.later", json!({}))], vec![]);
    let err = Engine::new(Arc::new(registry)).check(&later).unwrap_err();
    assert!(err.0[0].contains("can't run yet"), "{err}");

    assert_eq!(
        h.engine.check(&workflow(vec![], vec![])).unwrap_err().0,
        ["add a node first"]
    );

    let tangled = workflow(
        vec![
            step("src", json!({})),
            node("each", "logic.loop", json!({})),
            node("x", "t.join", json!({})),
        ],
        vec![
            wire("src", "each"),
            edge("each", "item", "x", "in"),
            edge("each", "done", "x", "in"),
        ],
    );
    let err = h.engine.check(&tangled).unwrap_err();
    assert!(
        err.0.iter().any(|m| m.contains("also after it is done")),
        "{err}"
    );
}

fn ai_engine(
    model: flow_nodes::flow_ai::testing::Scripted,
) -> (Engine, Arc<flow_nodes::flow_ai::testing::Scripted>) {
    let model = Arc::new(model);
    let ai = Arc::new(flow_nodes::flow_ai::Ai::with_provider(model.clone()));
    (Engine::new(Arc::new(Registry::builtin_with(ai))), model)
}

#[tokio::test]
async fn prompt_tokens_stream_as_run_events() {
    let (engine, _) =
        ai_engine(flow_nodes::flow_ai::testing::Scripted::new().text("Hello there friend"));
    let wf = workflow(
        vec![
            node("p", "ai.prompt", json!({ "prompt": "hi" })),
            node("d", "output.display", json!({})),
        ],
        vec![wire("p", "d")],
    );
    let events = run(&engine, &wf).await;
    let tokens: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            RunEvent::NodeToken { node, text, .. } if node == "p" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tokens, vec!["Hello ", "there ", "friend"]);
    let first_token = position(&events, |e| matches!(e, RunEvent::NodeToken { .. }));
    assert!(started(&events, "p") < first_token && first_token < finished(&events, "p").0);
    assert_eq!(outputs(&events, "p")["out"], "Hello there friend");
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
}

#[tokio::test]
async fn agents_call_the_nodes_on_their_tools_port() {
    use flow_nodes::flow_ai::testing::Scripted;
    let (engine, model) = ai_engine(
        Scripted::new()
            .tool_call(
                "c1",
                "weather_lookup",
                json!({ "input": { "city": "Oslo" } }),
            )
            .text("Oslo: sunny."),
    );
    let mut tool = node(
        "w",
        "data.transform",
        json!({ "template": "{{ input.city }} is sunny" }),
    );
    tool.label = Some("Weather lookup".into());
    let wf = workflow(
        vec![
            node("task", "data.set", json!({ "value": "weather in Oslo?" })),
            node("agent", "ai.agent", json!({})),
            tool,
            node("d", "output.display", json!({})),
        ],
        vec![
            wire("task", "agent"),
            edge("agent", "tools", "w", "in"),
            wire("agent", "d"),
        ],
    );
    let events = run(&engine, &wf).await;
    assert_eq!(run_finished(&events), (RunStatus::Succeeded, None));
    // The tool ran inside the agent's run, as a node of its own.
    let (agent_done, _) = finished(&events, "agent");
    assert!(started(&events, "agent") < started(&events, "w"));
    let (tool_done, status) = finished(&events, "w");
    assert_eq!(status, NodeStatus::Done);
    assert!(tool_done < agent_done);
    assert_eq!(outputs(&events, "w")["out"], "Oslo is sunny");
    assert_eq!(outputs(&events, "agent")["out"], "Oslo: sunny.");

    let requests = model.requests();
    let spec = &requests[0].tools[0];
    assert_eq!(spec.name, "weather_lookup");
    assert!(
        spec.description.contains("{{ input.city }} is sunny"),
        "{}",
        spec.description
    );
    assert_eq!(
        requests[1].messages[2].parts[0],
        flow_nodes::flow_ai::Part::ToolResult {
            id: "c1".into(),
            content: "Oslo is sunny".into(),
            is_error: false
        }
    );
}

#[test]
fn tool_nodes_cannot_have_other_connections() {
    let engine = Engine::builtin();
    let wf = workflow(
        vec![
            node("agent", "ai.agent", json!({})),
            node("t", "data.transform", json!({})),
            node("after", "data.transform", json!({})),
        ],
        vec![edge("agent", "tools", "t", "in"), wire("t", "after")],
    );
    let err = engine.check(&wf).unwrap_err();
    assert!(
        err.0
            .iter()
            .any(|e| e.contains("remove its outgoing connections")),
        "{err:?}"
    );
}

#[tokio::test]
async fn feedback_is_logged_and_only_the_urgent_report_notifies() {
    use flow_nodes::flow_ai::{Ai, testing::Scripted};
    use flow_nodes::{FsPolicy, NodeDeps, Notifier};

    struct Alerts(Arc<Mutex<Vec<(String, String)>>>);
    impl Notifier for Alerts {
        fn notify(&self, title: &str, body: &str) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .push((title.to_owned(), body.to_owned()));
            Ok(())
        }
    }

    let provider = Arc::new(
        Scripted::new()
            .text(r#"{"label":"normal"}"#)
            .text(r#"{"label":"urgent"}"#)
            .text(r#"{"label":"unrecognized"}"#),
    );
    let alerts = Arc::new(Mutex::new(Vec::new()));
    let folder = tempfile::tempdir().unwrap();
    let mut deps = NodeDeps::new(Arc::new(Ai::with_provider(provider.clone())));
    deps.fs = FsPolicy::sandbox(folder.path());
    deps.notifier = Arc::new(Alerts(alerts.clone()));
    let engine = Engine::new(Arc::new(Registry::with_deps(&deps)));
    let file = folder.path().join("records").join("feedback.txt");
    let mut wf = workflow(
        vec![
            node("message", "data.set", json!({})),
            node(
                "save",
                "output.write_file",
                json!({"path": file,"append": true}),
            ),
            node(
                "classify",
                "ai.classify",
                json!({"labels": ["urgent","normal"]}),
            ),
            node(
                "urgent",
                "logic.if",
                json!({"condition": "{{ input == 'urgent' }}"}),
            ),
            node(
                "alert",
                "output.notify",
                json!({
                    "title": "Urgent customer feedback",
                    "body": "{{ nodes.message.output.out }}",
                }),
            ),
        ],
        vec![
            wire("message", "save"),
            wire("message", "classify"),
            wire("classify", "urgent"),
            edge("urgent", "true", "alert", "in"),
        ],
    );
    let normal = "It would be nice if exports included a date.";
    let urgent = "Urgent! All our saved projects disappeared and nobody can log in.";
    let no_label = "This still needs to be saved.";
    for (message, outcome, notification) in [
        (normal, RunStatus::Succeeded, NodeStatus::Skipped),
        (urgent, RunStatus::Succeeded, NodeStatus::Done),
        (no_label, RunStatus::Failed, NodeStatus::Skipped),
    ] {
        wf.nodes[0].config["value"] = json!(message);
        let events = run(&engine, &wf).await;
        assert_eq!(run_finished(&events).0, outcome);
        assert_eq!(finished(&events, "save").1, NodeStatus::Done);
        assert_eq!(finished(&events, "alert").1, notification);
    }
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        format!("{normal}\n{urgent}\n{no_label}\n")
    );
    assert_eq!(
        *alerts.lock().unwrap(),
        [("Urgent customer feedback".into(), urgent.into())]
    );
    assert_eq!(provider.requests()[1].messages[0].text(), urgent);
}

/// Runs with options to the end and returns every event.
async fn run_with(engine: &Engine, wf: &Workflow, options: RunOptions) -> Vec<RunEvent> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = engine
        .start_with(
            wf,
            Value::Null,
            options,
            Arc::new(move |e| drop(tx.send(e))),
        )
        .unwrap();
    handle.wait().await;
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    events
}

fn origin(events: &[RunEvent], id: &str) -> Option<Origin> {
    events.iter().find_map(|e| match e {
        RunEvent::NodeFinished {
            node,
            iteration: None,
            origin,
            ..
        } if node == id => Some(*origin),
        _ => None,
    })?
}

fn ports(value: Value) -> Ports {
    value.as_object().unwrap().clone()
}

#[tokio::test]
async fn pinned_nodes_emit_their_mock_outputs_without_executing() {
    let h = harness();
    let mut fetch = step("fetch", json!({ "fail": true }));
    fetch.pinned = Some(ports(json!({ "out": { "mock": true } })));
    let wf = workflow(
        vec![
            step("a", json!({ "value": 1 })),
            fetch,
            step("show", json!({})),
        ],
        vec![wire("a", "fetch"), wire("fetch", "show")],
    );
    let events = run(&h.engine, &wf).await;
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
    // It was handed its input, but its (failing) executor never ran.
    assert!(!h.log.lock().unwrap().contains(&"fetch".to_string()));
    assert!(matches!(
        &events[started(&events, "fetch")],
        RunEvent::NodeStarted { inputs, .. } if inputs["in"] == json!(1)
    ));
    assert_eq!(origin(&events, "fetch"), Some(Origin::Pinned));
    assert_eq!(origin(&events, "a"), None);
    assert_eq!(outputs(&events, "show")["out"], json!({ "mock": true }));
}

#[tokio::test]
async fn a_rerun_executes_only_the_node_and_its_downstream() {
    let h = harness();
    // a → b → c, and a → side (not downstream of b).
    let wf = workflow(
        vec![
            step("a", json!({ "value": "fresh" })),
            step("b", json!({})),
            step("c", json!({})),
            step("side", json!({})),
        ],
        vec![wire("a", "b"), wire("b", "c"), wire("a", "side")],
    );
    let reuse = HashMap::from([
        ("a".to_string(), ports(json!({ "out": "from last run" }))),
        ("side".to_string(), ports(json!({ "out": "old side" }))),
    ]);
    let events = run_with(
        &h.engine,
        &wf,
        RunOptions {
            from: Some("b".into()),
            reuse,
            trigger: None,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
    assert_eq!(*h.log.lock().unwrap(), ["b", "c"]);
    assert_eq!(origin(&events, "a"), Some(Origin::Reused));
    assert_eq!(origin(&events, "side"), Some(Origin::Reused));
    assert_eq!(outputs(&events, "side")["out"], json!("old side"));
    // b got a's reused output, not a fresh one.
    assert_eq!(outputs(&events, "c")["out"], json!("from last run"));
    // Reused nodes settle before anything runs.
    assert!(finished(&events, "a").0 < started(&events, "b"));
}

#[tokio::test]
async fn a_rerun_skips_nodes_the_last_run_has_no_outputs_for() {
    let h = harness();
    let wf = workflow(
        vec![step("a", json!({})), step("b", json!({}))],
        vec![wire("a", "b")],
    );
    let events = run_with(
        &h.engine,
        &wf,
        RunOptions {
            from: Some("b".into()),
            reuse: HashMap::new(),
            trigger: None,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(finished(&events, "a").1, NodeStatus::Skipped);
    assert_eq!(finished(&events, "b").1, NodeStatus::Skipped);
    assert!(h.log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reruns_reject_nodes_inside_a_loop_and_unknown_ids() {
    let h = harness();
    let wf = workflow(
        vec![
            step("src", json!({ "value": [1, 2] })),
            node("each", "logic.loop", json!({})),
            step("inner", json!({})),
            step("after", json!({})),
        ],
        vec![
            wire("src", "each"),
            edge("each", "item", "inner", "in"),
            edge("each", "done", "after", "in"),
        ],
    );
    let start = |from: &str| {
        h.engine
            .start_with(
                &wf,
                Value::Null,
                RunOptions {
                    from: Some(from.into()),
                    reuse: HashMap::new(),
                    trigger: None,
                    ..Default::default()
                },
                Arc::new(|_| {}),
            )
            .err()
            .map(|e| e.to_string())
    };
    assert!(start("inner").unwrap().contains("re-run from the loop"));
    assert!(start("ghost").unwrap().contains("no node `ghost`"));

    // From the loop itself: it and its branch run again.
    let reuse = HashMap::from([("src".to_string(), ports(json!({ "out": [7] })))]);
    let events = run_with(
        &h.engine,
        &wf,
        RunOptions {
            from: Some("each".into()),
            reuse,
            trigger: None,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(outputs(&events, "after")["out"], json!([7]));
    assert_eq!(*h.log.lock().unwrap(), ["inner", "after"]);
}

#[tokio::test]
async fn the_recorder_builds_a_trace_from_events() {
    let h = harness();
    let mut wf = workflow(
        vec![
            step("a", json!({ "value": [1, 2] })),
            node("each", "logic.loop", json!({})),
            step("inner", json!({})),
            step("bad", json!({ "fail": true })),
        ],
        vec![
            wire("a", "each"),
            edge("each", "item", "inner", "in"),
            edge("each", "done", "bad", "in"),
        ],
    );
    wf.nodes[0].label = Some("Source".into());
    let events = run(&h.engine, &wf).await;
    let mut recorder = Recorder::new(wf.clone(), json!({ "topic": "x" }), None);
    for e in &events {
        recorder.apply(e);
    }
    // Usage can come from any node; sum per node.
    for (i, o) in [(10, 2), (5, 1)] {
        recorder.apply(&RunEvent::NodeUsage {
            node: "inner".into(),
            iteration: Some(0),
            model: "m".into(),
            input_tokens: i,
            output_tokens: o,
        });
    }
    let record = recorder.finish();
    assert_eq!(record.status, RunStatus::Failed);
    assert_eq!(record.input, json!({ "topic": "x" }));
    assert_eq!(record.workflow, wf);
    assert!(record.error.as_deref().unwrap().contains("boom"));
    assert_eq!(record.nodes.len(), 4);
    let inner = &record.nodes["inner"];
    assert_eq!(inner.status, NodeStatus::Done);
    assert_eq!(inner.iterations, Some(2));
    assert_eq!(inner.outputs.as_ref().unwrap()["out"], json!([1, 2]));
    let usage = inner.usage.as_ref().unwrap();
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.calls),
        (15, 3, 2)
    );
    assert_eq!(record.total_tokens(), 18);
    let bad = &record.nodes["bad"];
    assert_eq!(bad.status, NodeStatus::Failed);
    assert_eq!(bad.error.as_deref(), Some("boom"));
    assert_eq!(bad.inputs.as_ref().unwrap()["in"], json!([1, 2]));
    assert!(record.nodes["a"].started_ms.is_some());
    assert_eq!(record.summary().tokens, 18);

    // A record survives a JSON round trip (that's how the store keeps it).
    let back: RunRecord = serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
    assert_eq!(back, record);
}

#[tokio::test]
async fn a_rerun_that_reaches_into_a_loop_branch_reruns_the_loop() {
    let h = harness();
    // `x` feeds the loop's branch from outside. Re-running from `x` must run
    // `j` inside its loop (once per item), never on its own.
    let wf = workflow(
        vec![
            step("src", json!({ "value": [1, 2] })),
            node("each", "logic.loop", json!({})),
            step("x", json!({ "value": "x" })),
            node("j", "t.join", json!({})),
        ],
        vec![
            wire("src", "each"),
            edge("each", "item", "j", "in"),
            wire("x", "j"),
        ],
    );
    let reuse = HashMap::from([("src".to_string(), ports(json!({ "out": [1, 2] })))]);
    let events = run_with(
        &h.engine,
        &wf,
        RunOptions {
            from: Some("x".into()),
            reuse,
            trigger: None,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(run_finished(&events).0, RunStatus::Succeeded);
    assert_eq!(*h.log.lock().unwrap(), ["x", "j", "j"]);
    assert_eq!(origin(&events, "src"), Some(Origin::Reused));
    assert_eq!(outputs(&events, "j")["out"], json!([[1, "x"], [2, "x"]]));
}

/// A trigger-fired run: the firing node emits the event as its output, the
/// workflow's other triggers (and what only they feed) are skipped.
#[tokio::test]
async fn a_fired_trigger_emits_the_event_and_other_triggers_skip() {
    let h = harness();
    let wf = workflow(
        vec![
            node("hook", "trigger.webhook", json!({})),
            node("form", "trigger.manual", json!({})),
            step("from_hook", json!({})),
            step("from_form", json!({})),
        ],
        vec![wire("hook", "from_hook"), wire("form", "from_form")],
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = h
        .engine
        .start_with(
            &wf,
            json!({ "body": { "n": 1 } }),
            RunOptions {
                trigger: Some("hook".into()),
                ..Default::default()
            },
            Arc::new(move |e| drop(tx.send(e))),
        )
        .unwrap();
    assert_eq!(handle.wait().await, RunStatus::Succeeded);
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    assert_eq!(
        outputs(&events, "hook")["out"],
        json!({ "body": { "n": 1 } })
    );
    assert_eq!(
        outputs(&events, "from_hook")["out"],
        json!({ "body": { "n": 1 } })
    );
    assert_eq!(finished(&events, "form").1, NodeStatus::Skipped);
    assert_eq!(finished(&events, "from_form").1, NodeStatus::Skipped);
    assert_eq!(*h.log.lock().unwrap(), ["from_hook"]);

    let bad = |id: &str| {
        h.engine
            .start_with(
                &wf,
                Value::Null,
                RunOptions {
                    trigger: Some(id.into()),
                    ..Default::default()
                },
                Arc::new(|_| {}),
            )
            .err()
            .unwrap()
    };
    assert!(bad("from_hook").0[0].contains("no trigger"));
    assert!(bad("ghost").0[0].contains("no trigger"));
}

/// The Run button reports config problems the same way the editor's
/// issue list (the copilot's `validate`) does: both use flow_core::check.
#[test]
fn config_errors_stop_a_run_with_the_shared_wording() {
    let mut show = node("show", "output.display", json!({ "format": "loud" }));
    show.label = Some("Show".into());
    let wf = workflow(
        vec![node("start", "trigger.manual", json!({})), show],
        vec![wire("start", "show")],
    );
    let registry = Registry::builtin();
    let shared = flow_core::check::validate(&wf, |k| registry.describe(k));
    assert_eq!(shared.len(), 1, "{shared:?}");
    assert_eq!(shared[0].node.as_deref(), Some("show"));

    let Err(Invalid(errors)) = Engine::builtin().check(&wf) else {
        panic!("a config error should stop the run");
    };
    assert_eq!(errors, vec![shared[0].message.clone()]);
    assert!(errors[0].starts_with("“Show”"), "{}", errors[0]);
}

#[tokio::test]
async fn an_approval_pauses_its_branch_while_the_rest_runs() {
    let h = harness();
    let wf = workflow(
        vec![
            step("a", json!({ "value": "draft" })),
            node(
                "approve",
                flow_nodes::kinds::APPROVE,
                json!({ "message": "Publish {{ input }}?", "options": ["Publish", "Drop"] }),
            ),
            step("publish", json!({})),
            step("drop", json!({})),
            step("other", json!({})),
        ],
        vec![
            wire("a", "approve"),
            edge("approve", "choice:Publish", "publish", "in"),
            edge("approve", "choice:Drop", "drop", "in"),
            wire("a", "other"),
        ],
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = h
        .engine
        .start(&wf, Value::Null, Arc::new(move |e| drop(tx.send(e))))
        .unwrap();
    let (run_id, key) = opened(h.engine.waits()).await;
    assert_eq!(
        (run_id.as_str(), key.as_str()),
        (handle.run_id.as_str(), "approve")
    );
    // Everything that doesn't wait on the approval finishes.
    while !h.log.lock().unwrap().contains(&"other".to_string()) {
        tokio::task::yield_now().await;
    }
    h.engine
        .waits()
        .answer(
            &run_id,
            &key,
            flow_core::Answer {
                choice: Some("Publish".into()),
                comment: Some("lgtm".into()),
                via: "test".into(),
                data: Value::Null,
            },
        )
        .unwrap();
    assert_eq!(handle.wait().await, RunStatus::Succeeded);
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    let waiting = position(&events, |e| {
        matches!(e, RunEvent::NodeWaiting { node, wait, .. }
        if node == "approve" && wait.message == "Publish draft?")
    });
    let resumed = position(
        &events,
        |e| matches!(e, RunEvent::NodeResumed { key, answer: Some(_), .. } if key == "approve"),
    );
    assert!(waiting < finished(&events, "other").0);
    assert!(resumed > waiting);
    assert_eq!(outputs(&events, "publish")["out"]["comment"], json!("lgtm"));
    assert_eq!(finished(&events, "drop").1, NodeStatus::Skipped);
    assert!(h.engine.waits().open().is_empty());
}

#[tokio::test(start_paused = true)]
async fn time_spent_waiting_doesnt_count_against_a_timeout() {
    let h = harness();
    let wf = workflow(
        vec![node("ask", "t.ask", json!({ "timeoutSeconds": 1 }))],
        vec![],
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = h
        .engine
        .start(&wf, Value::Null, Arc::new(move |e| drop(tx.send(e))))
        .unwrap();
    let (run_id, key) = opened(h.engine.waits()).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    h.engine.waits().answer(&run_id, &key, go()).unwrap();
    assert_eq!(handle.wait().await, RunStatus::Succeeded);
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    assert_eq!(outputs(&events, "ask")["out"], json!("Go"));
}

#[tokio::test]
async fn cancelling_a_waiting_run_closes_its_wait() {
    let h = harness();
    let wf = workflow(vec![node("ask", "t.ask", json!({}))], vec![]);
    let handle = h.engine.start(&wf, Value::Null, Arc::new(|_| {})).unwrap();
    opened(h.engine.waits()).await;
    handle.cancel();
    assert_eq!(handle.wait().await, RunStatus::Cancelled);
    assert!(h.engine.waits().open().is_empty());
}

#[tokio::test]
async fn a_resumed_run_keeps_what_settled_and_runs_the_rest() {
    let h = harness();
    let wf = workflow(
        vec![
            step("a", json!({})),
            node("ask", "t.ask", json!({})),
            step("after", json!({})),
            step("skipped", json!({})),
        ],
        vec![wire("a", "ask"), wire("ask", "after")],
    );
    // As saved before a restart: `a` done, `skipped` skipped, `ask` waiting.
    let settled = HashMap::from([
        (
            "a".to_string(),
            (
                NodeStatus::Done,
                Ports::from_iter([("out".to_string(), json!("from before"))]),
            ),
        ),
        ("skipped".to_string(), (NodeStatus::Skipped, Ports::new())),
    ]);
    let answered = flow_core::Wait {
        key: "ask".into(),
        node: "ask".into(),
        iteration: None,
        kind: flow_core::WaitKind::Approval,
        message: "go?".into(),
        options: vec!["Go".into(), "Stop".into()],
        correlation: None,
        fields: serde_json::Value::Null,
        since: 0,
        deadline: None,
        mini_app: None,
    };
    h.engine
        .waits()
        .preload("old-run", &answered, go())
        .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let options = RunOptions {
        resume: Some(Resume {
            run_id: "old-run".into(),
            settled,
        }),
        ..RunOptions::default()
    };
    let handle = h
        .engine
        .start_with(
            &wf,
            Value::Null,
            options,
            Arc::new(move |e| drop(tx.send(e))),
        )
        .unwrap();
    assert_eq!(handle.run_id, "old-run");
    assert_eq!(handle.wait().await, RunStatus::Succeeded);
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    assert_eq!(
        *h.log.lock().unwrap(),
        ["after"],
        "settled nodes don't run again"
    );
    assert_eq!(outputs(&events, "after")["out"], json!("Go"));
    assert!(!events.iter().any(|e| e.node() == Some("a")), "{events:?}");
}
