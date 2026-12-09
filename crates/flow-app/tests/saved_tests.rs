//! Phase 6 of docs/PUBLISHED-ROUTINES-PLAN.md: saved workflow tests.
//! Shipment Intake's two boundary deliveries (19.5 kg and 20 kg) run on
//! the published routine, are saved from History as tests (with values
//! redacted), and are run again from a reopened database: both pass, and
//! a 21 kg threshold in the draft fails the 20 kg case on the route it
//! took. Test runs leave History and the runner's queue as they were.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use flow_app::AppServices;
use flow_app::cases::{Expectation, NewCase, REDACTED};
use flow_app::routines::{self, RoutineSettings, Runner, RunnerOptions};
use flow_core::Workflow;
use flow_core::run::RunStatus;
use flow_runtime::RunRequest;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const SHIPMENTS: &str = "cli-shipment-intake";
const SECRET: &str = "phase-6-test-secret";

fn settings() -> RoutineSettings {
    RoutineSettings {
        published_webhooks: true,
        webhook_port: 0,
        queue_capacity: 8,
        ..RoutineSettings::default()
    }
}

fn shipments() -> Workflow {
    let mut wf = example("shipment-intake.json");
    let hook = wf.nodes.iter_mut().find(|n| n.id == "hook").unwrap();
    hook.config["secret"] = json!(SECRET);
    hook.config["respond"] = json!("after run");
    wf
}

fn runner(app: &AppServices) -> Runner {
    Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            poll: Duration::from_millis(50),
            settings: Arc::new(settings),
            ..RunnerOptions::default()
        },
    )
}

/// Sends a shipment to the runner; answers the HTTP status.
async fn ship(port: u16, id: &str, weight: f64) -> u16 {
    let body = json!({ "id": id, "weightKg": weight }).to_string();
    let request = format!(
        "POST /hooks/shipments?depot=east HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\nx-webhook-secret: {SECRET}\r\nx-delivery-id: del-{id}\r\nx-customer-ref: acme-4471\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    String::from_utf8(raw).unwrap()[9..12].parse().unwrap()
}

/// The History run whose shipment had this id.
async fn run_of(app: &AppServices, id: &str) -> String {
    app.routines
        .history(SHIPMENTS)
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.run.input["body"]["id"] == id)
        .map(|r| r.run.id)
        .unwrap_or_else(|| panic!("no run for {id}"))
}

/// What a test run must leave alone: History and the queue.
fn footprint(app: &AppServices) -> (Vec<String>, usize) {
    app.db
        .with(|s| {
            let runs = s.list_runs(SHIPMENTS)?.into_iter().map(|r| r.id).collect();
            Ok((runs, s.queue(Some(SHIPMENTS))?.len()))
        })
        .unwrap()
}

/// Saves the run as a test named `name`, redacting the customer header
/// and the delivery id.
async fn save(app: &AppServices, run_id: &str, name: &str) -> flow_app::cases::TestCase {
    let draft = app.routines.capture_test(run_id).await.unwrap();
    assert_eq!(draft.trigger_node, "hook");
    assert_eq!(draft.trigger_label, "Shipment request");
    // Headers start out marked for redaction; the body doesn't.
    let suggested = |p: &str| {
        draft
            .fields
            .iter()
            .find(|f| f.path == p)
            .unwrap_or_else(|| panic!("no field {p}"))
            .suggest_redact
    };
    assert!(suggested("/headers/x-customer-ref"));
    assert!(!suggested("/body/weightKg"));
    // The runner never stored the secret, so there's nothing to redact.
    assert!(!draft.fields.iter().any(|f| f.path.contains("secret")));
    app.routines
        .save_test(NewCase {
            id: None,
            recorded: None,
            workflow_id: draft.workflow_id,
            name: name.into(),
            trigger_node: draft.trigger_node,
            input: draft.input,
            redact: vec![
                "/headers/x-customer-ref".into(),
                "/headers/x-delivery-id".into(),
            ],
            expectations: draft.expectations,
            source_run_id: Some(run_id.into()),
        })
        .await
        .unwrap()
}

#[test]
fn saved_boundary_cases_catch_a_changed_threshold() {
    let dir = scratch("saved-tests");
    let path = dir.join("minicoder.db");

    // Session 1: the routine runs both deliveries; each is saved as a test.
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        app.db.with(|s| s.import(&shipments())).unwrap();
        routines::publish_with(&app.db, app.runtime.engine(), SHIPMENTS, &settings())
            .await
            .unwrap();
        let runner = runner(&app);
        let cancel = CancellationToken::new();
        tokio::spawn({
            let (runner, cancel) = (runner.clone(), cancel.clone());
            async move { runner.run(cancel).await }
        });
        runner.serve_webhooks().await;
        let port = runner.webhook_port().await.unwrap();
        assert_eq!(ship(port, "SH-41", 19.5).await, 200);
        assert_eq!(ship(port, "SH-42", 20.0).await, 200);
        assert_eq!(ship(port, "SH-43", 0.0).await, 500);
        cancel.cancel();

        let light = run_of(&app, "SH-41").await;
        let heavy = run_of(&app, "SH-42").await;
        let saved = save(&app, &light, "19.5 kg goes to standard handling").await;
        assert_eq!(
            saved.expectations,
            [
                Expectation::Branch {
                    node: "threshold".into(),
                    port: "false".into()
                },
                Expectation::Shown {
                    node: "standard".into(),
                    title: json!("Standard handling"),
                    value: json!({ "id": "SH-41", "weightKg": 19.5, "depot": "east" }),
                },
            ]
        );
        save(&app, &heavy, "20 kg goes to manual handling").await;

        // A run that failed isn't a test case.
        let bad = run_of(&app, "SH-43").await;
        let refused = app.routines.capture_test(&bad).await.unwrap_err();
        assert!(refused.contains("succeeded"), "{refused}");
    });

    // Session 2: the database reopened. The cases are still there,
    // redacted, and outlive the runs they came from.
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let tests = app.routines.tests(SHIPMENTS).await.unwrap();
        assert_eq!(tests.len(), 2);
        for t in &tests {
            assert_eq!(
                t.redacted,
                ["/headers/x-customer-ref", "/headers/x-delivery-id"]
            );
            assert_eq!(t.input["headers"]["x-customer-ref"], REDACTED);
            assert_eq!(t.input["headers"]["x-delivery-id"], REDACTED);
            assert_eq!(t.input["query"]["depot"], "east");
            assert!(t.deleted_nodes.is_empty());
        }
        let source = tests[0].source_run_id.clone().unwrap();
        app.db.with(|s| s.delete_run(&source)).unwrap();

        let before = footprint(&app);
        let report = app.routines.run_tests(SHIPMENTS, None).await.unwrap();
        assert_eq!((report.passed, report.failed), (2, 0), "{report:#?}");
        assert!(
            report
                .cases
                .iter()
                .all(|c| c.status == Some(RunStatus::Succeeded))
        );
        assert_eq!(
            footprint(&app),
            before,
            "a test run touches no History or queue"
        );

        // The draft's threshold moves to 21 kg: the 20 kg case fails, on
        // the route it took.
        let mut draft = app.db.with(|s| s.load(SHIPMENTS)).unwrap();
        let threshold = draft
            .nodes
            .iter_mut()
            .find(|n| n.id == "threshold")
            .unwrap();
        threshold.config["condition"] = json!("{{ input.weightKg >= 21 }}");
        app.db.with(|s| s.save(&draft)).unwrap();
        let report = app.routines.run_tests(SHIPMENTS, None).await.unwrap();
        assert_eq!((report.passed, report.failed), (1, 1), "{report:#?}");
        let failed = report.cases.iter().find(|c| !c.passed).unwrap();
        assert_eq!(failed.name, "20 kg goes to manual handling");
        assert_eq!(failed.error, None, "the run itself succeeded");
        let route = &failed.assertions[0];
        assert!(!route.passed);
        assert_eq!(route.node_label, "20 kg or heavier?");
        assert_eq!(
            (&route.expected, &route.actual),
            (&json!("true"), &json!("false"))
        );
        assert_eq!(
            route.message,
            "“20 kg or heavier?” took “false”, expected “true”"
        );
        let shown = &failed.assertions[1];
        assert!(!shown.passed);
        assert_eq!(shown.node_label, "Manual handling");
        assert_eq!(shown.actual, Value::Null);
        assert_eq!(
            shown.message,
            "“Manual handling” didn't run; “Standard handling” showed instead"
        );
        assert_eq!(footprint(&app), before);
        // The published revision still routes 20 kg to manual handling.
        let published = app.db.with(|s| s.published(SHIPMENTS)).unwrap().unwrap();
        assert_eq!(published.number, 1);

        // A deleted node: its assertions are flagged, and fail.
        draft.nodes.retain(|n| n.id != "review");
        draft.edges.retain(|e| e.target != "review");
        app.db.with(|s| s.save(&draft)).unwrap();
        let tests = app.routines.tests(SHIPMENTS).await.unwrap();
        assert_eq!(tests[1].deleted_nodes, ["review"]);
        assert!(tests[0].deleted_nodes.is_empty());
        let report = app.routines.run_tests(SHIPMENTS, None).await.unwrap();
        let heavy = report
            .cases
            .iter()
            .find(|c| c.name.starts_with("20"))
            .unwrap();
        let gone = heavy.assertions.iter().find(|a| a.node_deleted).unwrap();
        assert!(!gone.passed);
        assert_eq!(gone.node_label, "review");
        assert!(gone.message.contains("deleted"), "{}", gone.message);

        // Only some cases, by id.
        let only = [tests[0].id.clone()];
        let report = app
            .routines
            .run_tests(SHIPMENTS, Some(&only))
            .await
            .unwrap();
        assert_eq!((report.passed, report.failed), (1, 0));
        assert_eq!(footprint(&app), before);
    });
}

/// A run from the editor (Run, with the Webhook's test body) can be saved
/// too: its trigger node emitted the input. Nodes a routine can't use
/// refuse, both when saving and when running.
#[test]
fn editor_runs_save_and_unsupported_kinds_refuse() {
    let dir = scratch("saved-tests-editor");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let wf = shipments();
        app.db.with(|s| s.import(&wf)).unwrap();
        let started = app
            .runtime
            .start(RunRequest::new(wf.clone(), Value::Null), Arc::new(|_| {}))
            .unwrap();
        let record = started.wait().await.unwrap();
        assert_eq!(record.status, RunStatus::Succeeded);
        let draft = app.routines.capture_test(&record.id).await.unwrap();
        assert_eq!(draft.trigger_node, "hook");
        assert_eq!(
            draft.input["body"],
            json!({ "id": "SH-42", "weightKg": 20 })
        );
        assert_eq!(draft.name, "id SH-42, weightKg 20");
        let saved = app
            .routines
            .save_test(NewCase {
                id: None,
                recorded: None,
                workflow_id: wf.id.clone(),
                name: "  ".into(),
                trigger_node: draft.trigger_node.clone(),
                input: draft.input.clone(),
                redact: vec![],
                expectations: draft.expectations.clone(),
                source_run_id: None,
            })
            .await;
        assert!(saved.is_err(), "a test needs a name");
        app.routines
            .save_test(NewCase {
                id: None,
                recorded: None,
                workflow_id: wf.id.clone(),
                name: draft.name.clone(),
                trigger_node: draft.trigger_node,
                input: draft.input,
                redact: vec![],
                expectations: draft.expectations,
                source_run_id: Some(record.id.clone()),
            })
            .await
            .unwrap();
        assert!(app.routines.run_tests(&wf.id, None).await.unwrap().ok());

        // An HTTP node in the draft: tests can't run it.
        let mut draft = app.db.with(|s| s.load(&wf.id)).unwrap();
        let mut http = draft.nodes[1].clone();
        http.id = "fetch".into();
        http.kind = "data.http".into();
        http.label = Some("Fetch rates".into());
        http.config = json!({ "url": "https://example.com" });
        draft.nodes.push(http);
        app.db.with(|s| s.save(&draft)).unwrap();
        let report = app.routines.run_tests(&wf.id, None).await.unwrap();
        assert_eq!(report.failed, 1);
        let error = report.cases[0].error.clone().unwrap();
        assert!(
            error.contains("Saved tests can’t replay “Fetch rates”"),
            "{error}"
        );
        assert_eq!(app.db.with(|s| s.list_runs(&wf.id)).unwrap().len(), 1);
    });
    let _ = std::fs::remove_dir_all(Path::new(&dir));
}

/// Run in the editor fires every trigger, so Singapore Shift Brief's run
/// shows both its scheduled pulse and its manual handover. A test replays
/// one trigger: the capture picks the Manual trigger Preview filled in and
/// offers only the checks on its branch, so the unchanged draft passes.
#[test]
fn a_run_of_several_triggers_saves_a_passing_single_trigger_test() {
    let dir = scratch("saved-tests-two-triggers");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let wf = example("shift-brief.json");
        app.db.with(|s| s.import(&wf)).unwrap();
        let started = app
            .runtime
            .start(
                RunRequest::new(wf.clone(), json!({ "note": "Night shift handed over" })),
                Arc::new(|_| {}),
            )
            .unwrap();
        let record = started.wait().await.unwrap();
        assert_eq!(record.status, RunStatus::Succeeded);
        let shown: Vec<_> = flow_runtime::shown(&record)
            .into_iter()
            .map(|s| s.node)
            .collect();
        assert!(shown.contains(&"scheduled".to_string()), "{shown:?}");
        assert!(shown.contains(&"manual".to_string()), "{shown:?}");

        let draft = app.routines.capture_test(&record.id).await.unwrap();
        assert_eq!(draft.trigger_node, "desk");
        assert_eq!(draft.trigger_label, "Handover form");
        let checked: Vec<&str> = draft.expectations.iter().map(|e| e.node()).collect();
        assert_eq!(checked, ["manual"], "only the replayed branch is checked");

        app.routines
            .save_test(NewCase {
                id: None,
                recorded: None,
                workflow_id: wf.id.clone(),
                name: draft.name.clone(),
                trigger_node: draft.trigger_node,
                input: draft.input,
                redact: vec![],
                expectations: draft.expectations,
                source_run_id: Some(record.id.clone()),
            })
            .await
            .unwrap();
        let report = app.routines.run_tests(&wf.id, None).await.unwrap();
        assert!(report.ok(), "{report:?}");
    });
    let _ = std::fs::remove_dir_all(Path::new(&dir));
}

/// Echo hook needs nothing set up, so its first Preview run with no edits
/// must succeed: the Webhook's test body carries the `msg` it replies with.
#[test]
fn echo_hook_template_runs_without_edits() {
    let dir = scratch("echo-hook-first-run");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let wf = example("echo-hook.json");
        let started = app
            .runtime
            .start(RunRequest::new(wf, Value::Null), Arc::new(|_| {}))
            .unwrap();
        let record = started.wait().await.unwrap();
        assert_eq!(record.status, RunStatus::Succeeded, "{record:?}");
        let shown = flow_runtime::shown(&record);
        assert_eq!(shown[0].value, json!("got hello"));
    });
    let _ = std::fs::remove_dir_all(Path::new(&dir));
}
