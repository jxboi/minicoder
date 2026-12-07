use super::*;
use flow_ai::Ai;
use flow_engine::Engine;
use flow_runtime::Runtime;
use serde_json::{Value, json};
use tauri::test::{INVOKE_KEY, get_ipc_response, mock_builder, mock_context, noop_assets};
use tauri::webview::InvokeRequest;

fn call(
    webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    args: Value,
) -> Result<Value, Value> {
    get_ipc_response(
        webview,
        InvokeRequest {
            cmd: cmd.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "tauri://localhost".parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        },
    )
    .map(|b| b.deserialize::<Value>().unwrap())
}

/// The UI's whole persistence round trip, through real IPC
/// deserialization (camelCase args, the Workflow wire shape).
/// An app with the store, engine and trigger hub, in memory.
fn app_with_triggers() -> (tauri::App<tauri::test::MockRuntime>, Db) {
    let app = with_commands(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let ai = AiState {
        ai: Arc::new(Ai::offline()),
        settings_path: None,
    };
    let vault = Vault(Arc::new(flow_ai::MemoryKeys::default()));
    let (db, triggers) = manage_services(
        app.handle(),
        Store::open_in_memory().unwrap(),
        ai,
        vault,
        None,
    );
    app.manage(triggers);
    (app, db)
}

#[test]
fn outlook_connect_starts_and_cancels_over_ipc() {
    let (app, _) = app_with_triggers();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let sign_in = call(
        &webview,
        "outlook_connect",
        json!({ "clientId": "test-client" }),
    )
    .unwrap();
    assert!(sign_in["url"].as_str().unwrap().contains("code_challenge="));

    let args = json!({ "id": sign_in["id"] });
    call(&webview, "outlook_connect_cancel", args.clone()).unwrap();
    let error = call(&webview, "outlook_connect_wait", args).unwrap_err();
    assert_eq!(error, json!("the sign-in was cancelled"));
}

#[test]
fn workflow_commands_round_trip_over_ipc() {
    let (app, _) = app_with_triggers();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let catalog = call(&webview, "node_catalog", json!({})).unwrap();
    assert!(catalog[0]["configSchema"]["properties"].is_object());

    let wf = call(&webview, "workflow_create", json!({ "name": "Digest" })).unwrap();
    let id = wf["id"].as_str().unwrap().to_string();
    let saved = json!({
        "id": id,
        "name": "Digest",
        "nodes": [
            { "id": "a", "kind": "trigger.manual", "position": { "x": 0.0, "y": 0.0 }, "config": {} },
            { "id": "b", "kind": "output.display", "label": "Show", "position": { "x": 300.0, "y": 20.5 }, "config": { "title": "Hi" } }
        ],
        "edges": [{ "id": "e", "source": "a", "sourcePort": "out", "target": "b", "targetPort": "in" }],
        "frames": [{ "id": "f", "title": "Inputs", "color": "blue", "position": { "x": -20.0, "y": -40.0 }, "width": 400.0, "height": 240.0 }]
    });
    call(&webview, "workflow_save", json!({ "workflow": saved })).unwrap();
    call(
        &webview,
        "workflow_rename",
        json!({ "id": id, "name": "Daily digest" }),
    )
    .unwrap();

    let loaded = call(&webview, "workflow_load", json!({ "id": id })).unwrap();
    assert_eq!(loaded["name"], "Daily digest");
    assert_eq!(loaded["nodes"], saved["nodes"]);
    assert_eq!(loaded["edges"], saved["edges"]);
    assert_eq!(loaded["frames"], saved["frames"]);

    let list = call(&webview, "workflow_list", json!({})).unwrap();
    assert_eq!(list[0]["nodeCount"], 2);

    call(&webview, "workflow_delete", json!({ "id": id })).unwrap();
    let err = call(&webview, "workflow_load", json!({ "id": id })).unwrap_err();
    assert!(err.as_str().unwrap().contains("not found"), "{err}");

    let ended = call(&webview, "cancel_run", json!({ "runId": "nope" })).unwrap();
    assert_eq!(ended, json!(false));

    let runs = call(&webview, "run_list", json!({ "workflowId": id })).unwrap();
    assert_eq!(runs, json!([]));
    let err = call(&webview, "run_load", json!({ "id": "nope" })).unwrap_err();
    assert!(err.as_str().unwrap().contains("not found"), "{err}");
}

/// Triggers over IPC: enable a webhook workflow, call it over HTTP, and
/// find the run in the history with its trigger; edits and disabling
/// reach the hub; the switch is saved with the workflow.
#[test]
fn trigger_commands_over_ipc() {
    use std::io::{Read, Write};
    let (app, db) = app_with_triggers();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    call(
        &webview,
        "trigger_save_settings",
        json!({ "settings": { "webhookPort": 0 } }),
    )
    .unwrap();
    assert_eq!(
        call(&webview, "trigger_settings", json!({})).unwrap()["webhookPort"],
        0
    );

    let wf = call(&webview, "workflow_create", json!({ "name": "Hook" })).unwrap();
    let id = wf["id"].as_str().unwrap().to_string();
    let err = call(&webview, "triggers_enable", json!({ "workflowId": id })).unwrap_err();
    assert!(err.as_str().unwrap().contains("no Schedule"), "{err}");

    let graph = |template: &str| {
        json!({
            "id": id, "name": "Hook",
            "nodes": [
                { "id": "hook", "kind": "trigger.webhook", "position": { "x": 0.0, "y": 0.0 }, "config": { "path": "ipc-test" } },
                { "id": "t", "kind": "data.transform", "position": { "x": 0.0, "y": 0.0 }, "config": { "template": template } }
            ],
            "edges": [{ "id": "e", "source": "hook", "sourcePort": "out", "target": "t", "targetPort": "in" }]
        })
    };
    call(
        &webview,
        "workflow_save",
        json!({ "workflow": graph("{{ input.body.n }}") }),
    )
    .unwrap();
    let status = call(&webview, "triggers_enable", json!({ "workflowId": id })).unwrap();
    assert_eq!(status["enabled"], true);
    let url = status["triggers"][0]["url"].as_str().unwrap().to_string();
    assert!(url.ends_with("/hooks/ipc-test"), "{url}");
    assert_eq!(db.with(|s| s.triggers_enabled()).unwrap(), [id.as_str()]);
    let list = call(&webview, "workflow_list", json!({})).unwrap();
    assert_eq!(list[0]["triggersEnabled"], true);

    // An edit while enabled reaches the hub.
    call(
        &webview,
        "workflow_save",
        json!({ "workflow": graph("n={{ input.body.n }}") }),
    )
    .unwrap();

    let port: u16 = url
        .split(':')
        .nth(2)
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let body = r#"{"n": 5}"#;
    write!(
        stream,
        "POST /hooks/ipc-test HTTP/1.1\r\nhost: x\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 202"), "{reply}");

    let mut runs = Value::Null;
    for _ in 0..100 {
        runs = call(&webview, "run_list", json!({ "workflowId": id })).unwrap();
        // History shows the run as it goes (checkpoints); wait for the end.
        if runs[0]["status"] == "succeeded" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(runs[0]["trigger"]["kind"], "trigger.webhook");
    assert_eq!(runs[0]["trigger"]["detail"], "POST /hooks/ipc-test");
    let run = call(&webview, "run_load", json!({ "id": runs[0]["id"] })).unwrap();
    assert_eq!(run["nodes"]["t"]["outputs"]["out"], "n=5");

    let all = call(&webview, "triggers_status", json!({})).unwrap();
    assert_eq!(all[0]["triggers"][0]["fired"], 1);
    let preview = call(
        &webview,
        "trigger_preview",
        json!({ "workflowId": id, "kind": "trigger.schedule", "config": { "cron": "bad" } }),
    )
    .unwrap();
    assert!(preview["error"].as_str().unwrap().contains("Invalid cron"));

    let off = call(&webview, "triggers_disable", json!({ "workflowId": id })).unwrap();
    assert_eq!(off["enabled"], false);
    assert!(db.with(|s| s.triggers_enabled()).unwrap().is_empty());
    assert_eq!(
        call(&webview, "triggers_status", json!({})).unwrap(),
        json!([])
    );
}

/// Keys go in, only `hasKey` comes out; settings round-trip.
#[test]
fn ai_commands_never_return_keys() {
    let ai = AiState::load(None, Arc::new(flow_ai::MemoryKeys::default()));
    let app = with_commands(mock_builder())
        .manage(ai)
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let before = call(&webview, "ai_providers", json!({})).unwrap();
    assert_eq!(before[0]["provider"], "openrouter");
    assert_eq!(before[0]["hasKey"], false);
    assert_eq!(before[3]["provider"], "ollama");
    assert_eq!(before[3]["needsKey"], false);

    let after = call(
        &webview,
        "ai_set_key",
        json!({ "provider": "openrouter", "key": "sk-or-secret" }),
    )
    .unwrap();
    assert_eq!(after[0]["hasKey"], true);
    assert!(!after.to_string().contains("sk-or-secret"));

    let cleared = call(
        &webview,
        "ai_clear_key",
        json!({ "provider": "openrouter" }),
    )
    .unwrap();
    assert_eq!(cleared[0]["hasKey"], false);
    assert!(call(&webview, "ai_clear_key", json!({ "provider": "x" })).is_err());

    let mut settings = call(&webview, "ai_settings", json!({})).unwrap();
    assert_eq!(settings["defaultProvider"], "openrouter");
    assert_eq!(settings["openrouterModel"], "anthropic/claude-sonnet-5.5");
    settings["defaultProvider"] = json!("ollama");
    settings["ollamaUrl"] = json!("http://10.0.0.2:11434");
    call(
        &webview,
        "ai_save_settings",
        json!({ "settings": settings }),
    )
    .unwrap();
    let saved = call(&webview, "ai_settings", json!({})).unwrap();
    assert_eq!(saved["defaultProvider"], "ollama");
    assert_eq!(saved["ollamaUrl"], "http://10.0.0.2:11434");
}
/// Copilot commands over IPC: typed errors (a missing key is its own
/// kind, so the UI can offer to add one) and scripted model replies.
#[test]
fn copilot_commands_over_ipc() {
    let build = |ai: Arc<Ai>| {
        let app = with_commands(mock_builder())
            .manage(CopilotState(flow_copilot::Copilot::new(ai)))
            .build(mock_context(noop_assets()))
            .unwrap();
        tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap()
    };
    let workflow = json!({
        "id": "wf", "name": "W",
        "nodes": [
            { "id": "a", "kind": "trigger.manual", "position": { "x": 0.0, "y": 0.0 }, "config": {} },
            { "id": "b", "kind": "output.display", "label": "Show", "position": { "x": 0.0, "y": 0.0 }, "config": { "format": "loud" } }
        ],
        "edges": [{ "id": "e", "source": "a", "sourcePort": "out", "target": "b", "targetPort": "in" }]
    });

    let offline = build(Arc::new(Ai::offline()));
    let issues = call(
        &offline,
        "copilot_validate",
        json!({ "workflow": workflow }),
    )
    .unwrap();
    assert_eq!(issues[0]["node"], "b");
    assert!(
        issues[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("“Show”: setting `format`")
    );
    let err = call(
        &offline,
        "copilot_explain",
        json!({ "workflow": workflow, "nodeId": "b" }),
    )
    .unwrap_err();
    assert_eq!(err["kind"], "missingKey");
    assert_eq!(err["provider"], "openrouter");

    let scripted = flow_ai::testing::Scripted::new().text("Shows the input.");
    let online = build(Arc::new(Ai::with_provider(Arc::new(scripted))));
    let text = call(
        &online,
        "copilot_explain",
        json!({ "workflow": workflow, "nodeId": "b" }),
    )
    .unwrap();
    assert_eq!(text, "Shows the input.");

    let mut terminal = workflow;
    terminal["nodes"][1]["kind"] = json!("output.write_file");
    terminal["nodes"][1]["config"] = json!({});
    let err = call(
        &online,
        "copilot_suggest",
        json!({ "workflow": terminal, "nodeId": "b" }),
    )
    .unwrap_err();
    assert_eq!(err["kind"], "badRequest");
}

/// Connections: values go in, only `hasValue` comes out; metadata is
/// validated, and names stay unique.
#[test]
fn connection_commands_never_return_values() {
    let (app, db) = app_with_triggers();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    assert_eq!(
        call(&webview, "connection_list", json!({})).unwrap(),
        json!([])
    );
    let created = call(
        &webview,
        "connection_create",
        json!({
            "name": "github",
            "kind": "bearer",
            "header": null,
            "hostAllowlist": [" API.github.com ", ""],
            "value": "ghp_value_123",
        }),
    )
    .unwrap();
    assert!(!created.to_string().contains("ghp_value_123"));
    assert_eq!(created[0]["name"], "github");
    assert_eq!(created[0]["hostAllowlist"], json!(["api.github.com"]));
    assert_eq!(created[0]["hasValue"], true);
    let id = created[0]["id"].as_str().unwrap().to_string();
    // SQLite holds metadata only.
    let stored = db.with(|s| s.connection(&id)).unwrap();
    assert!(!format!("{stored:?}").contains("ghp_value_123"));

    let bad = call(
        &webview,
        "connection_create",
        json!({ "name": "github", "kind": "bearer", "hostAllowlist": ["x.io"], "value": "v" }),
    );
    assert!(
        bad.unwrap_err()
            .as_str()
            .unwrap()
            .contains("already a connection")
    );
    let bad = call(
        &webview,
        "connection_create",
        json!({ "name": "no hosts", "kind": "bearer", "hostAllowlist": [], "value": "v" }),
    );
    assert!(bad.is_err());

    // Updating without a value keeps the stored one.
    let mut edited = created[0].clone();
    edited["hostAllowlist"] = json!(["api.github.com", "uploads.github.com"]);
    let updated = call(
        &webview,
        "connection_update",
        json!({ "connection": edited, "value": null }),
    )
    .unwrap();
    assert_eq!(updated[0]["hostAllowlist"].as_array().unwrap().len(), 2);
    assert_eq!(updated[0]["hasValue"], true);

    let gone = call(&webview, "connection_delete", json!({ "id": id })).unwrap();
    assert_eq!(gone, json!([]));
}

/// Phase 5's "done when", on the app's own SQLite store: a run paused on
/// an approval is saved, the app quits (its tokio runtime is dropped, which
/// ends the run's task mid-wait), and a new app on the same database file
/// picks it up and finishes it once approved.
#[test]
fn a_paused_run_survives_quitting_the_app() {
    use flow_core::run::{NodeStatus, RunStatus};
    use flow_core::{Answer, Edge, Node, Position, Workflow};
    use flow_nodes::kinds::{APPROVE, DISPLAY, MANUAL};
    use flow_runtime::{RunHistory, RunRequest};

    let path = std::env::temp_dir().join(format!(
        "minicoder-restart-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let node = |id: &str, kind: &str, config: Value| Node {
        id: id.into(),
        kind: kind.into(),
        label: None,
        position: Position { x: 0.0, y: 0.0 },
        config,
        pinned: None,
    };
    let edge = |source: &str, port: &str, target: &str| Edge {
        id: format!("{source}-{target}"),
        source: source.into(),
        source_port: port.into(),
        target: target.into(),
        target_port: "in".into(),
    };
    let workflow = Workflow {
        id: "wf-refund".into(),
        name: "Refund".into(),
        nodes: vec![
            node("start", MANUAL, json!({})),
            node(
                "ok",
                APPROVE,
                json!({ "message": "Refund {{ input.amount }}?", "options": ["Approve", "Reject"] }),
            ),
            node("done", DISPLAY, json!({})),
        ],
        edges: vec![
            edge("start", "out", "ok"),
            edge("ok", "choice:Approve", "done"),
        ],
        frames: Vec::new(),
    };
    // One app session: a store on `path`, a runtime, its own tokio runtime.
    fn session<T>(path: &std::path::Path, f: impl AsyncFnOnce(Runtime, Db) -> T) -> T {
        let db = Db::new(Store::open(path).unwrap());
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f(Runtime::new(Engine::builtin(), Arc::new(db.clone())), db))
    }
    async fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
        for _ in 0..1000 {
            if let Some(v) = f() {
                return v;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("timed out");
    }

    let run_id = session(&path, async |runtime, db| {
        let started = runtime
            .start(
                RunRequest::new(workflow, json!({ "amount": 120 })),
                Arc::new(|_| {}),
            )
            .unwrap();
        let id = started.run_id.clone();
        until(|| db.load_run(&id).filter(|r| r.status == RunStatus::Waiting)).await;
        id
    });

    let summary = Db::new(Store::open(&path).unwrap())
        .with(|s| s.list_runs("wf-refund"))
        .unwrap();
    assert_eq!(
        summary[0].status,
        RunStatus::Waiting,
        "history shows it paused"
    );

    session(&path, async |runtime, db| {
        assert_eq!(
            runtime.restore(Arc::new(|_| {})),
            std::slice::from_ref(&run_id)
        );
        let (_, wait) = until(|| runtime.waits().open().into_iter().next()).await;
        assert_eq!(wait.message, "Refund 120?");
        let answer = Answer {
            choice: Some("Approve".into()),
            comment: None,
            via: "preview".into(),
            data: Value::Null,
        };
        runtime
            .answer(&run_id, "ok", answer, Arc::new(|_| {}))
            .unwrap();
        let done = until(|| db.load_run(&run_id).filter(|r| r.status.is_finished())).await;
        assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.error);
        assert_eq!(done.nodes["done"].status, NodeStatus::Done);
        assert!(db.unfinished_runs().is_empty());
    });
    let _ = std::fs::remove_file(&path);
}

/// Published routines over IPC: publish refuses what can't run, then
/// publish, pause, resume and unpublish a schedule; Live and the runner
/// (no data folder: supervision is off, and nothing touches launchd).
#[test]
fn routine_commands_over_ipc() {
    let (app, _) = app_with_triggers();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let wf = call(&webview, "workflow_create", json!({ "name": "Pulse" })).unwrap();
    let id = wf["id"].as_str().unwrap().to_string();
    let err = call(&webview, "routine_publish", json!({ "workflowId": id })).unwrap_err();
    assert!(err.as_str().unwrap().contains("no Schedule"), "{err}");

    let graph = json!({
        "id": id, "name": "Pulse",
        "nodes": [
            { "id": "clock", "kind": "trigger.schedule", "position": { "x": 0.0, "y": 0.0 }, "config": { "cron": "0 9 * * *", "timezone": "UTC" } },
            { "id": "show", "kind": "output.display", "position": { "x": 0.0, "y": 0.0 }, "config": {} }
        ],
        "edges": [{ "id": "e", "source": "clock", "sourcePort": "out", "target": "show", "targetPort": "in" }]
    });
    call(&webview, "workflow_save", json!({ "workflow": graph })).unwrap();
    let published = call(&webview, "routine_publish", json!({ "workflowId": id })).unwrap();
    assert_eq!(published["published"], true);
    let live = &published["status"];
    assert_eq!(live["revision"]["number"], 1);
    assert_eq!(live["runner"]["agent"]["state"], "unsupported");
    let paused = call(&webview, "routine_pause", json!({ "workflowId": id })).unwrap();
    assert!(paused["pausedAt"].is_number());
    let resumed = call(&webview, "routine_resume", json!({ "workflowId": id })).unwrap();
    assert!(resumed["nextRun"].is_number());
    let status = call(&webview, "routine_status", json!({ "workflowId": id })).unwrap();
    assert_eq!(status["unpublishedEdits"], false);
    assert_eq!(
        call(&webview, "routine_list", json!({})).unwrap()[0]["workflowId"],
        id.as_str()
    );
    assert_eq!(
        call(&webview, "routine_history", json!({ "workflowId": id })).unwrap(),
        json!([])
    );
    assert_eq!(
        call(&webview, "runner_status", json!({})).unwrap()["online"],
        false
    );
    call(&webview, "runner_repair", json!({})).unwrap();
    assert!(call(&webview, "routine_rerun", json!({ "runId": "nope" })).is_err());
    let gone = call(&webview, "routine_unpublish", json!({ "workflowId": id })).unwrap();
    assert!(gone.get("revision").is_none());

    // Saved tests (Phase 6): none yet, and a missing run can't be saved.
    assert_eq!(
        call(&webview, "test_list", json!({ "workflowId": id })).unwrap(),
        json!([])
    );
    let report = call(
        &webview,
        "test_run",
        json!({ "workflowId": id, "testIds": null }),
    )
    .unwrap();
    assert_eq!(
        (report["passed"].as_u64(), report["failed"].as_u64()),
        (Some(0), Some(0))
    );
    assert!(call(&webview, "test_capture", json!({ "runId": "nope" })).is_err());
    assert!(call(&webview, "test_delete", json!({ "testId": "nope" })).is_err());
}
