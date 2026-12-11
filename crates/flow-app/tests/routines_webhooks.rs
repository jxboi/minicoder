//! Phases 4 and 5 of docs/PUBLISHED-ROUTINES-PLAN.md: durable webhook
//! admission, and deduplicated retries. Shipment Intake
//! (`docs/examples/cli/shipment-intake.json`, which takes each delivery's
//! id in `X-Delivery-Id`) is published, and the runner serves its webhook
//! on a free loopback port. Real HTTP, real time, an on-disk database.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use flow_app::AppServices;
use flow_app::routines::{self, RoutineSettings, Runner, RunnerOptions};
use flow_core::Workflow;
use flow_core::run::RunStatus;
use flow_store::routines::QueueState;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const SHIPMENTS: &str = "cli-shipment-intake";
/// This test's webhook secret, set through the node's own `secret` setting
/// (the one the editor's Inspector edits).
const SECRET: &str = "phase-4-test-secret";

fn settings(capacity: u32) -> RoutineSettings {
    RoutineSettings {
        published_webhooks: true,
        webhook_port: 0,
        queue_capacity: capacity,
        ..RoutineSettings::default()
    }
}

/// Shipment Intake with this test's secret, answering `respond`.
fn shipments(respond: &str) -> Workflow {
    let mut wf = example("shipment-intake.json");
    let hook = wf.nodes.iter_mut().find(|n| n.id == "hook").unwrap();
    hook.config["secret"] = json!(SECRET);
    hook.config["respond"] = json!(respond);
    wf
}

/// Saves the workflow and publishes it with `settings`.
async fn publish(app: &AppServices, wf: &Workflow, settings: &RoutineSettings) {
    app.db.with(|s| s.import(wf)).unwrap();
    routines::publish_with(&app.db, app.runtime.engine(), &wf.id, settings)
        .await
        .unwrap();
}

fn runner(app: &AppServices, settings: RoutineSettings, hold_dispatch: bool) -> Runner {
    Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            hold_dispatch,
            poll: Duration::from_millis(50),
            settings: Arc::new(move || settings.clone()),
            ..RunnerOptions::default()
        },
    )
}

/// Starts the runner's loop; returns its stop switch.
fn start(runner: &Runner) -> CancellationToken {
    let cancel = CancellationToken::new();
    tokio::spawn({
        let (runner, cancel) = (runner.clone(), cancel.clone());
        async move { runner.run(cancel).await }
    });
    cancel
}

struct Reply {
    status: u16,
    head: String,
    body: Value,
}

/// One HTTP request to the runner, with `headers` (each line ending in
/// `\r\n`).
async fn post(port: u16, path: &str, headers: &str, body: &str) -> Reply {
    let request = format!(
        "POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    Reply {
        status: text[9..12].parse().unwrap(),
        head: head.to_ascii_lowercase(),
        body: serde_json::from_str(body).unwrap_or(Value::String(body.into())),
    }
}

/// A shipment, sent with the secret (and, to check they're never stored,
/// other credentials too), as delivery `del-<id>`: sending the same
/// shipment again is a retry of the same delivery.
async fn ship(port: u16, id: &str, weight: f64) -> Reply {
    post(
        port,
        &format!("/hooks/shipments?depot=east&token={SECRET}"),
        &format!(
            "x-webhook-secret: {SECRET}\r\nauthorization: Bearer let-me-in\r\ncookie: session=abc\r\nx-trace: kept\r\nx-delivery-id: del-{id}\r\n"
        ),
        &json!({ "id": id, "weightKg": weight }).to_string(),
    )
    .await
}

async fn port_of(runner: &Runner) -> u16 {
    runner.serve_webhooks().await;
    runner.webhook_port().await.expect("serving webhooks")
}

/// Phase 4's first check: the delivery is saved (event, pinned revision,
/// queued run) before it is acknowledged, so it survives the runner
/// stopping between admission and dispatch (`hold_dispatch`, the Phase 0
/// hook). The stored event has no authentication header and no secret.
#[test]
fn an_acknowledged_delivery_survives_a_stop_before_dispatch() {
    let dir = scratch("hook-survives");
    let path = dir.join("minicoder.db");
    let (run_id, revision_id) = session(async || {
        let app = services(&path, Arc::new(Host::default()));
        publish(&app, &shipments("immediately"), &settings(4)).await;
        let runner = runner(&app, settings(4), true);
        let cancel = start(&runner);
        let port = port_of(&runner).await;

        let reply = ship(port, "SH-41", 19.5).await;
        assert_eq!(reply.status, 202, "{:?}", reply.body);
        let run_id = reply.body["runId"].as_str().unwrap().to_string();

        // Committed when acknowledged: queued, pinned, with its event.
        let queued = app.db.with(|s| s.queued_run(&run_id)).unwrap().unwrap();
        assert_eq!(queued.state, QueueState::Queued);
        assert_eq!(queued.kind, "trigger.webhook");
        assert_eq!(queued.detail, "POST /hooks/shipments");
        let active = app.db.with(|s| s.published(SHIPMENTS)).unwrap().unwrap();
        assert_eq!(queued.revision_id, active.revision_id);
        assert_eq!(
            queued.input["body"],
            json!({ "id": "SH-41", "weightKg": 19.5 })
        );
        assert_eq!(queued.input["query"], json!({ "depot": "east" }));
        assert_eq!(queued.input["headers"]["x-trace"], "kept");
        assert_stored_event_is_clean(&path, &run_id);

        // Held: nothing ran. Then the runner stops (the session ends).
        assert!(app.db.with(|s| s.load_run(&run_id)).is_err());
        cancel.cancel();
        (run_id, queued.revision_id)
    });

    // A new runner, dispatch released: the same run, on its revision.
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let runner = runner(&app, settings(4), false);
        let recovered = runner.recover().await.unwrap();
        assert_eq!(recovered.queued, std::slice::from_ref(&run_id));
        let cancel = start(&runner);
        let record = until(|| {
            app.db
                .with(|s| s.load_run(&run_id))
                .ok()
                .filter(|r| r.status.is_finished())
        })
        .await;
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        let history = app.routines.history(SHIPMENTS).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].run.id, run_id);
        assert_eq!(history[0].revision_id, revision_id);
        assert_eq!(
            history[0].run.trigger.as_ref().unwrap().detail,
            "POST /hooks/shipments"
        );
        assert_eq!(history[0].shown.len(), 1);
        assert_eq!(history[0].shown[0].title, "Standard handling");
        assert_eq!(
            history[0].shown[0].value,
            json!({ "id": "SH-41", "weightKg": 19.5, "depot": "east" })
        );
        // The run record keeps the same clean event.
        assert_stored_event_is_clean(&path, &run_id);
        cancel.cancel();
    });
}

/// Nothing saved of this request (the queue row's event; the History
/// record's input and per-node trace) holds the secret or an
/// authentication header. (The record's copy of the graph does hold the
/// node's `secret` setting, as the workflow and its revision do: that's
/// configuration, not the request.)
fn assert_stored_event_is_clean(path: &Path, run_id: &str) {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut stored: Vec<String> = Vec::new();
    stored.push(
        conn.query_row(
            "SELECT input FROM run_queue WHERE run_id = ?1",
            [run_id],
            |r| r.get(0),
        )
        .unwrap(),
    );
    if let Ok(record) = conn.query_row(
        "SELECT input, json_extract(record, '$.input'), json_extract(record, '$.nodes')
         FROM runs WHERE id = ?1",
        [run_id],
        |r| Ok([r.get::<_, String>(0)?, r.get(1)?, r.get(2)?]),
    ) {
        stored.extend(record);
    }
    for text in stored {
        let lower = text.to_ascii_lowercase();
        assert!(!text.contains(SECRET), "the secret was stored: {text}");
        for header in ["x-webhook-secret", "authorization", "cookie"] {
            assert!(!lower.contains(header), "{header} was stored: {text}");
        }
        assert!(
            !text.contains("let-me-in"),
            "a credential was stored: {text}"
        );
    }
}

/// A saturated queue answers 429 with `Retry-After` and saves nothing;
/// once it drains, new deliveries are accepted.
#[test]
fn a_full_queue_answers_429_then_drains() {
    let dir = scratch("hook-full");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        publish(&app, &shipments("immediately"), &settings(2)).await;
        let runner = runner(&app, settings(2), true);
        let cancel = start(&runner);
        let port = port_of(&runner).await;

        let a = ship(port, "SH-1", 5.0).await;
        let b = ship(port, "SH-2", 25.0).await;
        assert_eq!((a.status, b.status), (202, 202));
        let full = ship(port, "SH-3", 7.0).await;
        assert_eq!(full.status, 429, "{:?}", full.body);
        assert!(full.head.contains("retry-after: 5"), "{}", full.head);
        assert_eq!(full.body["ok"], false);
        assert_eq!(app.db.with(|s| s.queue(Some(SHIPMENTS))).unwrap().len(), 2);

        // Released: both run, and the queue has room again.
        runner.hold(false);
        for reply in [&a, &b] {
            let id = reply.body["runId"].as_str().unwrap().to_string();
            until(|| {
                app.db
                    .with(|s| s.queued_run(&id))
                    .unwrap()
                    .filter(|q| q.state == QueueState::Done)
            })
            .await;
        }
        let again = ship(port, "SH-3", 7.0).await;
        assert_eq!(again.status, 202, "{:?}", again.body);
        let id = again.body["runId"].as_str().unwrap().to_string();
        let record = until(|| {
            app.db
                .with(|s| s.load_run(&id))
                .ok()
                .filter(|r| r.status.is_finished())
        })
        .await;
        assert_eq!(record.status, RunStatus::Succeeded);
        assert_eq!(app.routines.history(SHIPMENTS).await.unwrap().len(), 3);
        cancel.cancel();
    });
}

/// Respond-after-run waits for the admitted run and answers with what it
/// showed: Shipment Intake's two boundary cases, and a wrong secret.
#[test]
fn respond_after_run_answers_with_the_display_output() {
    let dir = scratch("hook-after-run");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        publish(&app, &shipments("after run"), &settings(4)).await;
        let runner = runner(&app, settings(4), false);
        let cancel = start(&runner);
        let port = port_of(&runner).await;

        let light = ship(port, "SH-41", 19.5).await;
        assert_eq!(light.status, 200, "{:?}", light.body);
        assert!(!light.head.contains("idempotent-replayed"));
        // Sent again (a retry, after it ran): the same answer, from the
        // same run, and nothing new runs.
        let retry = ship(port, "SH-41", 19.5).await;
        assert_eq!(retry.status, 200, "{:?}", retry.body);
        assert!(
            retry.head.contains("idempotent-replayed: true"),
            "{}",
            retry.head
        );
        assert_eq!(
            (&retry.body["runId"], &retry.body["outputs"]),
            (&light.body["runId"], &light.body["outputs"])
        );
        assert_eq!(light.body["ok"], true);
        assert_eq!(light.body["status"], "succeeded");
        assert_eq!(
            light.body["outputs"],
            json!([{
                "node": "standard",
                "title": "Standard handling",
                "value": { "id": "SH-41", "weightKg": 19.5, "depot": "east" }
            }])
        );
        let heavy = ship(port, "SH-42", 20.0).await;
        assert_eq!(heavy.status, 200, "{:?}", heavy.body);
        assert_eq!(
            heavy.body["outputs"],
            json!([{
                "node": "review",
                "title": "Manual handling",
                "value": { "id": "SH-42", "weightKg": 20.0, "depot": "east" }
            }])
        );

        // A bad shipment fails in the code node: 500, a failed run.
        let bad = ship(port, "SH-43", 0.0).await;
        assert_eq!(bad.status, 500, "{:?}", bad.body);
        assert_eq!(bad.body["status"], "failed");

        // No secret: refused before anything is saved.
        let refused = post(
            port,
            "/hooks/shipments",
            "x-delivery-id: d-x\r\n",
            r#"{"id":"x","weightKg":1}"#,
        )
        .await;
        assert_eq!(refused.status, 401);
        let wrong_method = post(port, "/hooks/nowhere", "", "{}").await;
        assert_eq!(wrong_method.status, 404);
        assert_eq!(app.routines.history(SHIPMENTS).await.unwrap().len(), 3);

        // Paused: 503 with Retry-After, nothing saved.
        let history = app.routines.history(SHIPMENTS).await.unwrap().len();
        assert_eq!(history, 3);
        app.routines.pause(SHIPMENTS).await.unwrap();
        let paused = ship(port, "SH-44", 3.0).await;
        assert_eq!(paused.status, 503, "{:?}", paused.body);
        assert!(paused.head.contains("retry-after:"), "{}", paused.head);
        assert_eq!(app.db.with(|s| s.queue(Some(SHIPMENTS))).unwrap().len(), 3);
        cancel.cancel();
    });
}

/// An "after run" request whose run can't end in time (here dispatch is
/// held) is answered 202 with its run id: it is saved and will run, so
/// the caller shouldn't send it again.
#[test]
fn after_run_answers_202_when_the_run_is_still_queued() {
    let dir = scratch("hook-after-run-held");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        publish(&app, &shipments("after run"), &settings(4)).await;
        let runner = Runner::new(
            app.db.clone(),
            app.runtime.clone(),
            Arc::new(routines::Silent),
            RunnerOptions {
                hold_dispatch: true,
                settings: Arc::new(|| settings(4)),
                after_run_timeout: Duration::from_millis(200),
                ..RunnerOptions::default()
            },
        );
        let port = port_of(&runner).await;
        let reply = ship(port, "SH-42", 20.0).await;
        assert_eq!(reply.status, 202, "{:?}", reply.body);
        assert_eq!(reply.body["status"], "queued");
        let run_id = reply.body["runId"].as_str().unwrap().to_string();
        let queued = app.db.with(|s| s.queued_run(&run_id)).unwrap().unwrap();
        assert_eq!(queued.state, QueueState::Queued);
    });
}

/// Phase 5 turned published webhooks on: on by default, a webhook
/// publishes. Turned off, a webhook can't be published and the runner
/// serves nothing; on again, it serves, and off again it stops.
#[test]
fn published_webhooks_follow_their_setting() {
    let dir = scratch("hook-setting");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        assert!(RoutineSettings::default().published_webhooks);
        let wf = shipments("after run");
        app.db.with(|s| s.import(&wf)).unwrap();
        let off = RoutineSettings {
            published_webhooks: false,
            ..RoutineSettings::default()
        };
        let refused = routines::publish_with(&app.db, app.runtime.engine(), SHIPMENTS, &off)
            .await
            .unwrap_err();
        assert!(
            refused.contains("published webhooks are turned off"),
            "{refused}"
        );
        assert_eq!(app.db.with(|s| s.published(SHIPMENTS)).unwrap(), None);

        // The services keep it (in memory here; in the data folder's
        // routine-settings.json otherwise), and publish by it.
        assert_eq!(app.routines.settings(), RoutineSettings::default());
        app.routines.save_settings(off.clone()).unwrap();
        assert!(app.routines.publish(SHIPMENTS).await.is_err());
        app.routines.save_settings(settings(4)).unwrap();
        app.routines.publish(SHIPMENTS).await.unwrap();

        // The runner follows the setting each time round.
        let on = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let runner = Runner::new(
            app.db.clone(),
            app.runtime.clone(),
            Arc::new(routines::Silent),
            RunnerOptions {
                settings: {
                    let on = on.clone();
                    Arc::new(move || RoutineSettings {
                        published_webhooks: on.load(std::sync::atomic::Ordering::SeqCst),
                        ..settings(4)
                    })
                },
                ..RunnerOptions::default()
            },
        );
        runner.serve_webhooks().await;
        assert_eq!(runner.webhook_port().await, None);
        on.store(true, std::sync::atomic::Ordering::SeqCst);
        let port = port_of(&runner).await;
        on.store(false, std::sync::atomic::Ordering::SeqCst);
        runner.serve_webhooks().await;
        assert_eq!(runner.webhook_port().await, None);
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err()
        );
    });
}

/// Only the kinds a routine may run unattended publish: Shipment
/// Intake's webhook, code and if are in; Call workflow, AI tools, file
/// writes, HTTP and plugin nodes stay out. Two routines can't serve the
/// same webhook path.
#[test]
fn disallowed_kinds_are_refused_at_publish() {
    let dir = scratch("hook-kinds");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let on = settings(4);
        for kind in ["trigger.webhook", "logic.code", "logic.if"] {
            assert!(routines::ALLOWED_KINDS.contains(&kind), "{kind}");
        }
        for (kind, config) in [
            ("logic.call_workflow", json!({ "workflow": "x" })),
            ("ai.agent", json!({ "prompt": "x" })),
            ("ai.mcp_tools", json!({})),
            ("output.write_file", json!({ "path": "~/x.txt" })),
            ("data.http", json!({ "url": "https://example.com" })),
            ("plugin.acme.echo", json!({})),
        ] {
            let mut wf = shipments("after run");
            wf.id = format!("with-{kind}");
            wf.nodes.push(
                serde_json::from_value(json!({
                    "id": "extra", "kind": kind, "label": "Extra",
                    "position": { "x": 0, "y": 0 }, "config": config
                }))
                .unwrap(),
            );
            let hook = wf.nodes.iter_mut().find(|n| n.id == "hook").unwrap();
            hook.config["path"] = json!(format!("p-{kind}"));
            app.db.with(|s| s.import(&wf)).unwrap();
            let refused = routines::publish_with(&app.db, app.runtime.engine(), &wf.id, &on)
                .await
                .unwrap_err();
            assert!(
                refused.contains(&format!(
                    "“Extra” ({kind}) can't run as a published routine"
                )),
                "{kind}: {refused}"
            );
            assert_eq!(app.db.with(|s| s.published(&wf.id)).unwrap(), None);
        }

        // A step reusing a saved result would never run once published (#306).
        let mut frozen = shipments("after run");
        frozen.id = "frozen".into();
        let hook = frozen.nodes.iter_mut().find(|n| n.id == "hook").unwrap();
        hook.config["path"] = json!("p-frozen");
        let step = frozen.nodes.iter_mut().find(|n| n.id != "hook").unwrap();
        step.label = Some("Frozen".into());
        step.pinned = Some(serde_json::Map::from_iter([(
            "out".to_string(),
            json!("saved"),
        )]));
        app.db.with(|s| s.import(&frozen)).unwrap();
        let refused = routines::publish_with(&app.db, app.runtime.engine(), "frozen", &on)
            .await
            .unwrap_err();
        assert!(
            refused.contains("“Frozen” uses a saved result instead of running"),
            "{refused}"
        );
        assert_eq!(app.db.with(|s| s.published("frozen")).unwrap(), None);

        // Shipment Intake itself publishes; a second routine on its path
        // doesn't.
        publish(&app, &shipments("after run"), &on).await;
        let mut twin = shipments("after run");
        twin.id = "twin".into();
        twin.name = "Twin".into();
        app.db.with(|s| s.import(&twin)).unwrap();
        let refused = routines::publish_with(&app.db, app.runtime.engine(), "twin", &on)
            .await
            .unwrap_err();
        assert!(
            refused.contains("/hooks/shipments is served by “Shipment Intake”"),
            "{refused}"
        );
    });
}

fn run_id(reply: &Reply) -> String {
    reply.body["runId"].as_str().unwrap().to_string()
}

/// Phase 5's acceptance test. An async (respond immediately) Shipment
/// Intake delivery is acknowledged, and the runner stops before dispatch.
/// A new runner starts with dispatch held; a draft that keeps the same
/// binding (the webhook's path) is published, and the delivery is resent:
/// it is answered with the original run, nothing new is queued, and once
/// dispatch is released History shows that one run, with its original id
/// and revision. A new delivery runs on the new revision.
#[test]
fn a_retry_across_a_restart_and_a_republish_runs_once() {
    let dir = scratch("hook-retry");
    let path = dir.join("minicoder.db");
    let (first, first_revision) = session(async || {
        let app = services(&path, Arc::new(Host::default()));
        publish(&app, &shipments("immediately"), &settings(4)).await;
        let runner = runner(&app, settings(4), true);
        let cancel = start(&runner);
        let port = port_of(&runner).await;
        let reply = ship(port, "SH-41", 19.5).await;
        assert_eq!(reply.status, 202, "{:?}", reply.body);
        let id = run_id(&reply);
        let queued = app.db.with(|s| s.queued_run(&id)).unwrap().unwrap();
        assert_eq!(queued.state, QueueState::Queued);
        cancel.cancel();
        (id, queued.revision_id)
    });

    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let runner = runner(&app, settings(4), true);
        let recovered = runner.recover().await.unwrap();
        assert_eq!(recovered.queued, std::slice::from_ref(&first));
        let cancel = start(&runner);
        let port = port_of(&runner).await;

        // A new draft, same binding: only the Display's title changes.
        let mut draft = shipments("immediately");
        let standard = draft.nodes.iter_mut().find(|n| n.id == "standard").unwrap();
        standard.config["title"] = json!("Standard handling (v2)");
        app.db.with(|s| s.save(&draft)).unwrap();
        let second_revision =
            routines::publish_with(&app.db, app.runtime.engine(), SHIPMENTS, &settings(4))
                .await
                .unwrap();
        assert_eq!(second_revision.number, 2);

        // The resend: the original run's id, marked as a replay, and still
        // one queued run.
        let resent = ship(port, "SH-41", 19.5).await;
        assert_eq!(resent.status, 202, "{:?}", resent.body);
        assert_eq!(run_id(&resent), first);
        assert!(
            resent.head.contains("idempotent-replayed: true"),
            "{}",
            resent.head
        );
        let queue = app.db.with(|s| s.queue(Some(SHIPMENTS))).unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].revision_id, first_revision);

        runner.hold(false);
        let record = until(|| {
            app.db
                .with(|s| s.load_run(&first))
                .ok()
                .filter(|r| r.status.is_finished())
        })
        .await;
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        let history = app.routines.history(SHIPMENTS).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].run.id, first);
        assert_eq!(history[0].revision_id, first_revision);
        assert_eq!(history[0].shown[0].title, "Standard handling");

        // Sent once more after it ran: still that run, still one in History.
        let late = ship(port, "SH-41", 19.5).await;
        assert_eq!((late.status, run_id(&late)), (202, first.clone()));
        assert_eq!(app.routines.history(SHIPMENTS).await.unwrap().len(), 1);

        // A new delivery is its own run, on the new revision.
        let next = ship(port, "SH-50", 3.0).await;
        assert_eq!(next.status, 202, "{:?}", next.body);
        let next_id = run_id(&next);
        assert_ne!(next_id, first);
        let record = until(|| {
            app.db
                .with(|s| s.load_run(&next_id))
                .ok()
                .filter(|r| r.status.is_finished())
        })
        .await;
        assert_eq!(record.status, RunStatus::Succeeded);
        let history = app.routines.history(SHIPMENTS).await.unwrap();
        assert_eq!(history.len(), 2);
        let newest = history.iter().find(|h| h.run.id == next_id).unwrap();
        assert_eq!(newest.revision_id, second_revision.id);
        assert_eq!(newest.shown[0].title, "Standard handling (v2)");
        cancel.cancel();
    });
}

/// Copies of one delivery sent at once get one run between them, and a
/// retry still gets that run's id when the queue is full (a new delivery
/// is refused with 429 there).
#[test]
fn concurrent_copies_and_retries_at_capacity_get_the_same_run() {
    let dir = scratch("hook-concurrent");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        publish(&app, &shipments("immediately"), &settings(1)).await;
        let runner = runner(&app, settings(1), true);
        let cancel = start(&runner);
        let port = port_of(&runner).await;

        const COPIES: usize = 8;
        let copies: Vec<_> = (0..COPIES)
            .map(|_| tokio::spawn(async move { ship(port, "SH-41", 19.5).await }))
            .collect();
        let mut replies = Vec::new();
        for copy in copies {
            replies.push(copy.await.unwrap());
        }
        assert!(
            replies.iter().all(|r| r.status == 202),
            "{:?}",
            replies.iter().map(|r| &r.body).collect::<Vec<_>>()
        );
        let first = run_id(&replies[0]);
        assert!(replies.iter().all(|r| run_id(r) == first));
        let replayed = replies
            .iter()
            .filter(|r| r.head.contains("idempotent-replayed: true"))
            .count();
        assert_eq!(replayed, COPIES - 1);
        assert_eq!(app.db.with(|s| s.queue(Some(SHIPMENTS))).unwrap().len(), 1);

        // The queue (capacity 1) is full: a new delivery is refused, a
        // retry of the queued one is answered with its run.
        let full = ship(port, "SH-42", 20.0).await;
        assert_eq!(full.status, 429, "{:?}", full.body);
        let retry = ship(port, "SH-41", 19.5).await;
        assert_eq!((retry.status, run_id(&retry)), (202, first.clone()));
        assert_eq!(app.db.with(|s| s.queue(Some(SHIPMENTS))).unwrap().len(), 1);

        runner.hold(false);
        until(|| {
            app.db
                .with(|s| s.load_run(&first))
                .ok()
                .filter(|r| r.status.is_finished())
        })
        .await;
        let history = app.routines.history(SHIPMENTS).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].run.id, first);
        cancel.cancel();
    });
}

/// A webhook with a delivery-id header requires it: without it (or with
/// it empty) the request is refused with 400 and nothing is saved. One
/// without the setting takes requests as before, each its own run.
#[test]
fn a_missing_delivery_id_is_refused_when_required() {
    let dir = scratch("hook-missing-id");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        publish(&app, &shipments("immediately"), &settings(4)).await;
        let runner = runner(&app, settings(4), true);
        let cancel = start(&runner);
        let port = port_of(&runner).await;
        let body = r#"{"id":"SH-1","weightKg":1}"#;
        for headers in [
            format!("x-webhook-secret: {SECRET}\r\n"),
            format!("x-webhook-secret: {SECRET}\r\nx-delivery-id:  \r\n"),
        ] {
            let refused = post(port, "/hooks/shipments", &headers, body).await;
            assert_eq!(refused.status, 400, "{:?}", refused.body);
            assert!(
                refused.body["error"]
                    .as_str()
                    .unwrap()
                    .contains("x-delivery-id"),
                "{:?}",
                refused.body
            );
        }
        let too_long = post(
            port,
            "/hooks/shipments",
            &format!(
                "x-webhook-secret: {SECRET}\r\nx-delivery-id: {}\r\n",
                "x".repeat(201)
            ),
            body,
        )
        .await;
        assert_eq!(too_long.status, 400);
        assert!(
            app.db
                .with(|s| s.queue(Some(SHIPMENTS)))
                .unwrap()
                .is_empty()
        );

        // Without a delivery-id header configured: no id needed, and the
        // same request twice is two runs.
        let mut plain = shipments("immediately");
        let hook = plain.nodes.iter_mut().find(|n| n.id == "hook").unwrap();
        hook.config["deliveryIdHeader"] = json!("");
        app.db.with(|s| s.save(&plain)).unwrap();
        routines::publish_with(&app.db, app.runtime.engine(), SHIPMENTS, &settings(4))
            .await
            .unwrap();
        let headers = format!("x-webhook-secret: {SECRET}\r\n");
        let a = post(port, "/hooks/shipments", &headers, body).await;
        let b = post(port, "/hooks/shipments", &headers, body).await;
        assert_eq!((a.status, b.status), (202, 202));
        assert_ne!(run_id(&a), run_id(&b));
        cancel.cancel();
    });
}
