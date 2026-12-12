//! MINI-APPS-PLAN Phase 3b: **Email the patron**, end to end against the
//! stand-in Microsoft (sign-in and Graph). *Register patron* in
//! `docs/examples/cli` ends each branch of its **If** on `status` with one,
//! sending through the shared outbox (whose own tests are in
//! `outlook_send.rs`).
//!
//! The release check: with a quota of 2, a page sign-up and a workflow
//! sign-up each get one confirmation with the right name, event, date and
//! confirmation number, and a third gets one "full" email with no number.
//! A re-run from History (also after a restart) sends nothing more. A crash
//! right after Outlook accepts a send leaves one `uncertain` row in the
//! Inbox and no resend. Four sign-ups from one address send three and hold
//! one. Patron values are escaped. **Approve each email in the Inbox**:
//! approve one, edit and approve another, skip a third.

use std::sync::Arc;

use crate::common::microsoft::*;
use crate::common::*;
use chrono::Utc;
use flow_ai::testing::Scripted;
use flow_app::AppServices;
use flow_app::events::EventDraft;
use flow_app::mini_apps::MiniAppDraft;
use flow_app::outbox::{LEASE_MS, Limits, Outbox, RecordEmail};
use flow_core::Workflow;
use flow_core::run::{RunRecord, RunStatus};
use flow_nodes::mini_apps::{MiniAppData, RunRef};
use flow_runtime::RunRequest;
use flow_store::outbox::{OutboxEmail, Recipient};
use serde_json::{Map, Value, json};

const PATRON: &str = "cli-register-patron";

fn values(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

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

    /// MiniCoder, started (again) on the same database file.
    fn app(&self) -> AppServices {
        services_with_microsoft_ai(
            &self.dir.join("minicoder.db"),
            Arc::new(Host::default()),
            self.ms.microsoft(),
            self.keys.clone(),
            self.ai.clone(),
        )
    }

    /// What Outlook accepted to send: each recipient, subject and HTML.
    fn sends(&self) -> Vec<(String, String, String)> {
        self.ms
            .state
            .lock()
            .unwrap()
            .sent
            .iter()
            .map(|(_, p)| {
                let m = &p["message"];
                let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
                (
                    text(&m["toRecipients"][0]["emailAddress"]["address"]),
                    text(&m["subject"]),
                    text(&m["body"]["content"]),
                )
            })
            .collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

/// *Register patron*, as committed, with `edit` applied to both email
/// nodes.
fn patron(edit: impl Fn(&mut Value)) -> Workflow {
    let mut wf = example("register-patron.json");
    for n in &mut wf.nodes {
        if n.kind == "output.mini_app_email" {
            edit(&mut n.config);
        }
    }
    wf
}

/// Connected with **Also send mail**, Gala RSVP (quota 2) loaded, and
/// *Register patron* imported with its trigger on.
async fn setup(app: &AppServices, wf: Workflow) -> String {
    connect(app).await;
    reconnect_to_send(app, true).await;
    let path = repo().join("docs/examples/cli/mini-apps/gala-rsvp.json");
    let file: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let draft: EventDraft = serde_json::from_value(file["event"].clone()).unwrap();
    let event = app.events.save(draft).await.unwrap();
    let mut draft: MiniAppDraft = serde_json::from_value(file["miniApp"].clone()).unwrap();
    draft.settings.event.event_ids = vec![event.id];
    let gala = app.mini_apps.save(draft).await.unwrap().id;
    app.db.with(|s| s.import(&wf)).unwrap();
    flow_app::triggers::enable(&app.db, &app.triggers, PATRON)
        .await
        .unwrap();
    gala
}

/// A sign-up from the page (Try it): its record's id and confirmation.
async fn page(app: &AppServices, gala: &str, name: &str, email: &str) -> (String, String) {
    let r = app
        .mini_apps
        .submit(
            gala,
            values(json!({ "patron_name": name, "email": email, "event": "Gala Night" })),
        )
        .await
        .unwrap()
        .record;
    (r.id, r.confirmation)
}

/// A sign-up added by a workflow (as *RSVP from email* does).
async fn workflow(app: &AppServices, name: &str, email: &str) -> (String, String) {
    let v = MiniAppData::add(
        &app.mini_apps,
        "gala-rsvp",
        values(json!({ "patron_name": name, "email": email, "event": "Gala Night" })),
        RunRef::default(),
    )
    .await
    .unwrap();
    let text = |k: &str| v["record"][k].as_str().unwrap().to_string();
    (text("id"), text("confirmation"))
}

/// *Register patron*'s runs, once `n` have finished.
async fn runs(app: &AppServices, n: usize) -> Vec<RunRecord> {
    let db = app.db.clone();
    until(|| {
        let runs = db.with(|s| s.list_runs(PATRON)).unwrap();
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

/// The run that `record` started.
fn run_for<'a>(runs: &'a [RunRecord], record: &str) -> &'a RunRecord {
    runs.iter()
        .find(|r| r.input["record"]["id"] == record)
        .expect("the record's run")
}

/// History's **Run again**: the workflow as saved, with the run's input.
async fn run_again(app: &AppServices, run: &RunRecord) -> RunRecord {
    let wf = app.db.with(|s| s.load(PATRON)).unwrap();
    let request = RunRequest::new(wf, run.input.clone()).with_options(flow_engine::RunOptions {
        trigger: Some("submitted".into()),
        ..Default::default()
    });
    let started = app.runtime.start(request, Arc::new(|_| {})).unwrap();
    started.wait().await.unwrap()
}

/// What a run's email node answered: its outbox row.
fn sent_row(run: &RunRecord) -> Value {
    run.nodes
        .values()
        .find_map(|n| n.outputs.as_ref()?.get("sent").cloned())
        .unwrap_or(Value::Null)
}

async fn rows_for(app: &AppServices, record: &str) -> Vec<OutboxEmail> {
    app.routines
        .outbox_service()
        .unwrap()
        .for_record(record)
        .await
        .unwrap()
}

#[test]
fn each_patron_gets_exactly_one_email_and_a_rerun_sends_none() {
    let w = World::new("mini-apps-confirm-once");
    let _rt = &w.rt;
    let (ada, bo, cy) = session(async || {
        let app = w.app();
        let gala = setup(&app, patron(|c| c["approve"] = json!(false))).await;
        let ada = page(&app, &gala, "Ada Lovelace", "ada@example.test").await;
        let bo = workflow(&app, "Bo <b>Chen</b> **x**", "bo@example.test").await;
        let cy = page(&app, &gala, "Cy Tan", "cy@example.test").await;
        let done = runs(&app, 3).await;
        assert!(
            done.iter().all(|r| r.status == RunStatus::Succeeded),
            "{done:?}"
        );
        (ada, bo, cy)
    });

    let sent = w.sends();
    assert_eq!(sent.len(), 3, "{sent:?}");
    let to = |address: &str| sent.iter().filter(|s| s.0 == address).collect::<Vec<_>>();
    let [(_, subject, html)] = to("ada@example.test")[..] else {
        panic!("one email to Ada: {sent:?}");
    };
    assert_eq!(subject, "You're registered for Gala Night");
    assert_eq!(
        html,
        &format!(
            "<div><p>Hi Ada Lovelace,</p><p>You&#39;re registered for <strong>Gala Night</strong> on Tue 12 Jan 2027, 19:00 +08. Your confirmation number is <strong>{}</strong>.</p><p>See you there.</p></div>",
            ada.1
        )
    );
    let [(_, subject, html)] = to("bo@example.test")[..] else {
        panic!("one email to Bo: {sent:?}");
    };
    assert_eq!(subject, "You're registered for Gala Night");
    assert!(html.contains(&bo.1), "{html}");
    // The name is shown as typed: escaped, never markup or formatting.
    assert!(
        html.starts_with("<div><p>Hi Bo &lt;b&gt;Chen&lt;/b&gt; **x**,</p>"),
        "{html}"
    );
    assert!(!html.contains("<b>"), "{html}");
    let [(_, subject, html)] = to("cy@example.test")[..] else {
        panic!("one email to Cy: {sent:?}");
    };
    assert_eq!(subject, "Sorry, Gala Night is full");
    assert_eq!(
        html,
        "<div><p>Hi Cy Tan,</p><p>Sorry, Gala Night is full, so we couldn&#39;t register you.</p></div>"
    );
    assert!(!html.contains(&cy.1), "no confirmation number when full");

    // Run Ada's run again from History, then again after a restart: the
    // email node answers the same row, and nothing more is sent.
    session(async || {
        let app = w.app();
        let done = runs(&app, 3).await;
        let first = run_for(&done, &ada.0);
        let row = sent_row(first);
        assert_eq!(row["state"], "accepted");
        let again = run_again(&app, first).await;
        assert_eq!(again.status, RunStatus::Succeeded);
        assert_eq!(sent_row(&again)["id"], row["id"]);
        let full = run_again(&app, run_for(&done, &cy.0)).await;
        assert_eq!(sent_row(&full)["state"], "accepted");
        let rows = rows_for(&app, &ada.0).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].recipients[0].address, "ada@example.test");
        assert_eq!(rows[0].kind, "new");
    });
    assert_eq!(w.sends().len(), 3, "a re-run sent a second email");
}

#[test]
fn a_crash_right_after_outlook_accepts_leaves_one_uncertain_row_and_no_resend() {
    let w = World::new("mini-apps-confirm-crash");
    let _rt = &w.rt;
    let ada = session(async || {
        let app = w.app();
        let gala = setup(&app, patron(|c| c["approve"] = json!(false))).await;
        // The runner "dies" right after Outlook accepts Ada's email,
        // before recording its answer.
        app.routines
            .outbox_service()
            .unwrap()
            .stop_after_next_send();
        let ada = page(&app, &gala, "Ada Lovelace", "ada@example.test").await;
        runs(&app, 1).await;
        let rows = rows_for(&app, &ada.0).await;
        assert_eq!(rows[0].state, "sending");
        ada
    });
    assert_eq!(w.sends().len(), 1, "Outlook accepted it");

    // Restart. Once any request has ended, it's uncertain: shown in the
    // Inbox, and never sent again by itself, by a pump or by a re-run.
    session(async || {
        let app = w.app();
        let later =
            Outbox::new(app.db.clone(), &app.vault, w.ms.microsoft()).with_clock(Arc::new(|| {
                Utc::now().timestamp_millis() + LEASE_MS + 1_000
            }));
        later.attention().await.unwrap();
        let page = app.routines.inbox(None, None).await.unwrap();
        let shown: Vec<_> = page
            .emails
            .iter()
            .filter(|e| e.source_id.as_deref() == Some(ada.0.as_str()))
            .collect();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].state, "uncertain");
        assert!(
            shown[0]
                .outcome
                .as_deref()
                .unwrap()
                .contains("Check Sent Items")
        );
        assert!(page.total >= 1, "it needs the person");
        later.pump().await.unwrap();
        let done = runs(&app, 1).await;
        let again = run_again(&app, &done[0]).await;
        assert_eq!(sent_row(&again)["state"], "uncertain");
        let rows = rows_for(&app, &ada.0).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, "uncertain");
        // Check Sent Items finds it, and settles it.
        let e = app.routines.check_sent_items(&rows[0].id).await.unwrap();
        assert_eq!(e.state, "accepted");
    });
    assert_eq!(w.sends().len(), 1, "the uncertain email was resent");
}

#[test]
fn four_sign_ups_from_one_address_send_three_and_hold_one() {
    let w = World::new("mini-apps-confirm-limits");
    let _rt = &w.rt;
    session(async || {
        let app = w.app();
        // Register patron's own check (Phase 4) would show the repeats as
        // Already registered and email them nothing: off here, so the
        // outbox's per-address limit is what holds the fourth.
        let mut wf = patron(|c| c["approve"] = json!(false));
        for n in &mut wf.nodes {
            if n.id == "again" {
                n.config["condition"] = json!("{{ false }}");
            }
        }
        let gala = setup(&app, wf).await;
        let mut ids = Vec::new();
        for n in 1..=4 {
            // Two get seats, two find it full: four emails to one address.
            let name = format!("Guest {n}");
            ids.push(page(&app, &gala, &name, "SAME@example.test").await.0);
            runs(&app, n).await;
        }
        let done = runs(&app, 4).await;
        assert!(done.iter().all(|r| r.status == RunStatus::Succeeded));
        let mut states = Vec::new();
        for id in &ids {
            states.extend(rows_for(&app, id).await);
        }
        let held: Vec<_> = states.iter().filter(|e| e.state == "queued").collect();
        assert_eq!(held.len(), 1, "{states:?}");
        assert_eq!(held[0].source_id.as_deref(), Some(ids[3].as_str()));
        assert!(
            held[0]
                .outcome
                .as_deref()
                .unwrap()
                .starts_with("Held: 3 emails went to SAME@example.test")
        );
        let first = states[0].sending_at.unwrap();
        assert_eq!(held[0].not_before, Some(first + 24 * 60 * 60 * 1000));
        // A pump before then sends nothing; the Inbox lists it as waiting.
        app.routines.outbox_service().unwrap().pump().await.unwrap();
        let page = app.routines.inbox(None, None).await.unwrap();
        assert!(page.emails.iter().any(|e| e.id == held[0].id));
    });
    assert_eq!(w.sends().len(), 3);

    // Per connection, a minute: past the limit, the next one waits for a
    // slot a minute after the first.
    session(async || {
        let app = w.app();
        let outbox =
            Outbox::new(app.db.clone(), &app.vault, w.ms.microsoft()).with_limits(Limits {
                per_minute: 2,
                ..Limits::default()
            });
        let mut rows = Vec::new();
        for n in 0..3 {
            let to = format!("p{n}@example.test");
            rows.push(
                outbox
                    .queue_for_record(RecordEmail {
                        key: format!("test:{n}"),
                        connection: "outlook".into(),
                        record_id: format!("r{n}"),
                        to: Recipient {
                            name: String::new(),
                            address: to,
                        },
                        subject: "Hi".into(),
                        body: "Hello.".into(),
                        workflow_id: None,
                        run_id: None,
                        approve: false,
                    })
                    .await
                    .unwrap(),
            );
        }
        // Guests 1–3 went out a moment ago, on the same connection.
        let states: Vec<_> = rows.iter().map(|e| e.state.as_str()).collect();
        assert_eq!(states, ["queued", "queued", "queued"], "{rows:?}");
        assert!(
            rows[0]
                .outcome
                .as_deref()
                .unwrap()
                .contains("in the last minute")
        );
        assert!(rows[2].not_before.unwrap() <= Utc::now().timestamp_millis() + 60_000);
    });
    assert_eq!(w.sends().len(), 3);
}

#[test]
fn approve_each_email_in_the_inbox_approve_edit_and_skip() {
    let w = World::new("mini-apps-confirm-approve");
    let _rt = &w.rt;
    session(async || {
        let app = w.app();
        let gala = setup(&app, patron(|c| c["approve"] = json!(true))).await;
        let ada = page(&app, &gala, "Ada Lovelace", "ada@example.test").await;
        let bo = workflow(&app, "Bo Chen", "bo@example.test").await;
        let cy = page(&app, &gala, "Cy Tan", "cy@example.test").await;
        runs(&app, 3).await;
        let row = async |id: &str| rows_for(&app, id).await.remove(0);
        let (a, b, c) = (row(&ada.0).await, row(&bo.0).await, row(&cy.0).await);
        for e in [&a, &b, &c] {
            assert_eq!(e.state, "proposed", "{e:?}");
        }
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(
            page.emails.iter().filter(|e| e.state == "proposed").count(),
            3
        );
        assert!(w.sends().is_empty(), "nothing is sent before approval");

        // Approve Ada's as shown.
        let sent = app
            .routines
            .approve_email(&a.id, a.approval.as_deref().unwrap())
            .await
            .unwrap();
        assert_eq!(sent.state, "accepted");

        // Edit Bo's: the old approval sends nothing; the new one sends the
        // edited text, still only to Bo.
        let edited = app
            .routines
            .edit_email(
                &b.id,
                "See you at the gala",
                "Hi Bo,\n\nYour number is **{}**."
                    .replace("{}", &bo.1)
                    .as_str(),
            )
            .await
            .unwrap();
        assert_ne!(edited.approval, b.approval);
        assert!(
            app.routines
                .approve_email(&b.id, b.approval.as_deref().unwrap())
                .await
                .is_err()
        );
        assert_eq!(w.sends().len(), 1);
        let sent = app
            .routines
            .approve_email(&b.id, edited.approval.as_deref().unwrap())
            .await
            .unwrap();
        assert_eq!(sent.state, "accepted");
        assert_eq!(sent.recipients[0].address, "bo@example.test");
        assert!(
            app.routines.edit_email(&b.id, "x", "y").await.is_err(),
            "sent: no more edits"
        );

        // Skip Cy's: never sent, and a re-run doesn't propose it again.
        let skipped = app.routines.reject_email(&c.id).await.unwrap();
        assert_eq!(skipped.state, "rejected");
        let done = runs(&app, 3).await;
        let again = run_again(&app, run_for(&done, &cy.0)).await;
        assert_eq!(sent_row(&again)["state"], "rejected");
    });
    let sent = w.sends();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1].1, "See you at the gala");
    assert!(sent[1].2.contains("<strong>GALA-"), "{}", sent[1].2);
}

#[test]
fn to_must_be_one_of_the_apps_email_fields() {
    let w = World::new("mini-apps-confirm-to");
    let _rt = &w.rt;
    session(async || {
        let app = w.app();
        setup(&app, patron(|c| c["approve"] = json!(false))).await;
        let mut wf = patron(|c| c["to"] = json!("patron_name"));
        wf.id = "cli-register-patron-2".into();
        app.db.with(|s| s.import(&wf)).unwrap();
        let refused = flow_app::triggers::enable(&app.db, &app.triggers, &wf.id)
            .await
            .unwrap_err();
        assert!(
            refused.contains("To must be one of “Gala RSVP”'s Email fields, not `patron_name`"),
            "{refused}"
        );
    });
}
