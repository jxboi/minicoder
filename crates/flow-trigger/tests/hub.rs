//! The hub end to end: a webhook round trip over real HTTP, a file watch on
//! a temp folder, and a schedule on tokio's paused clock, each ending in a
//! recorded run with its trigger source.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::TimeZone;
use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::{Engine, RunRecord, RunStatus, RunSummary};
use flow_trigger::testing::PausedClock;
use flow_trigger::{TriggerHost, TriggerHub, TriggerSettings, TriggerState, WorkflowTriggers};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;

#[derive(Default)]
struct Host {
    runs: Mutex<Vec<RunRecord>>,
    statuses: Mutex<Vec<WorkflowTriggers>>,
    ran: Notify,
}

impl TriggerHost for Host {
    fn run_finished(&self, record: &RunRecord) {
        self.runs.lock().unwrap().push(record.clone());
        self.ran.notify_waiters();
    }
    fn status_changed(&self, status: &WorkflowTriggers) {
        self.statuses.lock().unwrap().push(status.clone());
    }
}

impl Host {
    async fn wait_for_runs(&self, n: usize, within: Duration) -> Vec<RunRecord> {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            let notified = self.ran.notified();
            if self.runs.lock().unwrap().len() >= n {
                return self.runs.lock().unwrap().clone();
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.runs.lock().unwrap().clone();
            }
        }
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

fn wire(source: &str, target: &str) -> Edge {
    Edge {
        id: format!("{source}->{target}"),
        source: source.into(),
        source_port: "out".into(),
        target: target.into(),
        target_port: "in".into(),
    }
}

/// trigger → transform(template) → display
fn workflow(id: &str, trigger: Node, template: &str) -> Workflow {
    let t = trigger.id.clone();
    Workflow {
        id: id.into(),
        name: id.into(),
        nodes: vec![
            trigger,
            node("shape", "data.transform", json!({ "template": template })),
            node("show", "output.display", json!({ "title": "Result" })),
            // A second trigger, which a webhook-started run must skip.
            node("form", "trigger.manual", json!({})),
        ],
        edges: vec![wire(&t, "shape"), wire("shape", "show")],
        frames: Vec::new(),
    }
}

fn hub(host: &Arc<Host>) -> TriggerHub {
    TriggerHub::new(
        Engine::builtin(),
        host.clone(),
        TriggerSettings { webhook_port: 0 },
    )
}

/// A raw HTTP/1.1 request; returns (status, body).
async fn http(port: u16, request: String) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let status = text[9..12].parse().unwrap();
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("");
    (
        status,
        serde_json::from_str(body).unwrap_or(Value::String(body.into())),
    )
}

fn post(path: &str, headers: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn webhook_round_trip_runs_the_workflow_and_records_it() {
    let host = Arc::new(Host::default());
    let hub = hub(&host);
    let wf = workflow(
        "wf-hook",
        node(
            "hook",
            "trigger.webhook",
            json!({ "method": "POST", "path": "orders", "secret": "s3cret", "respond": "after run" }),
        ),
        "Order {{ input.body.id }} for {{ input.query.shop }}",
    );
    let status = hub.enable(wf.clone(), &[]).await.unwrap();
    let hook = &status.triggers[0];
    assert_eq!(hook.state, TriggerState::Active, "{:?}", hook.error);
    let port = hub.webhook_port().await.unwrap();
    assert_eq!(
        hook.url.as_deref(),
        Some(format!("http://127.0.0.1:{port}/hooks/orders").as_str())
    );

    // Wrong secret, wrong method, unknown path.
    let (code, _) = http(
        port,
        post("/hooks/orders", "x-webhook-secret: nope\r\n", "{}"),
    )
    .await;
    assert_eq!(code, 401);
    let (code, _) = http(
        port,
        "GET /hooks/orders HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n".into(),
    )
    .await;
    assert_eq!(code, 405);
    let (code, _) = http(port, post("/hooks/elsewhere", "", "{}")).await;
    assert_eq!(code, 404);
    assert!(host.runs.lock().unwrap().is_empty());

    // The real thing: "after run" answers with the Display output.
    let (code, reply) = http(
        port,
        post(
            "/hooks/orders?shop=north",
            "x-webhook-secret: s3cret\r\n",
            r#"{"id": 42}"#,
        ),
    )
    .await;
    assert_eq!(code, 200, "{reply}");
    assert_eq!(reply["status"], "succeeded");
    assert_eq!(reply["outputs"][0]["value"], "Order 42 for north");

    let runs = host.wait_for_runs(1, Duration::from_secs(5)).await;
    let run = &runs[0];
    assert_eq!(run.id, reply["runId"]);
    let trigger = run.trigger.as_ref().unwrap();
    assert_eq!(
        (trigger.kind.as_str(), trigger.node.as_str()),
        ("trigger.webhook", "hook")
    );
    assert_eq!(trigger.detail, "POST /hooks/orders");
    assert_eq!(run.input["body"], json!({ "id": 42 }));
    assert!(
        run.input["headers"].get("x-webhook-secret").is_none(),
        "secret kept out of history"
    );
    assert_eq!(run.nodes["form"].status, flow_engine::NodeStatus::Skipped);
    assert_eq!(run.summary().trigger, run.trigger);

    let after = hub.status("wf-hook");
    assert_eq!(after.triggers[0].fired, 1);
    assert_eq!(after.triggers[0].last_run.as_deref(), Some(run.id.as_str()));

    // An edit that keeps the trigger as is: no restart, runs use the new graph.
    let mut edited = wf.clone();
    edited.nodes[1].config = json!({ "template": "v2 {{ input.body.id }}" });
    hub.update(&edited).await;
    assert_eq!(hub.webhook_port().await, Some(port));
    let (code, reply) = http(
        port,
        post(
            "/hooks/orders",
            "x-webhook-secret: s3cret\r\n",
            r#"{"id": 7}"#,
        ),
    )
    .await;
    assert_eq!(
        (code, reply["outputs"][0]["value"].clone()),
        (200, json!("v2 7"))
    );

    // Immediate mode with a custom reply.
    let mut quick = edited.clone();
    quick.nodes[0].config =
        json!({ "path": "orders", "responseStatus": 201, "responseBody": "queued {{ runId }}" });
    hub.update(&quick).await;
    let port = hub.webhook_port().await.unwrap();
    let (code, reply) = http(port, post("/hooks/orders", "", "plain text")).await;
    assert_eq!(code, 201);
    assert!(reply.as_str().unwrap().starts_with("queued "), "{reply}");
    let runs = host.wait_for_runs(3, Duration::from_secs(5)).await;
    assert_eq!(runs[2].input["body"], "plain text");

    // A second workflow can't take the same path.
    let other = workflow(
        "wf-other",
        node("hook", "trigger.webhook", json!({ "path": "orders" })),
        "x",
    );
    let clash = hub.enable(other, &[]).await.unwrap();
    assert_eq!(clash.triggers[0].state, TriggerState::Error);
    assert!(
        clash.triggers[0]
            .error
            .as_deref()
            .unwrap()
            .contains("already used")
    );
    hub.disable("wf-other").await;

    // Disabled: the server stops once no webhook is left.
    let off = hub.disable("wf-hook").await;
    assert!(!off.enabled);
    assert_eq!(hub.webhook_port().await, None);
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
    assert!(!host.statuses.lock().unwrap().last().unwrap().enabled);
}

#[tokio::test(flavor = "multi_thread")]
async fn file_watcher_runs_once_per_debounced_batch() {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("flow-trigger-watch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let host = Arc::new(Host::default());
    let hub = hub(&host);
    let wf = workflow(
        "wf-files",
        node(
            "watch",
            "trigger.file_watch",
            json!({ "folder": dir.display().to_string(), "pattern": "*.txt", "debounceMs": 300 }),
        ),
        "{{ input.count }}: {{ input.name }}",
    );
    let status = hub.enable(wf, &[]).await.unwrap();
    assert_eq!(
        status.triggers[0].state,
        TriggerState::Active,
        "{:?}",
        status.triggers[0].error
    );
    // FSEvents needs a moment before it reports changes.
    tokio::time::sleep(Duration::from_millis(500)).await;

    std::fs::write(dir.join("notes.txt"), "hello").unwrap();
    std::fs::write(dir.join("ignored.md"), "nope").unwrap();
    let runs = host.wait_for_runs(1, Duration::from_secs(10)).await;
    assert_eq!(runs.len(), 1, "one run for the batch");
    let run = &runs[0];
    assert_eq!(run.input["kind"], "create");
    assert_eq!(run.input["name"], "notes.txt");
    assert_eq!(run.input["count"], 1);
    let trigger = run.trigger.as_ref().unwrap();
    assert_eq!(
        (trigger.kind.as_str(), trigger.detail.as_str()),
        ("trigger.file_watch", "create notes.txt")
    );
    assert_eq!(run.status, RunStatus::Succeeded);

    // Changes are off by default; only additions count.
    std::fs::write(dir.join("notes.txt"), "hello again").unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(host.runs.lock().unwrap().len(), 1);

    hub.disable("wf-files").await;
    std::fs::write(dir.join("late.txt"), "x").unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(
        host.runs.lock().unwrap().len(),
        1,
        "nothing after disabling"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(start_paused = true)]
async fn schedules_fire_through_the_engine_on_the_paused_clock() {
    let start = chrono::Utc.with_ymd_and_hms(2026, 6, 1, 8, 59, 30).unwrap();
    let clock = Arc::new(PausedClock::new(start));
    let host = Arc::new(Host::default());
    let hub = TriggerHub::with_clock(
        Engine::builtin(),
        host.clone(),
        TriggerSettings::default(),
        clock.clone(),
    );
    let wf = workflow(
        "wf-cron",
        node(
            "tick",
            "trigger.schedule",
            json!({ "cron": "*/30 * * * *", "timezone": "UTC" }),
        ),
        "tick at {{ input.time }}",
    );
    // A run from before seeds "last fired".
    let earlier = RunSummary {
        id: "old".into(),
        workflow_id: "wf-cron".into(),
        started_at: 1,
        duration_ms: 1,
        status: RunStatus::Failed,
        error: None,
        input: Value::Null,
        from_node: None,
        tokens: 0,
        trigger: Some(flow_engine::RunTrigger {
            kind: "trigger.schedule".into(),
            node: "tick".into(),
            detail: String::new(),
            parent: None,
        }),
        outcome: None,
    };
    let status = hub.enable(wf, &[earlier]).await.unwrap();
    let tick = &status.triggers[0];
    assert_eq!(tick.last_run.as_deref(), Some("old"));
    let at = |h, m| {
        chrono::Utc
            .with_ymd_and_hms(2026, 6, 1, h, m, 0)
            .unwrap()
            .timestamp_millis()
    };
    assert_eq!(tick.next_runs[..3], [at(9, 0), at(9, 30), at(10, 0)]);

    tokio::time::sleep(Duration::from_secs(50 * 60)).await;
    let runs = host.wait_for_runs(2, Duration::from_secs(5)).await;
    let shown: Vec<&Value> = runs
        .iter()
        .map(|r| &r.nodes["show"].outputs.as_ref().unwrap()["display"]["value"])
        .collect();
    assert_eq!(
        shown,
        [
            &json!("tick at 2026-06-01T09:00:00+00:00"),
            &json!("tick at 2026-06-01T09:30:00+00:00")
        ]
    );
    assert_eq!(runs[0].trigger.as_ref().unwrap().detail, "*/30 * * * *");
    let status = hub.status("wf-cron");
    assert_eq!(status.triggers[0].fired, 2);
    assert_eq!(status.triggers[0].next_runs[0], at(10, 0));

    hub.disable("wf-cron").await;
    tokio::time::sleep(Duration::from_secs(3600)).await;
    assert_eq!(host.runs.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn enabling_needs_a_runnable_workflow_with_a_trigger() {
    let host = Arc::new(Host::default());
    let hub = hub(&host);
    let mut manual_only = workflow("wf", node("a", "trigger.manual", json!({})), "x");
    manual_only.nodes.retain(|n| n.id != "form");
    assert_eq!(
        hub.enable(manual_only, &[]).await.unwrap_err(),
        flow_trigger::TriggerError::NoTriggers
    );
    let mut broken = workflow(
        "wf",
        node("t", "trigger.schedule", json!({ "cron": "* * * * *" })),
        "x",
    );
    broken.edges.push(wire("t", "ghost"));
    assert!(matches!(
        hub.enable(broken, &[]).await,
        Err(flow_trigger::TriggerError::Invalid(_))
    ));
    let bad_cron = workflow(
        "wf",
        node("t", "trigger.schedule", json!({ "cron": "nope" })),
        "x",
    );
    let Err(flow_trigger::TriggerError::Invalid(why)) = hub.enable(bad_cron, &[]).await else {
        panic!("a schedule that can't be read turned on");
    };
    assert!(why.contains("Fix the schedule"), "{why}");
    assert!(!hub.status("wf").enabled);
    let preview = hub
        .preview(
            "wf",
            "trigger.schedule",
            &json!({ "cron": "0 0 1 1 *", "timezone": "UTC" }),
        )
        .await;
    assert_eq!(preview.next_runs.len(), 5);
    let url = hub
        .preview("3f2a9c01-x", "trigger.webhook", &json!({}))
        .await
        .url
        .unwrap();
    assert_eq!(url, "http://127.0.0.1:0/hooks/3f2a9c01");
    hub.shutdown().await;
}

fn get(path: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n\r\n")
}

fn form(path: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A paused run brings the server up on its own (no Webhook trigger):
/// its approval link shows the question and takes the answer, and a
/// Wait for webhook node resumes on a request to its key.
#[tokio::test]
async fn paused_runs_are_answered_over_http() {
    use flow_runtime::{RunRequest, Runtime};
    let host = Arc::new(Host::default());
    let runtime = Runtime::from(Engine::builtin());
    let hub = TriggerHub::new(runtime.clone(), host, TriggerSettings { webhook_port: 0 });
    hub.set_link_secret(b"test secret");
    hub.set_wait_linger(Duration::from_millis(300));
    let mut wf = Workflow {
        id: "wf-wait".into(),
        name: "Wait".into(),
        nodes: vec![
            node("start", "trigger.manual", json!({})),
            node(
                "approve",
                "logic.approve",
                json!({ "message": "Refund <{{ input.order }}>?", "options": ["Refund", "Decline"] }),
            ),
            node(
                "paid",
                "logic.wait_for_webhook",
                json!({ "key": "pay-{{ input.input.order }}" }),
            ),
            node("show", "output.display", json!({})),
        ],
        edges: vec![wire("start", "approve"), wire("paid", "show")],
        frames: Vec::new(),
    };
    wf.edges.push(Edge {
        id: "approve->paid".into(),
        source: "approve".into(),
        source_port: "choice:Refund".into(),
        target: "paid".into(),
        target_port: "in".into(),
    });
    let started = runtime
        .start(
            RunRequest::new(wf, json!({ "order": "A7" })),
            Arc::new(|_| {}),
        )
        .unwrap();
    let run_id = started.run_id.clone();

    let url = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !runtime.waits().open().is_empty()
                && let Some(url) = hub.approval_url(&run_id, "approve").await
            {
                return url;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the server comes up for the wait");
    let port: u16 = url[17..].split('/').next().unwrap().parse().unwrap();
    let path = &url[url.find("/approve").unwrap()..];

    let (status, page) = http(port, get(path)).await;
    assert_eq!(status, 200);
    let page = page.as_str().unwrap();
    assert!(page.contains("Refund &lt;A7&gt;?"), "escaped: {page}");
    assert!(page.contains(r#"value="Decline""#), "{page}");
    let forged = path.replace("sig=", "sig=0");
    assert_eq!(http(port, get(&forged)).await.0, 403);
    assert_eq!(
        http(port, post("/wait/pay-A7", "", "{}")).await.0,
        404,
        "the webhook wait hasn't opened yet"
    );

    let (status, page) = http(port, form(path, "choice=Refund&comment=ok")).await;
    assert_eq!(status, 200, "{page}");
    let (status, _) = http(port, form(path, "choice=Refund")).await;
    assert_eq!(status, 200, "a second answer finds nothing to answer");

    tokio::time::timeout(Duration::from_secs(5), async {
        while runtime.waits().by_correlation("pay-A7").is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the webhook wait opens");
    assert_eq!(
        hub.wait_url("pay-A7").await.unwrap(),
        format!("http://127.0.0.1:{port}/wait/pay-A7")
    );
    let (status, body) = http(port, post("/wait/pay-A7", "", r#"{"paid":true}"#)).await;
    assert_eq!((status, &body["runId"]), (200, &json!(run_id)));

    let record = started.wait().await.unwrap();
    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
    let shown = &record.nodes["show"].outputs.as_ref().unwrap()["display"]["value"];
    assert_eq!(shown["body"], json!({ "paid": true }));
    assert_eq!(shown["input"]["comment"], json!("ok"));
    assert_eq!(shown["input"]["via"], json!("link"));

    // Nothing waits and no workflow has a webhook: the server stops.
    tokio::time::timeout(Duration::from_secs(5), async {
        while hub.webhook_port().await.is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the server stops");
}

/// A Form trigger's page: shown at `/forms/<path>`, a submission that
/// doesn't pass comes back with what's wrong and starts nothing, and one
/// that passes starts a run with the typed answers.
#[tokio::test(flavor = "multi_thread")]
async fn form_pages_check_answers_and_start_runs() {
    let host = Arc::new(Host::default());
    let hub = hub(&host);
    let wf = workflow(
        "wf-form",
        node(
            "ask",
            "trigger.form",
            json!({
                "title": "Feedback <beta>",
                "path": "feedback",
                "submitLabel": "Send it",
                "thanks": "Got it!",
                "fields": [
                    { "label": "Your name", "type": "text", "required": true, "placeholder": "\"Ada\"" },
                    { "name": "rating", "type": "select", "options": "Great\nPoor", "required": true },
                    { "name": "count", "type": "number" },
                    { "name": "agree", "type": "checkbox" }
                ]
            }),
        ),
        "{{ input.your_name }} says {{ input.rating }}",
    );
    let status = hub.enable(wf.clone(), &[]).await.unwrap();
    let t = &status.triggers[0];
    assert_eq!(t.state, TriggerState::Active, "{:?}", t.error);
    let port = hub.webhook_port().await.unwrap();
    assert_eq!(
        t.url.as_deref(),
        Some(format!("http://127.0.0.1:{port}/forms/feedback").as_str())
    );

    let (code, page) = http(port, get("/forms/feedback")).await;
    let page = page.as_str().unwrap().to_string();
    assert_eq!(code, 200);
    assert!(page.contains("<h1>Feedback &lt;beta&gt;</h1>"), "{page}");
    assert!(page.contains(r#"name="your_name""#));
    assert!(page.contains(r#"placeholder="&quot;Ada&quot;""#));
    assert!(page.contains(r#"<option value="Great">"#));
    assert!(page.contains("Send it</button>"));

    let (code, page) = http(
        port,
        form("/forms/feedback", "your_name=Ada&rating=Meh&count=lots"),
    )
    .await;
    let page = page.as_str().unwrap().to_string();
    assert_eq!(code, 400);
    assert!(page.contains("Choose one of the options"), "{page}");
    assert!(page.contains("Enter a number"));
    assert!(page.contains(r#"value="Ada""#), "answers are kept");
    let (code, _) = http(port, get("/forms/elsewhere")).await;
    assert_eq!(code, 404);
    assert!(host.runs.lock().unwrap().is_empty());

    let (code, page) = http(
        port,
        form(
            "/forms/feedback",
            "your_name=Ada+L&rating=Great&count=3&agree=on",
        ),
    )
    .await;
    assert_eq!(code, 200);
    assert!(page.as_str().unwrap().contains("Got it!"));
    let runs = host.wait_for_runs(1, Duration::from_secs(5)).await;
    let run = &runs[0];
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(
        run.input,
        json!({ "your_name": "Ada L", "rating": "Great", "count": 3, "agree": true })
    );
    let trigger = run.trigger.as_ref().unwrap();
    assert_eq!(trigger.kind, "trigger.form");
    assert_eq!(trigger.detail, "Form /forms/feedback");
    assert_eq!(
        run.nodes["shape"].outputs.as_ref().unwrap()["out"],
        "Ada L says Great"
    );

    // Another workflow can't take the same path.
    let mut other = wf.clone();
    other.id = "wf-form-2".into();
    let clash = hub.enable(other.clone(), &[]).await.unwrap();
    assert_eq!(clash.triggers[0].state, TriggerState::Error);
    assert!(
        clash.triggers[0]
            .error
            .as_deref()
            .unwrap()
            .contains("/forms/feedback is already used"),
        "{:?}",
        clash.triggers[0].error
    );

    // Turned off, the page goes with it (and so does the server, with
    // nothing left to serve).
    hub.disable("wf-form").await;
    assert_eq!(hub.webhook_port().await, None);
    assert!(hub.status("wf-form-2").triggers[0].url.is_none());

    // Releasing the route doesn't make the blocked workflow take it.
    // A new explicit enable request does.
    let retried = hub.enable(other, &[]).await.unwrap();
    assert_eq!(retried.triggers[0].state, TriggerState::Active);
    let port = hub.webhook_port().await.unwrap();
    assert_eq!(raw(port, get("/forms/feedback")).await.0, 200);
    hub.disable("wf-form-2").await;
    assert_eq!(hub.webhook_port().await, None);
    hub.shutdown().await;
}

/// A raw response's status, headers (lower-cased) and body.
async fn raw(port: u16, request: String) -> (u16, String, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (
        text[9..12].parse().unwrap(),
        head.to_ascii_lowercase(),
        body.to_string(),
    )
}

/// A one-trigger form workflow: form → `step` → display.
fn form_workflow(id: &str, form_config: Value, step: Node) -> Workflow {
    let step_id = step.id.clone();
    Workflow {
        id: id.into(),
        name: id.into(),
        nodes: vec![
            node("ask", "trigger.form", form_config),
            step,
            node("show", "output.display", json!({ "title": "Booking" })),
        ],
        edges: vec![wire("ask", &step_id), wire(&step_id, "show")],
        frames: Vec::new(),
    }
}

/// FORMS-PLAN Phase 1: "with the result" shows the run's Display output
/// (escaped), a failure shows a generic line and the run id but not the
/// error, and a run still going at the limit gets the follow-up message
/// and carries on.
#[tokio::test(flavor = "multi_thread")]
async fn forms_respond_with_the_result() {
    let host = Arc::new(Host::default());
    let hub = hub(&host);
    hub.set_after_run_timeout(Duration::from_millis(400));
    let fields = json!([{ "name": "name", "type": "text", "required": true }]);
    let shows = form_workflow(
        "wf-result",
        json!({ "path": "result", "respond": "with the result", "thanks": "Thanks!", "fields": fields }),
        node(
            "shape",
            "data.transform",
            json!({ "template": "Seat saved for {{ input.name }}, 3 places left" }),
        ),
    );
    let fails = form_workflow(
        "wf-fails",
        json!({ "path": "fails", "respond": "with the result", "fields": fields }),
        node(
            "shape",
            "logic.code",
            json!({ "script": "throw \"db password hunter2 at /srv/app\"" }),
        ),
    );
    let mut pauses = form_workflow(
        "wf-slow",
        json!({ "path": "slow", "respond": "with the result", "thanks": "Thanks!", "fields": fields }),
        node(
            "shape",
            "logic.approve",
            json!({ "message": "ok?", "options": ["Yes"] }),
        ),
    );
    pauses.edges[1].source_port = "choice:Yes".into();
    for wf in [shows, fails, pauses] {
        hub.enable(wf, &[]).await.unwrap();
    }
    let port = hub.webhook_port().await.unwrap();

    let (code, _, page) = raw(
        port,
        form("/forms/result", "name=%3Cscript%3Ealert(1)%3C%2Fscript%3E"),
    )
    .await;
    assert_eq!(code, 200, "{page}");
    assert!(page.contains("<h2>Booking</h2>"), "{page}");
    assert!(
        page.contains("Seat saved for &lt;script&gt;alert(1)&lt;/script&gt;, 3 places left"),
        "shown as text: {page}"
    );
    assert!(!page.contains("<script>"));

    let (code, _, page) = raw(port, form("/forms/fails", "name=Ada")).await;
    assert_eq!(code, 500);
    assert!(
        page.contains("Something went wrong; your answers were received"),
        "{page}"
    );
    assert!(!page.contains("hunter2"), "no error text: {page}");
    let failed = host.wait_for_runs(2, Duration::from_secs(5)).await;
    let failed = failed.iter().find(|r| r.workflow_id == "wf-fails").unwrap();
    assert!(page.contains(&failed.id), "the run id is shown");

    let (code, _, page) = raw(port, form("/forms/slow", "name=Ada")).await;
    assert_eq!(code, 200);
    assert!(
        page.contains("Thanks!") && page.contains("We'll follow up."),
        "{page}"
    );
    assert_eq!(hub.status("wf-slow").running, 1, "the run carries on");

    hub.shutdown().await;
}

/// FORMS-PLAN Phase 2: links prefill fields (dropping wrong values),
/// hidden fields reach the run, the new field types are checked and typed,
/// and the access code, the per-minute limit and the honeypot each keep a
/// submission from starting a run.
#[tokio::test(flavor = "multi_thread")]
async fn forms_prefill_and_protect() {
    let host = Arc::new(Host::default());
    let hub = hub(&host);
    let wf = workflow(
        "wf-signup",
        node(
            "ask",
            "trigger.form",
            json!({
                "path": "signup",
                "accessCode": "s3same",
                "maxPerMinute": 3,
                "fields": [
                    { "name": "email", "type": "email", "required": true },
                    { "name": "plan", "type": "select", "options": "free\npro" },
                    { "name": "days", "type": "multiple", "options": "Mon\nTue\nWed", "required": true },
                    { "name": "stars", "type": "rating" },
                    { "name": "site", "type": "url" },
                    { "name": "source", "type": "hidden", "value": "direct" }
                ]
            }),
        ),
        "{{ input.email }}",
    );
    hub.enable(wf, &[]).await.unwrap();
    let port = hub.webhook_port().await.unwrap();

    let (code, _, page) = raw(
        port,
        get("/forms/signup?email=a%40b.c&plan=gold&source=newsletter&days=Tue"),
    )
    .await;
    assert_eq!(code, 200);
    assert!(page.contains(r#"name="email" value="a@b.c""#), "{page}");
    assert!(
        !page.contains(r#"value="gold" selected"#) && !page.contains("Choose one of the options"),
        "a wrong value is dropped quietly"
    );
    assert!(
        page.contains(r#"<input type="hidden" name="source" value="newsletter">"#),
        "{page}"
    );
    assert!(page.contains(r#"value="Tue" checked"#), "{page}");
    assert!(page.contains(r#"name="_mc_code""#) && page.contains(r#"name="_mc_website""#));
    let (_, _, page) = raw(
        port,
        get("/forms/signup?days=Mon&days=Wed&plan=free&plan=pro"),
    )
    .await;
    assert!(
        page.contains(r#"value="Mon" checked"#) && page.contains(r#"value="Wed" checked"#),
        "a repeated key ticks every choice it names: {page}"
    );
    assert!(page.contains(r#"value="pro" selected"#), "{page}");
    let (_, _, page) = raw(port, get("/forms/signup?email=nope")).await;
    assert!(
        page.contains(r#"name="email" value="""#) && !page.contains("Enter an email address"),
        "{page}"
    );
    let (_, _, page) = raw(port, get("/forms/signup")).await;
    assert!(
        page.contains(r#"name="source" value="direct""#),
        "the test value otherwise"
    );

    let good =
        "email=a%40b.c&days=Mon&days=Wed&stars=4&site=https%3A%2F%2Fa.example&source=newsletter";
    let (code, _, page) = raw(
        port,
        form("/forms/signup", &format!("{good}&_mc_code=wrong")),
    )
    .await;
    assert_eq!(code, 403);
    assert!(
        page.contains("That access code isn't right") && !page.contains("wrong\""),
        "{page}"
    );
    let (code, _, page) = raw(
        port,
        form(
            "/forms/signup",
            "_mc_code=s3same&email=a%40b.c&stars=9&site=a.example",
        ),
    )
    .await;
    assert_eq!(code, 400);
    assert!(
        page.contains("Choose at least one")
            && page.contains("Choose a rating from 1 to 5")
            && page.contains("Enter a web address"),
        "{page}"
    );
    let (code, _, page) = raw(
        port,
        form(
            "/forms/signup",
            &format!("{good}&_mc_code=s3same&_mc_website=spam.example"),
        ),
    )
    .await;
    assert_eq!(code, 200, "a bot sees the thank-you page");
    assert!(page.contains("your answers were sent"));
    assert!(
        host.runs.lock().unwrap().is_empty(),
        "none of these started a run"
    );

    // That was 4 submissions; the limit of 3 a minute refuses the next.
    let (code, head, page) = raw(
        port,
        form("/forms/signup", &format!("{good}&_mc_code=s3same")),
    )
    .await;
    assert_eq!(code, 429, "{page}");
    assert!(head.contains("retry-after: 60") && page.contains("Too many answers"));

    hub.disable("wf-signup").await;
    let mut wf = workflow(
        "wf-signup",
        node(
            "ask",
            "trigger.form",
            json!({
                "path": "signup2",
                "accessCode": "s3same",
                "maxPerMinute": 3,
                "fields": [
                    { "name": "email", "type": "email", "required": true },
                    { "name": "days", "type": "multiple", "options": "Mon\nTue\nWed", "required": true },
                    { "name": "stars", "type": "rating" },
                    { "name": "site", "type": "url" },
                    { "name": "source", "type": "hidden", "value": "direct" }
                ]
            }),
        ),
        "{{ input.email }}",
    );
    wf.id = "wf-signup-2".into();
    hub.enable(wf, &[]).await.unwrap();
    let port = hub.webhook_port().await.unwrap();
    let mut accepted = 0;
    for _ in 0..6 {
        let (code, _, _) = raw(
            port,
            form("/forms/signup2", &format!("{good}&_mc_code=s3same")),
        )
        .await;
        accepted += u32::from(code == 200);
    }
    assert_eq!(accepted, 3, "only the allowed number");
    let runs = host.wait_for_runs(3, Duration::from_secs(5)).await;
    assert_eq!(runs.len(), 3);
    assert_eq!(
        runs[0].input,
        json!({ "email": "a@b.c", "days": ["Mon", "Wed"], "stars": 4, "site": "https://a.example", "source": "newsletter" })
    );
    hub.shutdown().await;
}

/// Runs saved in memory, so a "restarted" runtime finds the paused run.
#[derive(Default)]
struct Saved(Mutex<Vec<RunRecord>>);

impl flow_runtime::RunHistory for Saved {
    fn save_run(&self, record: &RunRecord) {
        let mut all = self.0.lock().unwrap();
        match all.iter_mut().find(|r| r.id == record.id) {
            Some(r) => *r = record.clone(),
            None => all.push(record.clone()),
        }
    }
    fn load_run(&self, id: &str) -> Option<RunRecord> {
        self.0.lock().unwrap().iter().find(|r| r.id == id).cloned()
    }
    fn unfinished_runs(&self) -> Vec<RunRecord> {
        let all = self.0.lock().unwrap();
        all.iter()
            .filter(|r| !r.status.is_finished())
            .cloned()
            .collect()
    }
}

fn session<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

async fn answer_link(
    hub: &TriggerHub,
    runtime: &flow_runtime::Runtime,
    run_id: &str,
) -> (u16, String) {
    answer_link_for(hub, runtime, run_id, "room").await
}

async fn answer_link_for(
    hub: &TriggerHub,
    runtime: &flow_runtime::Runtime,
    run_id: &str,
    key: &str,
) -> (u16, String) {
    let url = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !runtime.waits().open().is_empty()
                && let Some(url) = hub.answer_url(run_id, key).await
            {
                return url;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the server comes up for the wait");
    let port: u16 = url[17..].split('/').next().unwrap().parse().unwrap();
    (port, url[url.find("/answer").unwrap()..].to_string())
}

/// FORMS-PLAN Phase 3: a Wait for answers node pauses the run; its signed
/// link shows the fields, keeps the good answers when one is wrong, and
/// survives a restart; the right answers resume the run typed, and a
/// second answer is refused.
#[test]
fn wait_for_answers_links_take_typed_answers_across_a_restart() {
    use flow_runtime::{RunRequest, Runtime};
    let history = Arc::new(Saved::default());
    let wf = Workflow {
        id: "wf-ask".into(),
        name: "Ask".into(),
        nodes: vec![
            node("start", "trigger.manual", json!({})),
            node(
                "room",
                "logic.ask",
                json!({
                    "message": "Which room for <{{ input.group }}>?",
                    "fields": [
                        { "label": "Room", "name": "room", "type": "select", "options": "Studio A\nStudio B", "required": true },
                        { "label": "Seats", "name": "seats", "type": "number", "required": true },
                        { "label": "Note", "name": "note", "type": "long_text" }
                    ]
                }),
            ),
            node("show", "output.display", json!({})),
        ],
        edges: vec![
            wire("start", "room"),
            Edge {
                id: "room->show".into(),
                source: "room".into(),
                source_port: "answers".into(),
                target: "show".into(),
                target_port: "in".into(),
            },
        ],
        frames: Vec::new(),
    };

    let (run_id, path) = session(async {
        let runtime = Runtime::new(Engine::builtin(), history.clone());
        let hub = TriggerHub::new(
            runtime.clone(),
            Arc::new(Host::default()),
            TriggerSettings { webhook_port: 0 },
        );
        hub.set_link_secret(b"kept in the keychain");
        let started = runtime
            .start(
                RunRequest::new(wf, json!({ "group": "Team 7" })),
                Arc::new(|_| {}),
            )
            .unwrap();
        let run_id = started.run_id.clone();
        let (port, path) = answer_link(&hub, &runtime, &run_id).await;
        assert!(
            path.starts_with(&format!("/answer/{run_id}/room?sig=")),
            "{path}"
        );

        let (code, _, page) = raw(port, get(&path)).await;
        assert_eq!(code, 200);
        assert!(
            page.contains("Which room for &lt;Team 7&gt;?"),
            "escaped: {page}"
        );
        assert!(page.contains(r#"<option value="Studio B">"#) && page.contains(r#"name="seats""#));
        assert_eq!(
            raw(port, get(&path.replace("sig=", "sig=0"))).await.0,
            403,
            "a changed signature"
        );
        assert_eq!(
            raw(port, get(&path.replace("/answer/", "/approve/")))
                .await
                .0,
            403,
            "an answer link's signature doesn't open the approval page"
        );

        let (code, _, page) = raw(
            port,
            form(&path, "room=Studio+C&seats=lots&note=Bring+chairs"),
        )
        .await;
        assert_eq!(code, 400);
        assert!(
            page.contains("Choose one of the options") && page.contains("Enter a number"),
            "{page}"
        );
        assert!(
            page.contains(">Bring chairs</textarea>"),
            "good answers are kept: {page}"
        );
        assert_eq!(runtime.waits().open().len(), 1, "still waiting");
        hub.shutdown().await;
        (run_id, path)
    });
    assert_eq!(
        flow_runtime::RunHistory::load_run(&*history, &run_id)
            .unwrap()
            .status,
        RunStatus::Waiting,
        "saved as waiting when the app quit"
    );

    session(async {
        let runtime = Runtime::new(Engine::builtin(), history.clone());
        let hub = TriggerHub::new(
            runtime.clone(),
            Arc::new(Host::default()),
            TriggerSettings { webhook_port: 0 },
        );
        hub.set_link_secret(b"kept in the keychain");
        assert_eq!(
            runtime.restore(Arc::new(|_| {})),
            std::slice::from_ref(&run_id)
        );
        let (port, again) = answer_link(&hub, &runtime, &run_id).await;
        assert_eq!(again, path, "the same link works after the restart");

        let (code, _, page) = raw(port, form(&path, "room=Studio+B&seats=12&note=")).await;
        assert_eq!(code, 200, "{page}");
        let done = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(r) = runtime
                    .history_run(&run_id)
                    .filter(|r| r.status.is_finished())
                {
                    return r;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.error);
        let shown = &done.nodes["show"].outputs.as_ref().unwrap()["display"]["value"];
        assert_eq!(
            shown["answers"],
            json!({ "room": "Studio B", "seats": 12, "note": "" })
        );
        assert_eq!(shown["via"], json!("link"));

        let (code, _, page) = raw(port, form(&path, "room=Studio+A&seats=1")).await;
        assert_eq!(code, 409);
        assert!(page.contains("already answered"), "{page}");
        hub.shutdown().await;
    });
}

/// A mini app for **Ask with mini app**: revision 1 asks a name, an email
/// and an optional phone; revision 2, saved while the app is closed, makes
/// the phone required. Records are kept with the revision they name.
/// A record added: its revision, values and run.
type Added = (i64, serde_json::Map<String, Value>, String);

#[derive(Default)]
struct GalaApp {
    revision: Mutex<i64>,
    records: Mutex<Vec<Added>>,
}

#[async_trait::async_trait]
impl flow_nodes::MiniAppData for GalaApp {
    async fn summary(&self, _: &str, _: &str) -> Result<Value, String> {
        Err("unused".into())
    }
    async fn add(
        &self,
        _: &str,
        _: serde_json::Map<String, Value>,
        _: flow_nodes::mini_apps::RunRef,
    ) -> Result<Value, flow_nodes::mini_apps::AddError> {
        Err(flow_nodes::mini_apps::AddError::Failed(
            "asks add at a revision".into(),
        ))
    }
    async fn latest(&self, _: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }
    async fn availability(&self, _: &str) -> Result<Value, String> {
        Err("unused".into())
    }
    async fn form(&self, _: &str) -> Result<flow_nodes::mini_apps::AppForm, String> {
        let revision = *self.revision.lock().unwrap();
        Ok(flow_nodes::mini_apps::AppForm {
            id: "gala".into(),
            name: "Gala RSVP".into(),
            revision,
            fields: json!([
                { "label": "Name", "name": "patron_name", "type": "text", "required": true },
                { "label": "Email", "name": "email", "type": "email", "required": true },
                { "label": "Phone", "name": "phone", "type": "phone", "required": revision > 1 }
            ]),
            aliases: Default::default(),
        })
    }
    async fn add_at(
        &self,
        _: &str,
        revision: i64,
        values: serde_json::Map<String, Value>,
        run: flow_nodes::mini_apps::RunRef,
    ) -> Result<Value, flow_nodes::mini_apps::AddError> {
        let mut records = self.records.lock().unwrap();
        records.push((revision, values.clone(), run.run_id));
        let confirmation = format!("GALA-{:04}", records.len());
        Ok(json!({
            "record": { "id": format!("rec-{}", records.len()), "revision": revision, "values": values, "source": "workflow", "confirmation": confirmation },
            "confirmation": confirmation,
            "status": "",
        }))
    }
}

/// MINI-APPS-PLAN Phase 4, on the same path as
/// `wait_for_answers_links_take_typed_answers_across_a_restart`: **Ask
/// with mini app** sends the app's form through the signed answer link,
/// prefilled from `values`; the run survives a restart during which the
/// app's fields changed, the answer is checked against the revision that
/// was asked, and **Save the answer as a record** adds it with that
/// revision.
#[test]
fn ask_with_a_mini_app_keeps_its_revision_across_a_restart() {
    use flow_runtime::{RunRequest, Runtime};
    let history = Arc::new(Saved::default());
    let gala = Arc::new(GalaApp::default());
    *gala.revision.lock().unwrap() = 1;
    let engine = |gala: &Arc<GalaApp>| {
        let deps = flow_nodes::NodeDeps::offline().with_mini_apps(gala.clone());
        Engine::new(Arc::new(flow_nodes::Registry::with_deps(&deps)))
    };
    let wf = Workflow {
        id: "wf-rsvp".into(),
        name: "RSVP from email".into(),
        nodes: vec![
            node("start", "trigger.manual", json!({})),
            node(
                "phone",
                "logic.ask",
                json!({
                    "message": "A phone number for {{ input.patron_name }}, please",
                    "miniApp": "gala-rsvp",
                    "saveRecord": true
                }),
            ),
            node("show", "output.display", json!({})),
        ],
        edges: vec![
            Edge {
                id: "start->phone".into(),
                source: "start".into(),
                source_port: "out".into(),
                target: "phone".into(),
                target_port: "values".into(),
            },
            wire("start", "phone"),
            Edge {
                id: "phone->show".into(),
                source: "phone".into(),
                source_port: "answers".into(),
                target: "show".into(),
                target_port: "in".into(),
            },
        ],
        frames: Vec::new(),
    };

    let (run_id, path) = session(async {
        let runtime = Runtime::new(engine(&gala), history.clone());
        let hub = TriggerHub::new(
            runtime.clone(),
            Arc::new(Host::default()),
            TriggerSettings { webhook_port: 0 },
        );
        hub.set_link_secret(b"kept in the keychain");
        let started = runtime
            .start(
                RunRequest::new(
                    wf,
                    json!({ "patron_name": "Ada <L>", "email": "ada@example.com", "phone": "" }),
                ),
                Arc::new(|_| {}),
            )
            .unwrap();
        let run_id = started.run_id.clone();
        let (port, path) = answer_link_for(&hub, &runtime, &run_id, "phone").await;
        let (_, wait) = runtime.waits().open().remove(0);
        let app = wait.mini_app.clone().expect("asked with the mini app");
        assert_eq!((app.name.as_str(), app.revision), ("Gala RSVP", 1));

        let (code, _, page) = raw(port, get(&path)).await;
        assert_eq!(code, 200);
        assert!(page.contains("<h1>Gala RSVP</h1>"), "{page}");
        assert!(
            page.contains("A phone number for Ada &lt;L&gt;, please"),
            "{page}"
        );
        assert!(
            page.contains(r#"value="Ada &lt;L&gt;""#)
                && page.contains(r#"value="ada@example.com""#),
            "name and email filled in: {page}"
        );
        hub.shutdown().await;
        (run_id, path)
    });
    assert_eq!(
        flow_runtime::RunHistory::load_run(&*history, &run_id)
            .unwrap()
            .status,
        RunStatus::Waiting
    );
    // Saved while the editor was closed: the phone is now required.
    *gala.revision.lock().unwrap() = 2;

    session(async {
        let runtime = Runtime::new(engine(&gala), history.clone());
        let hub = TriggerHub::new(
            runtime.clone(),
            Arc::new(Host::default()),
            TriggerSettings { webhook_port: 0 },
        );
        hub.set_link_secret(b"kept in the keychain");
        assert_eq!(
            runtime.restore(Arc::new(|_| {})),
            std::slice::from_ref(&run_id)
        );
        let (port, again) = answer_link_for(&hub, &runtime, &run_id, "phone").await;
        assert_eq!(again, path, "the same link works after the restart");
        let (_, wait) = runtime.waits().open().remove(0);
        assert_eq!(
            wait.mini_app.as_ref().unwrap().revision,
            1,
            "the revision asked"
        );

        let (code, _, page) = raw(port, form(&path, "patron_name=Ada&email=nope&phone=")).await;
        assert_eq!(code, 400, "checked like the app's page: {page}");
        let (code, _, page) = raw(
            port,
            form(
                &path,
                "patron_name=Ada+Lovelace&email=ada%40example.com&phone=",
            ),
        )
        .await;
        assert_eq!(code, 200, "revision 1 doesn't need a phone: {page}");
        let done = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(r) = runtime
                    .history_run(&run_id)
                    .filter(|r| r.status.is_finished())
                {
                    return r;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.error);
        let shown = &done.nodes["show"].outputs.as_ref().unwrap()["display"]["value"];
        assert_eq!(shown["answers"]["patron_name"], json!("Ada Lovelace"));
        assert_eq!(shown["record"]["confirmation"], json!("GALA-0001"));
        let records = gala.records.lock().unwrap().clone();
        assert_eq!(records.len(), 1, "one record");
        assert_eq!(records[0].0, 1, "added against the revision asked");
        assert_eq!(records[0].2, run_id);
        let (code, _, _) = raw(port, form(&path, "patron_name=Ada&email=a%40b.co")).await;
        assert_eq!(code, 409, "a second answer is refused");
        hub.shutdown().await;
    });
}
