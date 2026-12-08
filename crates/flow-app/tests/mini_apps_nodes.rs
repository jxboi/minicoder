//! MINI-APPS-PLAN Phase 3: mini apps in workflows. The release check (the
//! RSVP example in `docs/examples/cli`: one Try it submission and three
//! stand-in emails, with a quota of 2), exactly-once starts across a
//! restart, the loop guard, the check shared by the page and **Add to mini
//! app**, the delete refusal, and field bindings checked when triggers go
//! on.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::microsoft::*;
use common::*;
use flow_ai::testing::Scripted;
use flow_app::AppServices;
use flow_app::events::{EventDraft, RecordStatus};
use flow_app::mini_apps::{MiniAppDraft, RecordQuery, RecordSource};
use flow_core::Workflow;
use flow_core::run::{RunRecord, RunStatus};
use flow_runtime::RunRequest;
use serde_json::{Map, Value, json};

const PATRON: &str = "cli-register-patron";
const EMAIL: &str = "cli-rsvp-from-email";
const RSVP_FOLDER: &str = "AAMkRsvp";

fn values(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

/// Loads `docs/examples/cli/mini-apps/gala-rsvp.json` the way the capture
/// script does through `POST /api/<command>`: the event, then the app
/// linked to it. Answers the app's id.
async fn load_gala(app: &AppServices) -> String {
    let path = repo().join("docs/examples/cli/mini-apps/gala-rsvp.json");
    let file: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let draft: EventDraft = serde_json::from_value(file["event"].clone()).unwrap();
    let event = app.events.save(draft).await.unwrap();
    let mut draft: MiniAppDraft = serde_json::from_value(file["miniApp"].clone()).unwrap();
    draft.settings.event.event_ids = vec![event.id];
    let gala = app.mini_apps.save(draft).await.unwrap();
    assert_eq!(gala.slug, "gala-rsvp", "the examples name it by this slug");
    gala.id
}

async fn runs_of(app: &AppServices, workflow: &str, n: usize) -> Vec<RunRecord> {
    let db = app.db.clone();
    let workflow = workflow.to_string();
    until(|| {
        let runs = db.with(|s| s.list_runs(&workflow)).unwrap();
        let done = runs
            .iter()
            .filter(|r| r.status != RunStatus::Running)
            .count();
        (runs.len() >= n && done == runs.len()).then(|| {
            runs.iter()
                .map(|r| db.with(|s| s.load_run(&r.id)).unwrap())
                .collect::<Vec<_>>()
        })
    })
    .await
}

/// What *Register patron* emailed once the stand-in has `n` sends: each
/// subject and HTML body.
async fn sends(ms: &FakeMicrosoft, n: usize) -> Vec<(String, String)> {
    until(|| {
        let sent = ms.state.lock().unwrap().sent.clone();
        (sent.len() >= n).then(|| {
            sent.iter()
                .map(|(_, p)| {
                    let m = &p["message"];
                    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
                    (text(&m["subject"]), text(&m["body"]["content"]))
                })
                .collect()
        })
    })
    .await
}

async fn run_by_hand(app: &AppServices, wf: Workflow, trigger: &str) -> RunRecord {
    let request = RunRequest::new(wf, json!({})).with_options(flow_engine::RunOptions {
        trigger: Some(trigger.into()),
        ..Default::default()
    });
    let started = app.runtime.start(request, Arc::new(|_| {})).unwrap();
    started.wait().await.unwrap()
}

fn rsvp_email(id: &str, subject: &str, from: &str, minutes_ago: i64) -> Value {
    message(id, &format!("conv-{id}"), subject, from, minutes_ago)
}

#[test]
fn rsvp_example_release_check() {
    let dir = scratch("mini-apps-nodes");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let ms = rt.block_on(FakeMicrosoft::start());
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    // AI extract's answers, one per email, newest email first (the order
    // the loop takes them in).
    let model = Arc::new(
        Scripted::new()
            .text(r#"{"patron_name":"Bo Chen","email":"bo@acme.test","event":"gala night"}"#)
            .text(r#"{"patron_name":"Cy Tan","email":"cy@acme.test","event":"Gala Night","guests":1}"#)
            .text(r#"{"patron_name":"Dee Lim","email":"dee@acme.test","event":""}"#),
    );
    let ai = Arc::new(flow_ai::Ai::with_provider(model.clone()));
    let host = Arc::new(Host::default());
    let app = services_with_microsoft_ai(&path, host, ms.microsoft(), keys, ai);

    rt.block_on(async {
        connect(&app).await;
        // Register patron emails each patron (Phase 3b).
        reconnect_to_send(&app, true).await;
        let gala = load_gala(&app).await;
        let mut patron = example("register-patron.json");
        for node in &mut patron.nodes {
            if node.kind == flow_nodes::kinds::MINI_APP_EMAIL {
                node.config["approve"] = false.into();
            }
        }
        let mut email = example("rsvp-from-email.json");
        for n in &mut email.nodes {
            if n.id == "mail" {
                n.config["folder"] = json!(RSVP_FOLDER);
                n.config["account"] = json!(ACCOUNT);
            }
        }
        app.db.with(|s| s.import(&patron)).unwrap();
        app.db.with(|s| s.import(&email)).unwrap();
        flow_app::triggers::enable(&app.db, &app.triggers, PATRON)
            .await
            .unwrap();

        // One Try it submission.
        let ada = app
            .mini_apps
            .submit(
                &gala,
                values(json!({ "patron_name": "Ada Lovelace", "email": "ada@example.com", "event": "Gala Night" })),
            )
            .await
            .unwrap()
            .record;
        assert_eq!((ada.source, ada.status), (RecordSource::Practice, Some(RecordStatus::Confirmed)));
        runs_of(&app, PATRON, 1).await;
        let sent = sends(&ms, 1).await;
        assert_eq!(sent[0].0, "You're registered for Gala Night");
        assert!(
            sent[0].1.contains(&format!(
                "on Tue 12 Jan 2027, 19:00 +08. Your confirmation number is <strong>{}</strong>",
                ada.confirmation
            )),
            "{}",
            sent[0].1
        );

        // Three stand-in emails: Bo takes the last seat, Cy finds the
        // event full, Dee names no event.
        ms.deliver(RSVP_FOLDER, rsvp_email("m-dee", "Count me in", "Dee", 3));
        ms.deliver(RSVP_FOLDER, rsvp_email("m-cy", "RSVP: Gala Night", "Cy", 2));
        ms.deliver(RSVP_FOLDER, rsvp_email("m-bo", "RSVP for gala night", "Bo", 1));
        let run = run_by_hand(&app, email.clone(), "every").await;
        let whole = serde_json::to_string(&run).unwrap();
        assert!(whole.contains("Event: Required"), "Dee's step failed with the field message");

        let page = app
            .mini_apps
            .records(&gala, RecordQuery::default())
            .await
            .unwrap();
        let rows: Vec<_> = page
            .records
            .iter()
            .rev()
            .map(|r| (r.values["patron_name"].as_str().unwrap().to_string(), r.source, r.status))
            .collect();
        assert_eq!(
            rows,
            [
                ("Ada Lovelace".into(), RecordSource::Practice, Some(RecordStatus::Confirmed)),
                ("Bo Chen".into(), RecordSource::Workflow, Some(RecordStatus::Confirmed)),
                ("Cy Tan".into(), RecordSource::Workflow, Some(RecordStatus::Full)),
            ],
            "Dee's email added no record"
        );
        for r in &page.records[..2] {
            assert_eq!(r.source_run.as_deref(), Some(run.id.as_str()));
        }
        assert_eq!(page.records[1].values["event"], "Gala Night", "matched by name, case ignored");

        // Three Register patron runs in History, and one email each; the
        // full one took the second branch.
        let runs = runs_of(&app, PATRON, 3).await;
        let mut said: Vec<String> = sends(&ms, 3)
            .await
            .into_iter()
            .map(|(subject, html)| format!("{subject} | {html}"))
            .collect();
        said.sort();
        assert!(said[0].starts_with("Sorry, Gala Night is full | <div><p>Hi Cy Tan,"), "{said:?}");
        assert!(!said[0].contains("GALA-"), "{said:?}");
        assert!(said[1].contains("Hi Ada Lovelace,"), "{said:?}");
        assert!(said[2].contains("Hi Bo Chen,"), "{said:?}");
        for r in &runs {
            let by = r.trigger.as_ref().unwrap();
            assert_eq!((by.kind.as_str(), by.node.as_str()), ("trigger.mini_app", "submitted"));
        }

        // Gala RSVP can't be deleted while both workflows use it.
        let confirmed = app.mini_apps.delete_state(&gala).await.unwrap();
        let refused = app.mini_apps.delete(&gala, confirmed).await.unwrap_err();
        assert_eq!(
            refused,
            "“Gala RSVP” is used by “RSVP from email” and “Register patron”. Remove its Mini app nodes there first, or delete those workflows."
        );
        flow_app::triggers::delete_workflow(&app.db, &app.triggers, PATRON)
            .await
            .unwrap();
        flow_app::triggers::delete_workflow(&app.db, &app.triggers, EMAIL)
            .await
            .unwrap();
        assert_eq!(app.mini_apps.delete(&gala, confirmed).await.unwrap(), flow_app::mini_apps::MiniAppDeleteResult::Deleted { records: 3 });
    });
}

/// A plain mini app, and two workflows listening to it: *Echo*, which adds
/// a copy of each record to the same app (its own copies mustn't start it
/// again), and *Count*, which only shows the confirmation.
fn guestbook_workflows(app_id: &str) -> (Workflow, Workflow) {
    let echo: Workflow = serde_json::from_value(json!({
        "id": "echo", "name": "Echo",
        "nodes": [
            { "id": "got", "kind": "trigger.mini_app", "position": { "x": 0, "y": 0 },
              "config": { "miniApp": app_id, "fields": ["name", "email"] } },
            { "id": "add", "kind": "output.mini_app_add", "position": { "x": 300, "y": 0 },
              "config": { "miniApp": app_id, "fields": ["name", "email"], "onInvalid": "fail" } }
        ],
        "edges": [
            { "id": "e1", "source": "got", "sourcePort": "name", "target": "add", "targetPort": "name" },
            { "id": "e2", "source": "got", "sourcePort": "email", "target": "add", "targetPort": "email" }
        ]
    }))
    .unwrap();
    let count: Workflow = serde_json::from_value(json!({
        "id": "count", "name": "Count",
        "nodes": [
            { "id": "got", "kind": "trigger.mini_app", "position": { "x": 0, "y": 0 },
              "config": { "miniApp": "guestbook", "fields": ["name", "email"] } },
            { "id": "show", "kind": "output.display", "position": { "x": 300, "y": 0 },
              "config": { "title": "Got" } }
        ],
        "edges": [
            { "id": "e1", "source": "got", "sourcePort": "confirmation", "target": "show", "targetPort": "in" }
        ]
    }))
    .unwrap();
    (echo, count)
}

async fn guestbook(app: &AppServices) -> String {
    app.mini_apps
        .save(MiniAppDraft {
            name: "Guestbook".into(),
            fields: json!([
                { "label": "Name", "name": "name", "type": "text", "required": true },
                { "label": "Email", "name": "email", "type": "email", "required": true }
            ]),
            ..Default::default()
        })
        .await
        .unwrap()
        .id
}

#[test]
fn each_listener_gets_each_record_once_and_a_run_never_restarts_itself() {
    let dir = scratch("mini-apps-once");
    let path = dir.join("minicoder.db");

    let app_id = session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let id = guestbook(&app).await;
        let (echo, count) = guestbook_workflows(&id);
        app.db.with(|s| s.import(&echo)).unwrap();
        app.db.with(|s| s.import(&count)).unwrap();
        for wf in ["echo", "count"] {
            flow_app::triggers::enable(&app.db, &app.triggers, wf)
                .await
                .unwrap();
        }
        app.mini_apps
            .submit(
                &id,
                values(json!({ "name": "Ada", "email": "ada@example.com" })),
            )
            .await
            .unwrap();
        // Echo runs once and adds its copy; Count gets both records.
        let echoes = runs_of(&app, "echo", 1).await;
        assert_eq!(
            echoes[0].status,
            RunStatus::Succeeded,
            "{:?}",
            echoes[0].error
        );
        runs_of(&app, "count", 2).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            app.db.with(|s| s.list_runs("echo")).unwrap().len(),
            1,
            "the loop guard held"
        );
        assert_eq!(app.db.with(|s| s.list_runs("count")).unwrap().len(), 2);

        let records = app
            .mini_apps
            .records(&id, RecordQuery::default())
            .await
            .unwrap()
            .records;
        let copy = &records[0];
        assert_eq!(copy.source, RecordSource::Workflow);
        assert_eq!(copy.source_run.as_deref(), Some(echoes[0].id.as_str()));
        let owed: Vec<_> = app
            .db
            .with(|s| s.record_starts(&copy.id))
            .unwrap()
            .into_iter()
            .map(|s| (s.workflow_id, s.state))
            .collect();
        assert_eq!(owed, [("count".into(), "started".into())]);
        id
    });

    // A record added while no process started runs (the triggers' switch
    // is on, the app is closed) runs on the next start, and nothing else
    // runs again.
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let record = app.db.with(|s| {
            let rev = s.mini_app_revision(&app_id, None)?;
            s.add_record(
                flow_store::mini_apps::NewRecord {
                    app_id: &app_id,
                    revision: rev.revision,
                    values: &values(json!({ "name": "Bo", "email": "bo@example.com" })),
                    source: RecordSource::Page,
                    source_run: None,
                    source_workflow: None,
                },
                &flow_app::mini_apps::check,
            )
        });
        assert!(record.is_ok());
    });
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        flow_app::triggers::restore(&app.db, &app.triggers).await;
        // Bo starts Echo once and Count once; Echo's copy of Bo starts
        // Count once more.
        runs_of(&app, "echo", 2).await;
        runs_of(&app, "count", 4).await;
        flow_app::triggers::restore(&app.db, &app.triggers).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(app.db.with(|s| s.list_runs("echo")).unwrap().len(), 2);
        assert_eq!(app.db.with(|s| s.list_runs("count")).unwrap().len(), 4);
    });
}

#[test]
fn add_to_mini_app_checks_like_the_page_and_bindings_are_checked() {
    let dir = scratch("mini-apps-check");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let id = guestbook(&app).await;
        let page_says = app
            .mini_apps
            .submit(
                &id,
                values(json!({ "name": "Bo", "email": "bo-at-example" })),
            )
            .await
            .unwrap_err();

        let adder = |on_invalid: &str| -> Workflow {
            serde_json::from_value(json!({
                "id": format!("add-{on_invalid}"), "name": format!("Add ({on_invalid})"),
                "nodes": [
                    { "id": "start", "kind": "trigger.manual", "position": { "x": 0, "y": 0 },
                      "config": { "fields": [] } },
                    { "id": "values", "kind": "data.transform", "position": { "x": 300, "y": 0 },
                      "config": { "template": "{{ {\"name\": \"Bo\", \"email\": \"bo-at-example\"} }}" } },
                    { "id": "add", "kind": "output.mini_app_add", "position": { "x": 600, "y": 0 },
                      "config": { "miniApp": "guestbook", "fields": ["name", "email"], "onInvalid": on_invalid } },
                    { "id": "show", "kind": "output.display", "position": { "x": 900, "y": 0 },
                      "config": { "title": "Errors" } }
                ],
                "edges": [
                    { "id": "e1", "source": "start", "sourcePort": "out", "target": "values", "targetPort": "in" },
                    { "id": "e2", "source": "values", "sourcePort": "out", "target": "add", "targetPort": "values" },
                    { "id": "e3", "source": "add", "sourcePort": "errors", "target": "show", "targetPort": "in" }
                ]
            }))
            .unwrap()
        };
        let failed = run_by_hand(&app, adder("fail"), "start").await;
        assert_eq!(failed.status, RunStatus::Failed);
        assert_eq!(
            failed.nodes["add"].error.as_deref(),
            Some(page_says.as_str())
        );

        let carried_on = run_by_hand(&app, adder("continue"), "start").await;
        assert_eq!(
            carried_on.status,
            RunStatus::Succeeded,
            "{:?}",
            carried_on.error
        );
        let errors = &flow_runtime::shown(&carried_on)[0].value;
        assert_eq!(
            errors,
            &json!([{ "field": "email", "label": "Email", "message": "Enter an email address" }])
        );
        let total = app
            .mini_apps
            .records(&id, RecordQuery::default())
            .await
            .unwrap()
            .total;
        assert_eq!(total, 0, "nothing was added");

        // Turning triggers on checks field bindings against the app's
        // current fields: a port and a template naming `phone` are refused.
        let (_, mut count) = guestbook_workflows(&id);
        count.edges[0].source_port = "phone".into();
        count.nodes[1].config["title"] = json!("{{ nodes.got.output.phone }}");
        app.db.with(|s| s.import(&count)).unwrap();
        let refused = flow_app::triggers::enable(&app.db, &app.triggers, "count")
            .await
            .unwrap_err();
        assert_eq!(refused, "got: “Guestbook” has no field `phone`");
    });
}
