//! The plugin host against prebuilt components: the example plugin
//! (`docs/examples/plugins/text-tools.wasm`) and two test fixtures
//! (`tests/fixtures/*.wasm`). Their sources are in `plugins/`; rebuild them
//! with `scripts/build-plugins.sh`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flow_ai::MemoryKeys;
use flow_core::{Connection, ConnectionKind, Workflow};
use flow_engine::{Engine, RunEvent};
use flow_nodes::{FsPolicy, NodeContext, NodeDeps, NodeSignal, Ports, Registry, Secrets};
use flow_plugins::{Limits, PluginHost, PluginSet};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const TEXT_TOOLS: &[u8] = include_bytes!("../../../docs/examples/plugins/text-tools.wasm");
const MISBEHAVE: &[u8] = include_bytes!("fixtures/misbehave.wasm");
const BAD_DESCRIPTOR: &[u8] = include_bytes!("fixtures/bad-descriptor.wasm");
const SECRET: &str = "tok_plugin_secret_7";

fn host(limits: Limits) -> PluginHost {
    PluginHost::new(limits).unwrap()
}

fn secrets() -> Secrets {
    Secrets::new(
        Arc::new(vec![
            Connection {
                id: "c-api".into(),
                name: "api".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["127.0.0.1".into()],
            },
            Connection {
                id: "c-other".into(),
                name: "other".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["api.example.com".into()],
            },
        ]),
        Arc::new(
            MemoryKeys::default()
                .with_secret("c-api", SECRET)
                .with_secret("c-other", "tok_other_value"),
        ),
    )
}

/// A registry with the built-ins plus every plugin in `wasm`.
fn registry(limits: Limits, fs: FsPolicy, wasm: &[&[u8]]) -> Registry {
    let set = PluginSet::new(host(limits), None);
    for bytes in wasm {
        set.install(bytes).unwrap();
    }
    let deps = NodeDeps::offline().with_secrets(secrets()).with_fs(fs);
    let mut registry = Registry::with_deps(&deps);
    set.register(&mut registry, &deps);
    registry
}

struct Ran {
    result: Result<Ports, String>,
    logs: Vec<String>,
}

async fn run_node(registry: &Registry, kind: &str, config: Value, input: Value) -> Ran {
    run_with(registry, kind, config, input, CancellationToken::new()).await
}

async fn run_with(
    registry: &Registry,
    kind: &str,
    config: Value,
    input: Value,
    cancel: CancellationToken,
) -> Ran {
    let logs = Arc::new(Mutex::new(Vec::new()));
    let sink = logs.clone();
    let ctx = NodeContext::new(
        "run",
        "node",
        Value::Null,
        json!({}),
        cancel,
        Arc::new(move |s| {
            if let NodeSignal::Log(line) = s {
                sink.lock().unwrap().push(line);
            }
        }),
    );
    let mut inputs = Ports::new();
    inputs.insert("in".into(), input);
    let executor = registry.executor(kind).unwrap_or_else(|| panic!("{kind}"));
    let result = executor
        .execute(inputs, &config, &ctx)
        .await
        .map_err(|e| e.0);
    let logs = logs.lock().unwrap().clone();
    Ran { result, logs }
}

fn out(ran: &Ran) -> &Value {
    &ran.result.as_ref().unwrap_or_else(|e| panic!("{e}"))["out"]
}

fn err(ran: &Ran) -> &str {
    match &ran.result {
        Ok(v) => panic!("expected an error, got {v:?}"),
        Err(e) => e,
    }
}

#[test]
fn loads_the_example_plugin() {
    let set = PluginSet::new(host(Limits::default()), None);
    let info = set.install(TEXT_TOOLS).unwrap();
    assert_eq!(info.id, "text-tools");
    assert_eq!(info.name, "Text tools");
    assert!(info.error.is_none());
    let kinds: Vec<_> = info.nodes.iter().map(|n| n.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["plugin.text-tools.transform", "plugin.text-tools.post"]
    );
    let transform = &info.nodes[0];
    assert_eq!(transform.label, "Transform text");
    assert_eq!(
        transform.default_config(),
        json!({ "mode": "slug", "prefix": "" })
    );
    assert_eq!(set.descriptors().len(), 2);
    // The registry sees them next to the built-ins, and the validator too.
    let registry = registry(Limits::default(), FsPolicy::default(), &[TEXT_TOOLS]);
    assert!(registry.describe("plugin.text-tools.post").is_some());
    assert!(registry.describe("trigger.manual").is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_the_example_plugin() {
    let registry = registry(Limits::default(), FsPolicy::default(), &[TEXT_TOOLS]);
    let ran = run_node(
        &registry,
        "plugin.text-tools.transform",
        json!({ "mode": "slug", "prefix": "/posts/" }),
        json!("Hello, Plugin World!"),
    )
    .await;
    assert_eq!(out(&ran), "/posts/hello-plugin-world");
    assert_eq!(ran.logs, ["slug: 20 → 18 characters"]);

    let ran = run_node(
        &registry,
        "plugin.text-tools.transform",
        json!({ "mode": "words", "prefix": "" }),
        json!("one two  three"),
    )
    .await;
    assert_eq!(out(&ran), &json!(3));

    let ran = run_node(
        &registry,
        "plugin.text-tools.transform",
        json!({ "mode": "shout", "prefix": "" }),
        json!("x"),
    )
    .await;
    assert_eq!(err(&ran), "unknown mode `shout`");
}

/// Replies with the request's Authorization header and body, as JSON.
async fn echo_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = vec![0; 16384];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            let auth = request
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .starts_with("authorization:")
                        .then(|| l[14..].trim().to_string())
                })
                .unwrap_or_default();
            let sent = request.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
            let body = json!({ "auth": auth, "sent": sent }).to_string();
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nx-echo: {auth}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    format!("http://{addr}/echo")
}

/// `http-fetch` goes through the named connection: the host adds the auth
/// header, the guest only ever sees it masked, and the trace never has it.
#[tokio::test(flavor = "multi_thread")]
async fn http_goes_through_a_connection_and_the_secret_stays_host_side() {
    let url = echo_server().await;
    let registry = Arc::new(registry(
        Limits::default(),
        FsPolicy::default(),
        &[TEXT_TOOLS, MISBEHAVE],
    ));

    // The example's Post text node.
    let ran = run_node(
        &registry,
        "plugin.text-tools.post",
        json!({ "connection": "api", "url": url }),
        json!("hi"),
    )
    .await;
    let reply = out(&ran);
    assert_eq!(reply["status"], 200);
    assert_eq!(reply["body"]["sent"], r#"{"text":"hi"}"#);
    // The server saw the real header; the guest got it masked.
    assert_eq!(reply["body"]["auth"], "Bearer ••••••");
    assert!(!reply.to_string().contains(SECRET));

    // Through the engine: the run's events (what the UI streams and the
    // trace records) never hold the value, though the guest logged and
    // output everything it saw.
    let wf: Workflow = serde_json::from_value(json!({
        "id": "fetch", "name": "Fetch",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "position": { "x": 0, "y": 0 }, "config": {} },
            { "id": "fetch", "kind": "plugin.misbehave.fetch", "position": { "x": 0, "y": 0 },
              "config": { "path": "", "connection": "api", "url": url } },
            { "id": "show", "kind": "output.display", "position": { "x": 0, "y": 0 }, "config": {} }
        ],
        "edges": [
            { "id": "e1", "source": "start", "sourcePort": "out", "target": "fetch", "targetPort": "in" },
            { "id": "e2", "source": "fetch", "sourcePort": "out", "target": "show", "targetPort": "in" }
        ]
    }))
    .unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let engine = Engine::new(registry.clone());
    let handle = engine
        .start(
            &wf,
            json!({}),
            Arc::new(move |e: RunEvent| sink.lock().unwrap().push(e)),
        )
        .unwrap();
    let status = handle.wait().await;
    let streamed = serde_json::to_string(&*events.lock().unwrap()).unwrap();
    assert_eq!(status, flow_core::run::RunStatus::Succeeded, "{streamed}");
    assert!(streamed.contains("got 200"), "{streamed}");
    assert!(streamed.contains("Bearer ••••••"), "{streamed}");
    assert!(!streamed.contains(SECRET), "secret leaked: {streamed}");

    // No connection, an unknown one, or a host the connection doesn't allow.
    for (connection, url, expected) in [
        ("", url.as_str(), "choose a connection"),
        ("nope", url.as_str(), "no connection named `nope`"),
        (
            "other",
            url.as_str(),
            "may only be sent to api.example.com, not `127.0.0.1`",
        ),
        ("api", "file:///etc/passwd", "only http and https"),
    ] {
        let ran = run_node(
            &registry,
            "plugin.misbehave.fetch",
            json!({ "connection": connection, "url": url }),
            Value::Null,
        )
        .await;
        assert!(err(&ran).contains(expected), "{}", err(&ran));
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "flow-plugins-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn files_stay_inside_the_fs_policy() {
    let root = scratch("fs");
    let outside = scratch("fs-outside");
    std::fs::write(root.join("note.txt"), "inside").unwrap();
    std::fs::write(outside.join("secret.txt"), "outside").unwrap();
    let registry = registry(Limits::default(), FsPolicy::sandbox(&root), &[MISBEHAVE]);
    let read = |path: String| {
        let registry = &registry;
        async move {
            run_node(
                registry,
                "plugin.misbehave.read",
                json!({ "path": path }),
                Value::Null,
            )
            .await
        }
    };

    assert_eq!(out(&read("note.txt".into()).await), "inside");
    let ran = read(outside.join("secret.txt").display().to_string()).await;
    assert!(err(&ran).contains("outside"), "{}", err(&ran));
    let ran = read("../secret.txt".into()).await;
    assert!(err(&ran).contains(".."), "{}", err(&ran));
    let ran = read("/etc/hosts".into()).await;
    assert!(!ran.result.is_ok(), "read /etc/hosts");

    let ran = run_node(
        &registry,
        "plugin.misbehave.write",
        json!({ "path": "out/new.txt" }),
        json!("written"),
    )
    .await;
    assert_eq!(out(&ran), true);
    assert_eq!(
        std::fs::read_to_string(root.join("out/new.txt")).unwrap(),
        "written"
    );
    let ran = run_node(
        &registry,
        "plugin.misbehave.write",
        json!({ "path": outside.join("x.txt").display().to_string() }),
        json!("nope"),
    )
    .await;
    assert!(err(&ran).contains("outside"), "{}", err(&ran));
    assert!(!outside.join("x.txt").exists());

    // With no folders allowed (the default), nothing is readable.
    let closed = registry_closed();
    let ran = run_node(
        &closed,
        "plugin.misbehave.read",
        json!({ "path": "note.txt" }),
        Value::Null,
    )
    .await;
    assert!(ran.result.is_err());
}

fn registry_closed() -> Registry {
    registry(Limits::default(), FsPolicy::default(), &[MISBEHAVE])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_time_limit_stops_an_infinite_loop() {
    let limits = Limits {
        time: Duration::from_millis(300),
        ..Limits::default()
    };
    let registry = registry(limits, FsPolicy::default(), &[MISBEHAVE]);
    let started = Instant::now();
    let ran = run_node(&registry, "plugin.misbehave.spin", json!({}), Value::Null).await;
    assert!(err(&ran).contains("0.3 s time limit"), "{}", err(&ran));
    assert!(started.elapsed() < Duration::from_secs(5));

    // Cancelling the run stops it too, well before the time limit.
    let registry = registry_closed();
    let cancel = CancellationToken::new();
    let stopper = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        stopper.cancel();
    });
    let started = Instant::now();
    let ran = run_with(
        &registry,
        "plugin.misbehave.spin",
        json!({}),
        Value::Null,
        cancel,
    )
    .await;
    assert_eq!(err(&ran), "the plugin was stopped");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread")]
async fn misbehaving_plugins_fail_their_node_and_nothing_else() {
    let registry = registry_closed();
    let ran = run_node(&registry, "plugin.misbehave.trap", json!({}), Value::Null).await;
    assert!(err(&ran).starts_with("the plugin crashed"), "{}", err(&ran));

    let ran = run_node(&registry, "plugin.misbehave.hog", json!({}), Value::Null).await;
    assert_eq!(
        err(&ran),
        "the plugin used more than its 64 MiB memory limit"
    );

    let ran = run_node(&registry, "plugin.misbehave.flood", json!({}), Value::Null).await;
    assert_eq!(err(&ran), "the plugin's outputs are larger than 8 MiB");

    let ran = run_node(
        &registry,
        "plugin.misbehave.bad-port",
        json!({}),
        Value::Null,
    )
    .await;
    assert!(err(&ran).contains("`nope`, which isn't one of this node's outputs"));

    // Each run gets a fresh instance: the plugin still works afterwards.
    let ran = run_node(
        &registry,
        "plugin.misbehave.echo",
        json!({ "a": 1 }),
        json!([1, 2]),
    )
    .await;
    assert_eq!(out(&ran), &json!({ "config": { "a": 1 }, "input": [1, 2] }));
}

#[test]
fn invalid_plugins_are_rejected() {
    let set = PluginSet::new(host(Limits::default()), None);
    let e = set.install(BAD_DESCRIPTOR).unwrap_err();
    assert!(
        e.contains("node `broken`: the config schema must be an object schema"),
        "{e}"
    );
    assert!(e.contains("needs at least one input"), "{e}");
    let e = set.install(b"\0asm not really").unwrap_err();
    assert!(e.starts_with("not a Minicoder plugin"), "{e}");
    let e = set.install(b"hello").unwrap_err();
    assert!(e.starts_with("not a Minicoder plugin"), "{e}");
    assert!(set.list().is_empty());
}

#[test]
fn a_plugin_folder_persists_installs_and_lists_failures() {
    let dir = scratch("set");
    std::fs::write(dir.join("broken.wasm"), b"junk").unwrap();
    let set = PluginSet::new(host(Limits::default()), Some(dir.clone()));
    set.reload();
    let list = set.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "broken");
    assert!(
        list[0]
            .error
            .as_deref()
            .unwrap()
            .starts_with("not a Minicoder plugin")
    );
    assert!(set.descriptors().is_empty());

    let info = set.install(TEXT_TOOLS).unwrap();
    assert_eq!(info.file, "text-tools.wasm");
    assert!(dir.join("text-tools.wasm").exists());
    // Installing again replaces it.
    set.install(TEXT_TOOLS).unwrap();

    let again = PluginSet::new(host(Limits::default()), Some(dir.clone()));
    again.reload();
    let ids: Vec<_> = again.list().into_iter().map(|p| p.id).collect();
    assert_eq!(ids, ["broken", "text-tools"]);
    assert_eq!(again.descriptors().len(), 2);

    again.remove("text-tools").unwrap();
    again.remove("broken").unwrap();
    assert!(!dir.join("text-tools.wasm").exists());
    assert!(!dir.join("broken.wasm").exists());
    assert!(again.list().is_empty());
    assert!(
        again
            .remove("text-tools")
            .unwrap_err()
            .contains("no plugin")
    );
}
