//! The server in-process: real services over an in-memory store, real
//! HTTP on a free port, and the run's events read off the SSE stream.

use std::sync::Arc;
use std::time::Duration;

use flow_app::{AiState, AppConfig, AppServices, Vault};
use flow_core::Workflow;
use flow_store::Store;
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct Server {
    base: String,
    services: Arc<AppServices>,
    client: reqwest::Client,
    token: Option<String>,
}

async fn start(token: Option<&str>) -> Server {
    let events = flow_server::Events::new();
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let services = Arc::new(AppServices::build(AppConfig {
        github_api: flow_nodes::nodes::github::GITHUB_API.into(),
        microsoft: flow_nodes::oauth::Microsoft::default(),
        google: flow_nodes::oauth::Google::default(),
        notion_api: flow_nodes::nodes::notion::NOTION_API.into(),
        store: Store::open_in_memory().unwrap(),
        ai: AiState::load(None, keys.clone()),
        vault: Vault(keys),
        data_dir: None,
        home: None,
        notifier: None,
        host: events.host(None),
        on_run_saved: Some(events.on_run_saved()),
        plugins_dir: None,
        supervisor: flow_app::supervisor::Supervisor::off("tests"),
    }));
    let options = flow_server::Options {
        token: token.map(str::to_string),
        ui_dir: None,
    };
    let listener = flow_server::bind("127.0.0.1:0".parse().unwrap(), &options)
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = flow_server::router(services.clone(), events, options);
    tokio::spawn(flow_server::serve(listener, router, std::future::pending()));
    Server {
        base,
        services,
        client: reqwest::Client::new(),
        token: token.map(str::to_string),
    }
}

impl Server {
    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let r = self.client.request(method, format!("{}{path}", self.base));
        match &self.token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    }

    /// `POST /api/<command>`: the status and the JSON it answered.
    async fn call(&self, command: &str, args: Value) -> (u16, Value) {
        let response = self
            .request(reqwest::Method::POST, &format!("/api/{command}"))
            .json(&args)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap())
    }

    async fn ok(&self, command: &str, args: Value) -> Value {
        let (status, body) = self.call(command, args).await;
        assert_eq!(status, 200, "{command} failed: {body}");
        body
    }

    /// An SSE stream's events, as (event name, data) pairs.
    async fn sse(&self, path: &str) -> Sse {
        let response = self
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "{path}");
        Sse {
            body: Box::pin(response.bytes_stream()),
            buf: String::new(),
        }
    }
}

struct Sse {
    body: std::pin::Pin<Box<dyn futures::Stream<Item = reqwest::Result<bytes::Bytes>> + Send>>,
    buf: String,
}

impl Sse {
    /// The next event (skipping keep-alive comments), or None once the
    /// stream has ended.
    async fn next(&mut self) -> Option<(String, Value)> {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                let mut name = "message".to_string();
                let mut data = String::new();
                for line in block.lines() {
                    if let Some(v) = line.strip_prefix("event:") {
                        name = v.trim().to_string();
                    } else if let Some(v) = line.strip_prefix("data:") {
                        data.push_str(v.trim_start());
                    }
                }
                if data.is_empty() {
                    continue;
                }
                return Some((name, serde_json::from_str(&data).unwrap()));
            }
            let chunk = tokio::time::timeout(Duration::from_secs(20), self.body.next())
                .await
                .expect("the stream went quiet")?
                .unwrap();
            self.buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    }

    /// Every event until the stream ends.
    async fn all(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        while let Some((_, data)) = self.next().await {
            out.push(data);
        }
        out
    }
}

fn example(name: &str) -> Workflow {
    let path = format!(
        "{}/../../docs/examples/cli/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn types(events: &[Value]) -> Vec<&str> {
    events.iter().map(|e| e["type"].as_str().unwrap()).collect()
}

/// The CLI's offline example over HTTP: a saved workflow run by name with
/// an input, its events streamed until `runFinished`, then the history.
#[tokio::test(flavor = "multi_thread")]
async fn runs_a_saved_workflow_and_streams_its_events() {
    let server = start(None).await;
    for wf in [example("shout"), example("greet")] {
        server.services.db.with(|s| s.import(&wf)).unwrap();
    }

    let list = server.ok("workflow_list", json!({})).await;
    let names: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"Greet") && names.contains(&"Shout"),
        "{list}"
    );

    let run_id = server
        .ok(
            "run_workflow",
            json!({ "workflowId": "Greet", "input": { "name": "HTTP" } }),
        )
        .await;
    let run_id = run_id.as_str().unwrap().to_string();
    // Subscribing after the run started still gets every event.
    let events = server
        .sse(&format!("/api/runs/{run_id}/events"))
        .await
        .all()
        .await;
    let kinds = types(&events);
    assert_eq!(kinds.first(), Some(&"runStarted"), "{kinds:?}");
    assert_eq!(kinds.last(), Some(&"runFinished"), "{kinds:?}");
    let last = events.last().unwrap();
    assert_eq!(last["status"], "succeeded", "{last}");
    assert_eq!(last["runId"], run_id.as_str());
    let shown = events
        .iter()
        .find(|e| e["type"] == "nodeOutput" && e["node"] == "show")
        .expect("the Display node's output");
    assert!(shown.to_string().contains("HELLO, HTTP!"), "{shown}");

    // A reconnecting client skips what it has seen.
    let mut again = server
        .request(reqwest::Method::GET, &format!("/api/runs/{run_id}/events"))
        .header("Last-Event-ID", (events.len() - 2).to_string())
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    again.retain(|c| c != '\r');
    assert_eq!(again.matches("data:").count(), 1, "{again}");

    // The run is in the history by the time `runFinished` arrives.
    let runs = server
        .ok("run_list", json!({ "workflowId": "cli-greet" }))
        .await;
    assert_eq!(runs[0]["id"], run_id.as_str(), "{runs}");
    let record = server.ok("run_load", json!({ "id": run_id })).await;
    assert_eq!(record["status"], "succeeded");
}

fn slow() -> Workflow {
    serde_json::from_value(json!({
        "id": "slow",
        "name": "Slow",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "position": { "x": 0, "y": 0 }, "config": {} },
            { "id": "wait", "kind": "logic.delay", "position": { "x": 0, "y": 0 }, "config": { "seconds": 60 } },
            { "id": "show", "kind": "output.display", "position": { "x": 0, "y": 0 }, "config": {} }
        ],
        "edges": [
            { "id": "e1", "source": "start", "sourcePort": "out", "target": "wait", "targetPort": "in" },
            { "id": "e2", "source": "wait", "sourcePort": "out", "target": "show", "targetPort": "in" }
        ]
    }))
    .unwrap()
}

/// A run sent as a graph (as the UI does) and cancelled mid-node: the
/// stream ends with a cancelled `runFinished`.
#[tokio::test(flavor = "multi_thread")]
async fn cancels_a_run_over_http() {
    let server = start(None).await;
    let run_id = server
        .ok("run_workflow", json!({ "workflow": slow(), "input": null }))
        .await;
    let run_id = run_id.as_str().unwrap().to_string();
    let mut stream = server.sse(&format!("/api/runs/{run_id}/events")).await;
    let mut seen = Vec::new();
    loop {
        let (_, event) = stream.next().await.expect("the run's events");
        let started = event["type"] == "nodeStarted" && event["node"] == "wait";
        seen.push(event);
        if started {
            break;
        }
    }
    assert_eq!(
        server.ok("cancel_run", json!({ "runId": run_id })).await,
        true
    );
    seen.extend(stream.all().await);
    let last = seen.last().unwrap();
    assert_eq!(last["type"], "runFinished", "{seen:?}");
    assert_eq!(last["status"], "cancelled", "{last}");
    assert!(
        !seen
            .iter()
            .any(|e| e["type"] == "nodeStarted" && e["node"] == "show"),
        "{seen:?}"
    );
    // Cancelling again: it already ended.
    assert_eq!(
        server.ok("cancel_run", json!({ "runId": run_id })).await,
        false
    );
}

/// App events (what the desktop app emits to its window) stream too.
#[tokio::test(flavor = "multi_thread")]
async fn streams_app_events() {
    let server = start(None).await;
    let mut events = server.sse("/api/events").await;
    let wf = example("shout");
    server
        .ok(
            "run_workflow",
            json!({ "workflow": wf, "input": { "text": "x" } }),
        )
        .await;
    let (name, summary) = events.next().await.unwrap();
    assert_eq!(name, "run-saved");
    assert_eq!(summary["workflowId"], "cli-shout");
}

/// A paused run shows in `waits_list` and resumes on `run_answer`.
#[tokio::test(flavor = "multi_thread")]
async fn answers_a_paused_run() {
    let server = start(None).await;
    let run_id = server
        .ok(
            "run_workflow",
            json!({ "workflow": example("approve"), "input": { "note": "ship it" } }),
        )
        .await;
    let run_id = run_id.as_str().unwrap().to_string();
    let mut stream = server.sse(&format!("/api/runs/{run_id}/events")).await;
    loop {
        let (_, event) = stream.next().await.unwrap();
        if event["type"] == "nodeWaiting" {
            break;
        }
    }
    let waits = server.ok("waits_list", json!({})).await;
    assert_eq!(waits[0]["runId"], run_id.as_str(), "{waits}");
    let key = waits[0]["wait"]["key"].as_str().unwrap().to_string();
    server
        .ok(
            "run_answer",
            json!({ "runId": run_id, "key": key, "choice": "Approve" }),
        )
        .await;
    let rest = stream.all().await;
    let last = rest.last().unwrap();
    assert_eq!(last["status"], "succeeded", "{rest:?}");
}

/// A server that answers each request with the `x-key` header it got.
async fn echo_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = vec![0; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            let seen = request
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .starts_with("x-key:")
                        .then(|| l[6..].trim().to_string())
                })
                .unwrap_or_default();
            let body = json!({ "seen": seen }).to_string();
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    format!("http://{addr}/")
}

/// Connection values go in and never come back out: not from the
/// connection commands, and not in a run's streamed events, even when an
/// API echoes the value back.
#[tokio::test(flavor = "multi_thread")]
async fn secrets_never_leave_the_server() {
    const SECRET: &str = "tok_HTTP_secret_42";
    let server = start(None).await;
    let list = server
        .ok(
            "connection_create",
            json!({
                "name": "api",
                "kind": "bearer",
                "header": null,
                "hostAllowlist": ["127.0.0.1"],
                "value": SECRET,
            }),
        )
        .await;
    assert_eq!(list[0]["hasValue"], true);
    assert!(!list.to_string().contains(SECRET));
    let listed = server.ok("connection_list", json!({})).await;
    assert!(!listed.to_string().contains(SECRET));

    let url = echo_server().await;
    let wf: Workflow = serde_json::from_value(json!({
        "id": "leaky",
        "name": "Leaky",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "position": { "x": 0, "y": 0 }, "config": {} },
            { "id": "call", "kind": "data.http", "position": { "x": 0, "y": 0 },
              "config": { "url": url, "headers": [{ "key": "X-Key", "value": "{{ secrets.api }}" }] } },
            { "id": "show", "kind": "output.display", "position": { "x": 0, "y": 0 }, "config": {} }
        ],
        "edges": [
            { "id": "e1", "source": "start", "sourcePort": "out", "target": "call", "targetPort": "in" },
            { "id": "e2", "source": "call", "sourcePort": "out", "target": "show", "targetPort": "in" }
        ]
    }))
    .unwrap();
    let run_id = server
        .ok("run_workflow", json!({ "workflow": wf, "input": {} }))
        .await;
    let events = server
        .sse(&format!("/api/runs/{}/events", run_id.as_str().unwrap()))
        .await
        .all()
        .await;
    let last = events.last().unwrap();
    assert_eq!(last["status"], "succeeded", "{events:?}");
    let streamed = serde_json::to_string(&events).unwrap();
    // The echo came back (masked), so the secret really was sent.
    assert!(streamed.contains("seen"), "{streamed}");
    assert!(!streamed.contains(SECRET), "secret leaked: {streamed}");
    let record = server.ok("run_load", json!({ "id": run_id })).await;
    assert!(!record.to_string().contains(SECRET));
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_come_back_as_the_desktop_app_sends_them() {
    let server = start(None).await;
    let (status, body) = server.call("no_such_command", json!({})).await;
    assert_eq!(status, 404, "{body}");
    let (status, body) = server.call("workflow_load", json!({ "id": "nope" })).await;
    assert_eq!(status, 400);
    assert!(body.is_string(), "{body}");
    let (status, body) = server.call("workflow_load", json!({})).await;
    assert_eq!(status, 400);
    assert!(body.as_str().unwrap().contains("bad arguments"), "{body}");
    // A graph that can't run: one problem per line, like Tauri's error.
    let broken: Workflow = serde_json::from_value(json!({
        "id": "broken", "name": "Broken",
        "nodes": [{ "id": "x", "kind": "no.such.kind", "position": { "x": 0, "y": 0 }, "config": {} }],
        "edges": []
    }))
    .unwrap();
    let (status, body) = server
        .call("run_workflow", json!({ "workflow": broken }))
        .await;
    assert_eq!(status, 400, "{body}");
    assert!(body.is_string());
    // A streamed run that isn't known here.
    let response = server
        .request(reqwest::Method::GET, "/api/runs/unknown/events")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_guards_every_api_route() {
    let server = start(Some("s3cret")).await;
    assert_eq!(server.ok("workflow_list", json!({})).await, json!([]));
    let bare = reqwest::Client::new();
    for (method, path) in [
        (reqwest::Method::POST, "/api/workflow_list"),
        (reqwest::Method::GET, "/api/events"),
        (reqwest::Method::GET, "/api/health"),
    ] {
        let response = bare
            .request(method.clone(), format!("{}{path}", server.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401, "{path}");
    }
    let by_query = bare
        .get(format!("{}/api/health?token=s3cret", server.base))
        .send()
        .await
        .unwrap();
    assert_eq!(by_query.status(), 200);
    // Without a token, only loopback addresses may be bound.
    let open = flow_server::Options::default();
    let err = flow_server::bind("0.0.0.0:0".parse().unwrap(), &open)
        .await
        .unwrap_err();
    assert!(err.contains("token"), "{err}");
}

/// `bundle_export` on one server, `bundle_import` on another: the
/// sub-workflow comes along, and the imported Greet runs. Templates list
/// and import the same way.
#[tokio::test(flavor = "multi_thread")]
async fn exports_and_imports_bundles_and_templates() {
    let here = start(None).await;
    for wf in [example("shout"), example("greet")] {
        here.services.db.with(|s| s.import(&wf)).unwrap();
    }
    let bundle = here
        .ok(
            "bundle_export",
            json!({ "id": "Greet", "description": "Hi" }),
        )
        .await;
    assert_eq!(bundle["format"], "minicoder-bundle");
    assert_eq!(bundle["workflows"][0]["name"], "Shout");

    let there = start(None).await;
    let report = there.ok("bundle_import", json!({ "bundle": bundle })).await;
    assert_eq!(report["name"], "Greet");
    assert_eq!(report["imported"].as_array().unwrap().len(), 2);
    let id = report["workflowId"].as_str().unwrap();
    let run = there
        .ok(
            "run_workflow",
            json!({ "workflowId": id, "input": { "name": "http" } }),
        )
        .await;
    let events = there
        .sse(&format!("/api/runs/{}/events", run.as_str().unwrap()))
        .await
        .all()
        .await;
    let last = events.last().unwrap();
    assert_eq!(last["status"], "succeeded", "{last}");

    let (status, err) = there
        .call("bundle_import", json!({ "bundle": { "id": "w" } }))
        .await;
    assert_eq!(status, 400);
    assert!(err.as_str().unwrap().contains("isn't a Minicoder bundle"));

    let templates = there.ok("template_list", json!({})).await;
    let digest = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "github-issues-digest")
        .unwrap();
    assert_eq!(digest["requires"]["connections"][0]["name"], "github");
    let report = there
        .ok("template_use", json!({ "id": "github-issues-digest" }))
        .await;
    assert_eq!(report["missingConnections"][0]["name"], "github");
}

/// Plugins install over HTTP from base64, join `node_catalog`, and run.
#[tokio::test(flavor = "multi_thread")]
async fn installs_a_plugin_and_runs_its_node() {
    let server = start(None).await;
    assert_eq!(server.ok("plugin_list", json!({})).await, json!([]));
    let wasm = include_bytes!("../../../docs/examples/plugins/text-tools.wasm");
    let data = base64(wasm);
    let list = server.ok("plugin_install", json!({ "data": data })).await;
    assert_eq!(list[0]["id"], "text-tools");
    assert_eq!(list[0]["nodes"][0]["kind"], "plugin.text-tools.transform");
    let catalog = server.ok("node_catalog", json!({})).await;
    assert!(
        catalog
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["kind"] == "plugin.text-tools.post")
    );

    let wf: Workflow =
        serde_json::from_str(include_str!("../../../docs/examples/plugins/headline.json")).unwrap();
    let run_id = server
        .ok(
            "run_workflow",
            json!({ "workflow": wf, "input": { "title": "a b c d" } }),
        )
        .await;
    let events = server
        .sse(&format!("/api/runs/{}/events", run_id.as_str().unwrap()))
        .await
        .all()
        .await;
    assert_eq!(events.last().unwrap()["status"], "succeeded", "{events:?}");
    assert!(
        serde_json::to_string(&events)
            .unwrap()
            .contains("/posts/a-b-c-d")
    );

    let (status, body) = server
        .call("plugin_install", json!({ "data": "aGVsbG8=" }))
        .await;
    assert_eq!(status, 400);
    assert!(
        body.as_str().unwrap().contains("not a Minicoder plugin"),
        "{body}"
    );
    assert_eq!(
        server
            .ok("plugin_remove", json!({ "id": "text-tools" }))
            .await,
        json!([])
    );
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                ABC[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// Published routines over HTTP, the same commands as the desktop app:
/// publish, Live, pause and resume, History, unpublish; errors as 400s.
#[tokio::test(flavor = "multi_thread")]
async fn publishes_and_pauses_a_routine() {
    let server = start(None).await;
    let wf = example("shift-brief");
    server.services.db.with(|s| s.import(&wf)).unwrap();
    let id = json!({ "workflowId": wf.id });

    let before = server.ok("routine_status", id.clone()).await;
    assert!(before.get("revision").is_none(), "{before}");
    assert_eq!(before["problems"], json!([]));

    let published = server.ok("routine_publish", id.clone()).await;
    assert_eq!(published["published"], true);
    assert!(
        published.get("check").is_none(),
        "no saved tests: {published}"
    );
    let live = &published["status"];
    assert_eq!(live["revision"]["number"], 1);
    assert_eq!(live["unpublishedEdits"], false);
    assert!(live["nextRun"].as_i64().unwrap() > 0);
    assert_eq!(live["runner"]["online"], false);
    assert_eq!(live["runner"]["agent"]["state"], "unsupported");

    let paused = server.ok("routine_pause", id.clone()).await;
    assert!(paused["pausedAt"].as_i64().is_some());
    assert!(paused.get("nextRun").is_none());
    let resumed = server.ok("routine_resume", id.clone()).await;
    assert!(resumed.get("pausedAt").is_none());

    let all = server.ok("routine_list", json!({})).await;
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert_eq!(server.ok("routine_history", id.clone()).await, json!([]));
    let runner = server.ok("runner_status", json!({})).await;
    assert_eq!(runner["agent"]["detail"], "tests");
    server.ok("runner_repair", json!({})).await;

    let (status, err) = server
        .call("routine_rerun", json!({ "runId": "nope" }))
        .await;
    assert_eq!(status, 400);
    assert!(err.as_str().unwrap().contains("background runner"), "{err}");

    let gone = server.ok("routine_unpublish", id.clone()).await;
    assert!(gone.get("revision").is_none());
    let (status, err) = server.call("routine_pause", id).await;
    assert_eq!(status, 400);
    assert!(err.as_str().unwrap().contains("isn't published"), "{err}");
}

/// Saved workflow tests over HTTP (Phase 6), the desktop app's commands:
/// a run saved as a test (redacted), listed, run against the draft, a
/// changed draft failing it, and deleted.
#[tokio::test(flavor = "multi_thread")]
async fn saves_and_runs_workflow_tests() {
    let server = start(None).await;
    let wf = example("shipment-intake");
    server.services.db.with(|s| s.import(&wf)).unwrap();
    let run_id = server
        .ok(
            "run_workflow",
            json!({ "workflowId": wf.id, "input": null }),
        )
        .await;
    let run_id = run_id.as_str().unwrap().to_string();
    server
        .sse(&format!("/api/runs/{run_id}/events"))
        .await
        .all()
        .await;

    let draft = server.ok("test_capture", json!({ "runId": run_id })).await;
    assert_eq!(draft["triggerNode"], "hook");
    assert_eq!(draft["expectations"][0]["kind"], "branch");
    let saved = server
        .ok(
            "test_save",
            json!({ "case": {
                "workflowId": wf.id,
                "name": "20 kg",
                "triggerNode": draft["triggerNode"],
                "input": draft["input"],
                "redact": ["/body/id"],
                "expectations": draft["expectations"],
                "sourceRunId": run_id,
            } }),
        )
        .await;
    assert_eq!(saved["input"]["body"]["id"], "[redacted]");
    assert_eq!(saved["redacted"], json!(["/body/id"]));
    let id = json!({ "workflowId": wf.id });
    let list = server.ok("test_list", id.clone()).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    let report = server.ok("test_run", id.clone()).await;
    assert_eq!(
        (report["passed"].as_u64(), report["failed"].as_u64()),
        (Some(1), Some(0)),
        "{report}"
    );
    let mut changed = wf.clone();
    let threshold = changed
        .nodes
        .iter_mut()
        .find(|n| n.id == "threshold")
        .unwrap();
    threshold.config["condition"] = json!("{{ input.weightKg >= 21 }}");
    server.services.db.with(|s| s.save(&changed)).unwrap();
    let report = server
        .ok(
            "test_run",
            json!({ "workflowId": wf.id, "testIds": [saved["id"]] }),
        )
        .await;
    assert_eq!(report["failed"], 1, "{report}");
    assert_eq!(report["cases"][0]["assertions"][0]["actual"], "false");
    // Phase 7: publish runs the tests first, and the failing draft isn't
    // published; the answer says which test failed.
    let blocked = server.ok("routine_publish", id.clone()).await;
    assert_eq!(blocked["published"], false, "{blocked}");
    assert_eq!(blocked["check"]["outcome"], "failed");
    assert_eq!(blocked["check"]["draftChanged"], false);
    assert_eq!(blocked["check"]["report"]["failed"], 1);
    assert!(
        blocked["check"]["message"]
            .as_str()
            .unwrap()
            .contains("“20 kg”: “20 kg or heavier?” took “false”"),
        "{blocked}"
    );
    assert!(blocked["status"].get("revision").is_none());
    let runs = server.ok("run_list", id.clone()).await;
    assert_eq!(
        runs.as_array().unwrap().len(),
        1,
        "test runs aren't in History"
    );

    server
        .ok("test_delete", json!({ "testId": saved["id"] }))
        .await;
    assert_eq!(server.ok("test_list", id).await, json!([]));
    let (status, _) = server
        .call("test_capture", json!({ "runId": "nope" }))
        .await;
    assert_eq!(status, 400);
}
