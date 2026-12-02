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

/// A local server that answers each request with `status` and a body
/// quoting the request's `header`, as an API that echoes credentials would.
async fn echo_server(status: &'static str, header: &'static str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = vec![0; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let seen = request
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case(header).then(|| v.trim().to_string())
                })
                .unwrap_or_default();
            let body = json!({ "seen": seen }).to_string();
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    format!("http://{addr}")
}

/// The Phase 2 guarantee: a secret an executor resolves never reaches a
/// streamed event or the saved RunRecord, even when an API echoes it back
/// into outputs, logs and errors.
#[tokio::test]
async fn resolved_secrets_never_reach_events_or_records() {
    use flow_core::{Connection, ConnectionKind};
    use flow_nodes::flow_ai::MemoryKeys;
    use flow_nodes::{NodeDeps, Registry, Secrets};

    const SECRET: &str = "tok_SUPER_secret_9";
    let secrets = Secrets::new(
        Arc::new(vec![Connection {
            id: "c-api".into(),
            name: "api".into(),
            kind: ConnectionKind::Bearer,
            header: None,
            host_allowlist: vec!["127.0.0.1".into()],
        }]),
        Arc::new(MemoryKeys::default().with_secret("c-api", SECRET)),
    );
    let registry = Registry::with_deps(&NodeDeps::offline().with_secrets(secrets));
    let history = Arc::new(Memory::default());
    let runtime = Runtime::new(Engine::new(Arc::new(registry)), history.clone());

    let ok = echo_server("200 OK", "authorization").await;
    let denied = echo_server("401 Unauthorized", "x-key").await;
    let wf = Workflow {
        id: "wf".into(),
        name: "Secrets".into(),
        nodes: vec![
            node("start", flow_nodes::kinds::MANUAL, json!({})),
            node("call", "data.http", json!({ "url": ok, "auth": "api" })),
            node(
                "code",
                "logic.code",
                json!({ "script": "print(input.body.seen); input.body" }),
            ),
            node("show", flow_nodes::kinds::DISPLAY, json!({})),
            node(
                "fail",
                "data.http",
                json!({
                    "url": denied,
                    "headers": [{ "key": "X-Key", "value": "{{ secrets.api }}" }],
                }),
            ),
        ],
        edges: vec![
            edge("start", "call"),
            edge("call", "code"),
            edge("code", "show"),
            edge("start", "fail"),
        ],
        frames: Vec::new(),
    };
    // The saved graph names the connection; it never holds the value.
    assert!(!serde_json::to_string(&wf).unwrap().contains(SECRET));

    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = {
        let events = events.clone();
        Arc::new(move |event: RunEvent| events.lock().unwrap().push(event))
    };
    let record = runtime
        .start(RunRequest::new(wf, json!({})), sink)
        .unwrap()
        .wait()
        .await
        .unwrap();

    let streamed = serde_json::to_string(&*events.lock().unwrap()).unwrap();
    let saved = serde_json::to_string(&history.0.lock().unwrap()[0]).unwrap();
    for json in [&streamed, &saved, &serde_json::to_string(&record).unwrap()] {
        assert!(!json.contains(SECRET), "secret leaked: {json}");
    }
    // The echoes were there, masked: in outputs, the script's log, and the
    // failed request's error.
    let mask = flow_nodes::secrets::MASK;
    assert_eq!(
        record.nodes["show"].outputs.as_ref().unwrap()["display"]["value"]["seen"],
        json!(format!("Bearer {mask}"))
    );
    assert_eq!(record.nodes["code"].logs, vec![format!("Bearer {mask}")]);
    assert_eq!(record.status, RunStatus::Failed);
    assert!(
        record.nodes["fail"]
            .error
            .as_deref()
            .unwrap()
            .contains(mask),
        "{:?}",
        record.nodes["fail"].error
    );
    assert!(record.error.as_deref().unwrap().contains(mask));
}

/// The repo-health example's GitHub fetch, saved the Phase 2 way: the graph
/// names the `github` connection and holds no token. Run against a stand-in
/// for the GitHub API that only answers authenticated requests.
#[tokio::test]
async fn repo_health_fixture_authenticates_through_a_connection() {
    use flow_core::{Connection, ConnectionKind};
    use flow_nodes::flow_ai::MemoryKeys;
    use flow_nodes::{NodeDeps, Registry, Secrets};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const TOKEN: &str = "ghp_fixture_token_0123";
    let saved = include_str!("../fixtures/repo-health-fetch.json");
    assert!(!saved.contains(TOKEN));
    assert!(!saved.to_ascii_lowercase().contains("authorization"));
    let wf: Workflow = serde_json::from_str(saved).unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = vec![0; 8192];
        let n = socket.read(&mut buf).await.unwrap();
        let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
        let authed = request.starts_with("get /repos/flow/minicoder ")
            && request.contains(&format!(
                "authorization: bearer {}",
                TOKEN.to_ascii_lowercase()
            ));
        let (status, body) = if authed {
            (
                "200 OK",
                r#"{"full_name":"flow/minicoder","stargazers_count":42}"#,
            )
        } else {
            ("401 Unauthorized", r#"{"message":"Bad credentials"}"#)
        };
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    });

    let secrets = Secrets::new(
        Arc::new(vec![Connection {
            id: "c-github".into(),
            name: "github".into(),
            kind: ConnectionKind::Bearer,
            header: None,
            // The stand-in API is local; the app's connection lists
            // api.github.com.
            host_allowlist: vec!["api.github.com".into(), "127.0.0.1".into()],
        }]),
        Arc::new(MemoryKeys::default().with_secret("c-github", TOKEN)),
    );
    let registry = Registry::with_deps(&NodeDeps::offline().with_secrets(secrets));
    let runtime = Runtime::new(Engine::new(Arc::new(registry)), Arc::new(Memory::default()));
    let record = runtime
        .start(
            RunRequest::new(wf, json!({ "api": api, "repo": "flow/minicoder" })),
            Arc::new(|_| {}),
        )
        .unwrap()
        .wait()
        .await
        .unwrap();
    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
    assert_eq!(
        record.nodes["show"].outputs.as_ref().unwrap()["display"]["value"],
        json!(42)
    );
    assert!(!serde_json::to_string(&record).unwrap().contains(TOKEN));
}
