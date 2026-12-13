//! PEOPLE-AND-LISTS-PLAN Phase 2, end to end against the stand-in
//! Microsoft. The release check: a workflow adds every confirmed guest to
//! a *Newsletter* list, a second workflow emails each member once with no
//! repeats after a restart, and removing a member fires **List changed**
//! once.

use std::sync::Arc;

use crate::common::microsoft::*;
use crate::common::*;
use flow_ai::testing::Scripted;
use flow_app::AppServices;
use flow_app::events::EventDraft;
use flow_app::lists::Who;
use flow_app::mini_apps::MiniAppDraft;
use flow_core::Workflow;
use flow_core::run::RunStatus;
use flow_nodes::mini_apps::{MiniAppData, RunRef};
use flow_runtime::RunRequest;
use serde_json::{Value, json};

struct World {
    dir: std::path::PathBuf,
    rt: tokio::runtime::Runtime,
    ms: FakeMicrosoft,
    keys: Arc<flow_ai::MemoryKeys>,
    ai: Arc<flow_ai::Ai>,
}

impl World {
    fn new(tag: &str) -> Self {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ms = rt.block_on(FakeMicrosoft::start());
        World {
            dir: scratch(tag),
            rt,
            ms,
            keys: Arc::new(flow_ai::MemoryKeys::default()),
            ai: Arc::new(flow_ai::Ai::with_provider(Arc::new(Scripted::new()))),
        }
    }

    fn app(&self) -> AppServices {
        services_with_microsoft_ai(
            &self.dir.join("minicoder.db"),
            Arc::new(Host::default()),
            self.ms.microsoft(),
            self.keys.clone(),
            self.ai.clone(),
        )
    }

    fn sent_to(&self) -> Vec<String> {
        let mut to: Vec<String> = self
            .ms
            .state
            .lock()
            .unwrap()
            .sent
            .iter()
            .map(|(_, p)| {
                p["message"]["toRecipients"][0]["emailAddress"]["address"]
                    .as_str()
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        to.sort();
        to
    }
}

impl Drop for World {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

fn graph(id: &str, name: &str, nodes: Value, edges: Value) -> Workflow {
    serde_json::from_value(json!({ "id": id, "name": name, "nodes": nodes, "edges": edges }))
        .unwrap()
}

/// *Join newsletter*: each confirmed sign-up joins *Newsletter*.
fn join() -> Workflow {
    graph(
        "join-newsletter",
        "Join newsletter",
        json!([
            { "id": "signed", "kind": "trigger.mini_app", "position": { "x": 0, "y": 0 },
              "config": { "miniApp": "gala-rsvp", "fields": ["patron_name", "email"] } },
            { "id": "confirmed", "kind": "logic.if", "position": { "x": 280, "y": 0 },
              "config": { "condition": "{{ input.status == \"confirmed\" }}" } },
            { "id": "add", "kind": "output.list_add", "position": { "x": 560, "y": 0 },
              "config": { "list": "Newsletter", "by": "record" } }
        ]),
        json!([
            { "id": "e1", "source": "signed", "sourcePort": "record", "target": "confirmed", "targetPort": "in" },
            { "id": "e2", "source": "confirmed", "sourcePort": "true", "target": "add", "targetPort": "who" }
        ]),
    )
}

/// *Send newsletter*: run by hand, emails every member.
fn send() -> Workflow {
    graph(
        "send-newsletter",
        "Send newsletter",
        json!([
            { "id": "start", "kind": "trigger.manual", "position": { "x": 0, "y": 0 }, "config": {} },
            { "id": "mail", "kind": "output.list_email", "position": { "x": 280, "y": 0 },
              "config": { "list": "Newsletter", "connection": "outlook",
                          "subject": "December news for {{ name }}",
                          "body": "Hi {{ name }}, your ID is {{ customer_id }}." } }
        ]),
        json!([{ "id": "e1", "source": "start", "sourcePort": "out", "target": "mail", "targetPort": "in" }]),
    )
}

/// *Goodbye*: runs when someone leaves *Newsletter*.
fn goodbye() -> Workflow {
    graph(
        "goodbye",
        "Goodbye",
        json!([
            { "id": "left", "kind": "trigger.list_changed", "position": { "x": 0, "y": 0 },
              "config": { "list": "Newsletter", "changes": "left" } },
            { "id": "show", "kind": "output.display", "position": { "x": 280, "y": 0 }, "config": { "title": "Left" } }
        ]),
        json!([{ "id": "e1", "source": "left", "sourcePort": "person", "target": "show", "targetPort": "in" }]),
    )
}

async fn run_by_hand(app: &AppServices, id: &str) -> flow_core::run::RunRecord {
    let wf = app.db.with(|s| s.load(id)).unwrap();
    let started = app
        .runtime
        .start(RunRequest::new(wf, Value::Null), Arc::new(|_| {}))
        .unwrap();
    started.wait().await.unwrap()
}

async fn finished(app: &AppServices, workflow: &str, n: usize) -> Vec<flow_core::run::RunSummary> {
    let db = app.db.clone();
    let workflow = workflow.to_string();
    until(|| {
        let runs = db.with(|s| s.list_runs(&workflow)).unwrap();
        (runs.len() >= n && runs.iter().all(|r| r.status != RunStatus::Running)).then_some(runs)
    })
    .await
}

#[test]
fn a_newsletter_list_fills_from_sign_ups_and_mails_each_member_once() {
    let w = World::new("lists-newsletter");
    let _rt = &w.rt;
    session(async || {
        let app = w.app();
        connect(&app).await;
        reconnect_to_send(&app, true).await;
        let path = repo().join("docs/examples/cli/mini-apps/gala-rsvp.json");
        let file: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut event: EventDraft = serde_json::from_value(file["event"].clone()).unwrap();
        event.quota = Some(2);
        let event = app.events.save(event).await.unwrap();
        let mut draft: MiniAppDraft = serde_json::from_value(file["miniApp"].clone()).unwrap();
        draft.settings.event.event_ids = vec![event.id];
        app.mini_apps.save(draft).await.unwrap();
        app.lists
            .save(None, "Newsletter".into(), false)
            .await
            .unwrap();
        for wf in [join(), send(), goodbye()] {
            app.db.with(|s| s.import(&wf)).unwrap();
        }
        for id in ["join-newsletter", "goodbye"] {
            flow_app::triggers::enable(&app.db, &app.triggers, id)
                .await
                .unwrap();
        }
        // Two confirmed guests and one who arrived when it was full.
        for (name, email) in [
            ("Ada Lovelace", "ada@example.test"),
            ("Bo Chen", "bo@example.test"),
            ("Cy Tan", "cy@example.test"),
        ] {
            MiniAppData::add(
                &app.mini_apps,
                "gala-rsvp",
                json!({ "patron_name": name, "email": email, "event": "Gala Night", "guests": 1 })
                    .as_object()
                    .unwrap()
                    .clone(),
                RunRef::default(),
            )
            .await
            .unwrap();
        }
        let joined = finished(&app, "join-newsletter", 3).await;
        assert!(
            joined.iter().all(|r| r.status == RunStatus::Succeeded),
            "{joined:?}"
        );
        let members = app.lists.members("Newsletter", false).await.unwrap();
        let mut emails: Vec<_> = members
            .iter()
            .map(|m| m.person.email.clone().unwrap())
            .collect();
        emails.sort();
        assert_eq!(
            emails,
            ["ada@example.test", "bo@example.test"],
            "only confirmed guests"
        );

        let run = run_by_hand(&app, "send-newsletter").await;
        assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
        assert_eq!(
            run.nodes["mail"].outputs.as_ref().unwrap()["sent"],
            json!(2)
        );
    });
    assert_eq!(w.sent_to(), ["ada@example.test", "bo@example.test"]);

    // After a restart, running it again sends nobody a second email.
    session(async || {
        let app = w.app();
        let run = run_by_hand(&app, "send-newsletter").await;
        assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
        // Removing a member fires List changed once; removing again, never.
        let ada = app
            .lists
            .members("Newsletter", false)
            .await
            .unwrap()
            .into_iter()
            .find(|m| m.person.email.as_deref() == Some("ada@example.test"))
            .unwrap();
        flow_app::triggers::enable(&app.db, &app.triggers, "goodbye")
            .await
            .unwrap();
        assert!(
            app.lists
                .remove("Newsletter", &ada.person.id)
                .await
                .unwrap()
                .unwrap()
                .changed
        );
        assert!(
            !app.lists
                .remove("Newsletter", &ada.person.id)
                .await
                .unwrap()
                .unwrap()
                .changed
        );
        let runs = finished(&app, "goodbye", 1).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let runs_now = app.db.with(|s| s.list_runs("goodbye")).unwrap();
        assert_eq!((runs.len(), runs_now.len()), (1, 1), "{runs_now:?}");
        let saved = app.db.with(|s| s.load_run(&runs_now[0].id)).unwrap();
        assert_eq!(saved.input["change"], "left");
        assert_eq!(saved.input["person"]["email"], "ada@example.test");
        assert!(
            app.lists
                .add("Newsletter", Who::Email("dee@example.test".into()))
                .await
                .unwrap()
                .changed
        );
    });
    assert_eq!(
        w.sent_to(),
        ["ada@example.test", "bo@example.test"],
        "no repeats"
    );
}

/// Phase 3: a gated form refuses **Try it** and workflow sign-ups from
/// anyone not on its list, in the same words, and saves nothing.
#[test]
fn a_gated_form_refuses_non_members_everywhere() {
    let w = World::new("lists-gate");
    let _rt = &w.rt;
    session(async || {
        let app = w.app();
        let members = app.lists.save(None, "Members".into(), false).await.unwrap();
        app.lists
            .add(&members.id, Who::Email("ann@example.test".into()))
            .await
            .unwrap();
        let mut draft: MiniAppDraft = serde_json::from_value(json!({
            "name": "Members only", "slug": "",
            "fields": [{ "name": "name", "label": "Name", "type": "text" }, { "name": "email", "label": "Email", "type": "email" }],
            "settings": { "gate": { "listId": members.id, "message": "" } }
        }))
        .unwrap();
        draft.id = None;
        let form = app.mini_apps.save(draft).await.unwrap();
        let values = |email: &str| {
            json!({ "name": "Guest", "email": email })
                .as_object()
                .unwrap()
                .clone()
        };
        let refused = app
            .mini_apps
            .submit(&form.id, values("bo@example.test"))
            .await
            .unwrap_err();
        assert_eq!(
            refused,
            "Sorry, this form is only for people on the Members list"
        );
        let added = MiniAppData::add(
            &app.mini_apps,
            &form.slug,
            values("bo@example.test"),
            RunRef::default(),
        )
        .await;
        assert!(
            added
                .unwrap_err()
                .message()
                .contains("only for people on the Members list")
        );
        assert!(
            app.mini_apps
                .submit(&form.id, values("ann@example.test"))
                .await
                .is_ok()
        );
        let records = app
            .mini_apps
            .records(&form.id, Default::default())
            .await
            .unwrap();
        assert_eq!(records.records.len(), 1);
    });
}

/// Phase 4, end to end against the stand-in Outlook: with *Day 1*
/// carrying over to *Day 2*, deleting *Day 2*'s guest while nothing is
/// running (the process stopped right after the delete) promotes *Day 1*'s
/// first in line onto *Day 2*; on restart *You're in* sends exactly one
/// email, with *Day 2*'s date, and a re-run sends nothing more.
#[test]
fn a_promotion_sends_one_youre_in_email_for_the_new_day() {
    let w = World::new("lists-waitlist");
    let _rt = &w.rt;
    let (waiting, day2) = session(async || {
        let app = w.app();
        connect(&app).await;
        reconnect_to_send(&app, true).await;
        app.lists
            .save(None, "Day 1 waitlist".into(), true)
            .await
            .unwrap();
        let day = |name: &str, date: &str, carry: Vec<String>| {
            serde_json::from_value::<EventDraft>(json!({
                "name": name, "starts": date, "ends": date, "allDay": true, "timeZone": "Asia/Singapore",
                "quota": 1, "overflowList": if name == "Day 1" { json!("Day 1 waitlist") } else { json!(null) },
                "carryOver": carry
            }))
            .unwrap()
        };
        let day2 = app
            .events
            .save(day("Day 2", "2026-12-16", vec![]))
            .await
            .unwrap();
        let day1 = app
            .events
            .save(day("Day 1", "2026-12-15", vec![day2.id.clone()]))
            .await
            .unwrap();
        let form: MiniAppDraft = serde_json::from_value(json!({
            "name": "Christmas registration", "slug": "christmas",
            "fields": [{ "name": "name", "label": "Name", "type": "text" },
                       { "name": "email", "label": "Email", "type": "email" },
                       { "name": "day", "label": "Day", "type": "event", "required": true }],
            "settings": { "event": { "mode": "guest_picks", "eventIds": [day1.id, day2.id] } }
        }))
        .unwrap();
        app.mini_apps.save(form).await.unwrap();
        let youre_in = graph(
            "youre-in",
            "You're in",
            json!([
                { "id": "promoted", "kind": "trigger.list_changed", "position": { "x": 0, "y": 0 },
                  "config": { "list": "Day 1 waitlist", "changes": "promoted" } },
                { "id": "mail", "kind": "output.mini_app_email", "position": { "x": 280, "y": 0 },
                  "config": { "miniApp": "christmas", "connection": "outlook", "approve": false,
                              "subject": "You're in for {{ event.name }}",
                              "body": "Hi {{ name }}, a seat freed up: see you on {{ event.starts }}." } }
            ]),
            json!([{ "id": "e1", "source": "promoted", "sourcePort": "record", "target": "mail", "targetPort": "record" }]),
        );
        app.db.with(|s| s.import(&youre_in)).unwrap();
        flow_app::triggers::enable(&app.db, &app.triggers, "youre-in")
            .await
            .unwrap();
        let add = |name: &str, email: &str, day: &str| {
            json!({ "name": name, "email": email, "day": day })
                .as_object()
                .unwrap()
                .clone()
        };
        for (name, email, d) in [
            ("Ada", "ada@example.test", "Day 1"),
            ("Bo", "bo@example.test", "Day 2"),
            ("Cy", "cy@example.test", "Day 1"),
        ] {
            MiniAppData::add(
                &app.mini_apps,
                "christmas",
                add(name, email, d),
                RunRef::default(),
            )
            .await
            .unwrap();
        }
        let id = app.mini_apps.list().await.unwrap()[0].id.clone();
        let records = app
            .mini_apps
            .records(&id, Default::default())
            .await
            .unwrap()
            .records;
        let cy = records
            .iter()
            .find(|r| r.values["name"] == "Cy")
            .unwrap()
            .clone();
        let bo = records
            .iter()
            .find(|r| r.values["name"] == "Bo")
            .unwrap()
            .clone();
        assert_eq!(cy.status.unwrap().as_str(), "waitlisted");
        (cy.id, (bo.id, day2.id))
    });
    // The process stops; Bo's record is deleted with nothing running.
    let (bo, day2) = day2;
    {
        let store = flow_store::Store::open(w.dir.join("minicoder.db")).unwrap();
        store.delete_record(&bo).unwrap();
        let moved = store.record(&waiting).unwrap();
        assert_eq!(
            (moved.status.unwrap().as_str(), moved.event_id.as_deref()),
            ("confirmed", Some(day2.as_str()))
        );
    }
    assert!(w.sent_to().is_empty());
    session(async || {
        let app = w.app();
        flow_app::triggers::restore(&app.db, &app.triggers).await;
        let runs = finished(&app, "youre-in", 1).await;
        assert_eq!(runs[0].status, RunStatus::Succeeded, "{:?}", runs[0].error);
        // History's Run again sends nothing more.
        let run = app.db.with(|s| s.load_run(&runs[0].id)).unwrap();
        let wf = app.db.with(|s| s.load("youre-in")).unwrap();
        let again = app
            .runtime
            .start(
                RunRequest::new(wf, run.input.clone()).with_options(flow_engine::RunOptions {
                    trigger: Some("promoted".into()),
                    ..Default::default()
                }),
                Arc::new(|_| {}),
            )
            .unwrap();
        again.wait().await.unwrap();
    });
    let sent: Vec<(String, String, String)> =
        w.ms.state
            .lock()
            .unwrap()
            .sent
            .iter()
            .map(|(_, p)| {
                let m = &p["message"];
                (
                    m["toRecipients"][0]["emailAddress"]["address"]
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                    m["subject"].as_str().unwrap_or("").to_string(),
                    m["body"]["content"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        (sent[0].0.as_str(), sent[0].1.as_str()),
        ("cy@example.test", "You're in for Day 2")
    );
    assert!(
        sent[0].2.contains("Wed 16 Dec 2026"),
        "Day 2's date: {}",
        sent[0].2
    );
}
