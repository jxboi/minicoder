//! The Phase 4 example (docs/PHASE-4-WORKFLOWS.md): one agent run that
//! uses a real MCP server (the stdio fixture) and a saved workflow as
//! tools, then remembers its answer for the next run. Offline: a scripted
//! model stands in for the provider.

use std::sync::{Arc, Mutex};

use flow_ai::testing::Scripted;
use flow_ai::{Ai, Part};
use flow_core::run::{NodeStatus, RunRecord, RunStatus};
use flow_core::{Edge, McpServer, McpTransport, Node, Position, Workflow};
use flow_engine::Engine;
use flow_mcp::McpHub;
use flow_nodes::kinds::{AGENT, CALL_WORKFLOW, DISPLAY, MANUAL};
use flow_nodes::{MemoryKv, NodeDeps, Registry, Secrets};
use flow_runtime::{RunHistory, RunRequest, Runtime, SubRuns, WorkflowSource};
use serde_json::{Value, json};

#[derive(Default)]
struct History(Mutex<Vec<RunRecord>>);

/// Finished runs, in the order they finished (checkpoints are left out).
impl RunHistory for History {
    fn save_run(&self, record: &RunRecord) {
        if record.status.is_finished() {
            self.0.lock().unwrap().push(record.clone());
        }
    }
}

struct Library(Vec<Workflow>);

#[async_trait::async_trait]
impl WorkflowSource for Library {
    async fn load(&self, workflow: &str) -> Result<Workflow, String> {
        self.0
            .iter()
            .find(|w| w.id == workflow || w.name == workflow)
            .cloned()
            .ok_or_else(|| format!("there's no workflow `{workflow}`"))
    }
}

fn node(id: &str, kind: &str, label: &str, config: Value) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        label: Some(label.into()),
        position: Position { x: 0.0, y: 0.0 },
        config,
        pinned: None,
    }
}

fn edge(source: &str, port: &str, target: &str) -> Edge {
    Edge {
        id: format!("{source}-{port}-{target}"),
        source: source.into(),
        source_port: port.into(),
        target: target.into(),
        target_port: "in".into(),
    }
}

/// City weather: Manual (`city`) → Transform → Display.
fn city_weather() -> Workflow {
    Workflow {
        id: "wf-weather".into(),
        name: "City weather".into(),
        nodes: vec![
            node(
                "start",
                MANUAL,
                "Start",
                json!({ "fields": [{ "name": "city", "type": "text", "value": "Paris" }] }),
            ),
            node(
                "report",
                "data.transform",
                "Report",
                json!({ "template": "Sunny and 21°C in {{ input.city }}" }),
            ),
            node("show", DISPLAY, "Show", json!({})),
        ],
        edges: vec![
            edge("start", "out", "report"),
            edge("report", "out", "show"),
        ],
        frames: Vec::new(),
    }
}

/// Capital day trip: Manual → Agent → Remember → Display, with the atlas
/// MCP server's tools and City weather on the agent's Tools port.
fn day_trip() -> Workflow {
    Workflow {
        id: "wf-trip".into(),
        name: "Capital day trip".into(),
        nodes: vec![
            node(
                "start",
                MANUAL,
                "Request",
                json!({ "fields": [{ "name": "input", "type": "text", "value": "" }] }),
            ),
            node(
                "planner",
                AGENT,
                "Planner",
                json!({
                    "instructions": "Plan a day trip. Look facts up with the tools.",
                    "maxToolCalls": 5,
                    "askBefore": ["crash"],
                }),
            ),
            node(
                "atlas",
                "ai.mcp_tools",
                "Atlas",
                json!({ "server": "atlas", "tools": ["capital_of", "population"] }),
            ),
            node(
                "weather",
                CALL_WORKFLOW,
                "Weather",
                json!({ "workflow": "City weather" }),
            ),
            node(
                "remember",
                "data.kv_set",
                "Remember plan",
                json!({ "key": "last plan" }),
            ),
            node("answer", DISPLAY, "Plan", json!({ "title": "Plan" })),
        ],
        edges: vec![
            edge("start", "out", "planner"),
            edge("planner", "tools", "atlas"),
            edge("planner", "tools", "weather"),
            edge("planner", "out", "remember"),
            edge("remember", "out", "answer"),
        ],
        frames: Vec::new(),
    }
}

#[tokio::test]
async fn an_agent_uses_an_mcp_server_and_a_workflow_in_one_run() {
    let model = Arc::new(
        Scripted::new()
            .tool_call("t1", "capital_of", json!({ "country": "Norway" }))
            .reply(vec![
                Part::ToolUse {
                    id: "t2".into(),
                    name: "weather".into(),
                    input: json!({ "city": "Oslo" }),
                },
                Part::ToolUse {
                    id: "t3".into(),
                    name: "population".into(),
                    input: json!({ "city": "Oslo" }),
                },
            ])
            .text("Oslo, home to 709,000 people, is sunny and 21°C: walk the harbour."),
    );

    // The app's wiring, with the fixture as the only MCP server.
    let hub = McpHub::new(Secrets::none());
    hub.set_servers(vec![McpServer {
        name: "atlas".into(),
        transport: McpTransport::Stdio {
            command: "node".into(),
            args: vec![
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/atlas-server.mjs"
                )
                .into(),
            ],
            env: Default::default(),
        },
    }])
    .await;
    let kv = Arc::new(MemoryKv::default());
    let calls = SubRuns::new(Arc::new(Library(vec![city_weather()])));
    let deps = NodeDeps::new(Arc::new(Ai::with_provider(model.clone())))
        .with_workflows(calls.clone())
        .with_mcp(Arc::new(hub.clone()))
        .with_kv(kv.clone());
    let history = Arc::new(History::default());
    let runtime = Runtime::new(
        Engine::new(Arc::new(Registry::with_deps(&deps))),
        history.clone(),
    );
    calls.attach(&runtime);

    let record = runtime
        .start(
            RunRequest::new(
                day_trip(),
                json!({ "input": "A day in the capital of Norway" }),
            ),
            Arc::new(|_| {}),
        )
        .unwrap()
        .wait()
        .await
        .unwrap();
    hub.shutdown().await;

    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
    let plan = "Oslo, home to 709,000 people, is sunny and 21°C: walk the harbour.";
    assert_eq!(
        record.nodes["answer"].inputs.as_ref().unwrap()["in"],
        json!(plan)
    );

    // The model saw the server's two picked tools, with their schemas, and
    // the workflow as a third.
    let requests = model.requests();
    let tools: Vec<&str> = requests[0].tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tools, ["capital_of", "population", "weather"]);
    assert_eq!(
        requests[0].tools[0].description,
        "The capital city of a country."
    );
    assert_eq!(
        requests[0].tools[0].input_schema["required"],
        json!(["country"])
    );
    assert_eq!(
        requests[0].tools[2].input_schema["properties"],
        json!({ "city": { "type": "string" } })
    );
    // What each call returned, as the model got it.
    let results = |i: usize| -> Vec<String> {
        requests[i]
            .messages
            .last()
            .unwrap()
            .parts
            .iter()
            .map(|p| match p {
                Part::ToolResult {
                    content, is_error, ..
                } => {
                    assert!(!is_error, "{content}");
                    content.clone()
                }
                other => panic!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(results(1), ["Oslo"]);
    assert_eq!(
        results(2),
        [
            "Sunny and 21°C in Oslo".to_string(),
            "{\n  \"city\": \"Oslo\",\n  \"population\": 709000\n}".to_string()
        ]
    );

    // The trace shows each tool call: on the agent, step by step...
    let planner = &record.nodes["planner"];
    let steps: Vec<&str> = planner
        .logs
        .iter()
        .filter(|l| l.contains(" → "))
        .map(String::as_str)
        .collect();
    assert_eq!(
        steps,
        [
            r#"step 1 → capital_of({"country":"Norway"})"#,
            r#"step 2 → weather({"city":"Oslo"})"#,
            r#"step 2 → population({"city":"Oslo"})"#,
        ]
    );
    assert_eq!(planner.usage.as_ref().unwrap().calls, 3);
    // ...on the MCP node, one line per call...
    let atlas = &record.nodes["atlas"];
    assert_eq!(atlas.status, NodeStatus::Done);
    assert_eq!(atlas.logs.len(), 2, "{:?}", atlas.logs);
    assert_eq!(
        atlas.logs[0],
        r#"tool call: {"arguments":{"country":"Norway"},"tool":"capital_of"} → {"out":"Oslo"}"#
    );
    assert!(
        atlas.logs[1].contains(r#""population":709000"#),
        "{:?}",
        atlas.logs
    );
    // ...and on the Call workflow node, which links its child run.
    let weather = &record.nodes["weather"];
    assert_eq!(weather.status, NodeStatus::Done);
    assert_eq!(
        weather.outputs.as_ref().unwrap()["out"],
        json!("Sunny and 21°C in Oslo")
    );
    let saved = history.0.lock().unwrap();
    assert_eq!(saved.len(), 2, "the child run and the parent");
    let child = &saved[0];
    assert_eq!(child.workflow_id, "wf-weather");
    let parent = child.trigger.as_ref().unwrap().parent.as_ref().unwrap();
    assert_eq!(
        (parent.run_id.as_str(), parent.node_id.as_str()),
        (record.id.as_str(), "weather")
    );

    // The plan is remembered for the next run of this workflow.
    use flow_nodes::KvStore;
    assert_eq!(
        kv.get("workflow:wf-trip", "last plan").unwrap(),
        Some(json!(plan))
    );
}
