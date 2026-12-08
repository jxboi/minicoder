//! Phase 5 of docs/EMAIL-CONNECTOR-PLAN.md, end to end against a stand-in
//! Microsoft (sign-in and Graph) and a scripted model: sending a draft
//! reply the user approves, through the outbox.
//!
//! The release check: reject one proposal, approve another twice, and
//! interrupt a third right after Outlook accepts it. Zero sends for the
//! rejection, one request for the double approval, and an uncertain row
//! with no automatic resend after a restart. Also: an edit needs a fresh
//! approval, Mail.Send is asked for only with **Also send mail**, and the
//! text is escaped into the HTML that's sent.
//!
//! These are also the shared outbox's tests that docs/MINI-APPS-PLAN.md
//! Phase 3b relies on: idempotent by key across re-proposals and
//! restarts, throttling waited out, a crash between request and answer
//! left `uncertain`, and **Check Sent Items** settling it.

mod common;

use std::sync::Arc;

use chrono::Utc;
use common::microsoft::*;
use common::*;
use flow_ai::testing::Scripted;
use flow_app::outbox::{LEASE_MS, Outbox};
use flow_core::Workflow;
use flow_trigger::testing::PausedClock;
use serde_json::json;

const ROUTINE: &str = "cli-outlook-replies";

fn routine() -> Workflow {
    let mut wf = example("outlook-replies.json");
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "mail" => {
                n.config["folder"] = json!(SUPPORT);
                n.config["account"] = json!(ACCOUNT);
            }
            _ => {}
        }
    }
    wf
}

/// Three customer questions in three conversations.
fn fill(ms: &FakeMicrosoft) {
    let mut st = ms.state.lock().unwrap();
    st.mailbox.insert(
        SUPPORT.to_string(),
        vec![
            message("m-a", "conv-a", "Refund for order 1182?", "Initech", 30),
            message(
                "m-b",
                "conv-b",
                "Will the export fix ship before Friday?",
                "Acme",
                60,
            ),
            message("m-c", "conv-c", "Invoice address", "Globex", 90),
        ],
    );
    st.texts
        .insert("m-a".into(), "Can I get a refund for order 1182?".into());
    st.texts.insert(
        "m-b".into(),
        "Hi Sam, will the export fix ship before Friday?".into(),
    );
    st.texts.insert(
        "m-c".into(),
        "Could you change the invoice address for us?".into(),
    );
}

fn picks() -> String {
    json!({ "items": [
        { "messageId": "m-a", "question": "Initech asks for a refund on order 1182.", "quote": "Can I get a refund for order 1182?" },
        { "messageId": "m-b", "question": "Acme asks whether the export fix ships before Friday.", "quote": "will the export fix ship before Friday?" },
        { "messageId": "m-c", "question": "Globex asks to change the invoice address.", "quote": "Could you change the invoice address for us?" },
    ] })
    .to_string()
}

struct World {
    dir: std::path::PathBuf,
    rt: tokio::runtime::Runtime,
    ms: FakeMicrosoft,
    keys: Arc<flow_ai::MemoryKeys>,
    ai: Arc<flow_ai::Ai>,
    clock: Arc<PausedClock>,
}

impl World {
    /// Connected with message text (and Mail.Send if `send`), the routine
    /// published and run once: three open reply items.
    fn new(tag: &str, send: bool) -> Self {
        let dir = scratch(tag);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ms = rt.block_on(FakeMicrosoft::start());
        fill(&ms);
        let model = Arc::new(Scripted::new().text(&picks()));
        let w = World {
            dir,
            rt,
            ms,
            keys: Arc::new(flow_ai::MemoryKeys::default()),
            ai: Arc::new(flow_ai::Ai::with_provider(model)),
            clock: Arc::new(PausedClock::new(Utc::now())),
        };
        session(async || {
            let app = w.app();
            connect(&app).await;
            reconnect_to_send(&app, send).await;
            app.db.with(|s| s.import(&routine())).unwrap();
            app.routines.publish(ROUTINE).await.unwrap();
        });
        session(async || run_once(&w.app(), &w.clock, ROUTINE).await);
        w
    }

    /// MiniCoder, started (again) on the same database file.
    fn app(&self) -> flow_app::AppServices {
        services_with_microsoft_ai(
            &self.dir.join("minicoder.db"),
            Arc::new(Host::default()),
            self.ms.microsoft(),
            self.keys.clone(),
            self.ai.clone(),
        )
    }

    /// The open reply item for `message`'s conversation.
    async fn item(app: &flow_app::AppServices, message: &str) -> String {
        app.routines
            .inbox(None, None)
            .await
            .unwrap()
            .replies
            .into_iter()
            .find(|r| r.message_id == message)
            .unwrap_or_else(|| panic!("no item for {message}"))
            .id
    }

    fn sends(&self) -> Vec<(String, serde_json::Value)> {
        self.ms.state.lock().unwrap().sent.clone()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

#[test]
fn reject_one_approve_one_twice_and_interrupt_a_third() {
    let w = World::new("outlook-send", true);
    let _rt = &w.rt;

    // Draft all three.
    let (a, b, c) = session(async || {
        let app = w.app();
        let a = World::item(&app, "m-a").await;
        let b = World::item(&app, "m-b").await;
        let c = World::item(&app, "m-c").await;
        let r = &app.routines;
        r.save_reply_draft(&a, "m-a", "Hi Initech,\n\nNo refund for 1182, sorry.")
            .await
            .unwrap();
        r.save_reply_draft(&b, "m-b", "Hi Acme,\n\nYes: it ships Thursday.\n\n— Sam")
            .await
            .unwrap();
        r.save_reply_draft(&c, "m-c", "Hi Globex, done: the new address is on file.")
            .await
            .unwrap();
        (a, b, c)
    });

    // 1. Propose one and reject it: nothing is sent.
    session(async || {
        let app = w.app();
        let p = app.routines.propose_reply(&a).await.unwrap();
        assert_eq!(p.state, "proposed");
        // Bound together: account, source message, exact recipient,
        // subject, body and an expiry.
        assert_eq!(p.account, ACCOUNT);
        assert_eq!(p.reply_to.as_deref(), Some("m-a"));
        assert_eq!(p.recipients.len(), 1);
        assert_eq!(p.recipients[0].address, "initech@acme.test");
        assert_eq!(p.subject, "Re: Refund for order 1182?");
        assert_eq!(p.body, "Hi Initech,\n\nNo refund for 1182, sorry.");
        assert!(p.expires_at.unwrap() > Utc::now().timestamp_millis());
        // Inbox shows it, waiting on the user.
        let page = app.routines.inbox(None, None).await.unwrap();
        assert!(
            page.emails
                .iter()
                .any(|e| e.id == p.id && e.state == "proposed")
        );
        let rejected = app.routines.reject_email(&p.id).await.unwrap();
        assert_eq!(rejected.state, "rejected");
        // A late approval of what was rejected sends nothing.
        assert!(
            app.routines
                .approve_email(&p.id, p.approval.as_deref().unwrap())
                .await
                .is_err()
        );
        let page = app.routines.inbox(None, None).await.unwrap();
        assert!(page.emails.iter().all(|e| e.id != p.id));
    });
    assert!(w.sends().is_empty(), "the rejection sent mail");

    // 2. An edit needs a fresh approval; approving twice sends once.
    session(async || {
        let app = w.app();
        let r = &app.routines;
        let first = r.propose_reply(&b).await.unwrap();
        // Proposing the same draft again is the same proposal.
        let again = r.propose_reply(&b).await.unwrap();
        assert_eq!(
            (again.id.as_str(), &again.approval),
            (first.id.as_str(), &first.approval)
        );
        // The user edits the draft: the proposal they saw is gone.
        let view = r
            .save_reply_draft(
                &b,
                "m-b",
                "Hi Acme,\n\nYes: it ships <b>Thursday</b> & not later.\n\n— Sam",
            )
            .await
            .unwrap();
        assert_eq!(view.email.as_ref().unwrap().state, "superseded");
        assert!(
            r.approve_email(&first.id, first.approval.as_deref().unwrap())
                .await
                .is_err(),
            "an edit went out on an old approval"
        );
        let fresh = r.propose_reply(&b).await.unwrap();
        assert_eq!(fresh.state, "proposed");
        assert_ne!(fresh.approval, first.approval);
        let approval = fresh.approval.clone().unwrap();
        // Two clicks at once, then a third.
        let (one, two) = tokio::join!(
            r.approve_email(&fresh.id, &approval),
            r.approve_email(&fresh.id, &approval)
        );
        let (one, two) = (one.unwrap(), two.unwrap());
        assert!(
            [one.state.as_str(), two.state.as_str()].contains(&"accepted"),
            "{} / {}",
            one.state,
            two.state
        );
        let three = r.approve_email(&fresh.id, &approval).await.unwrap();
        assert_eq!(three.state, "accepted");
        assert_eq!(three.attempts, 1);
        assert_eq!(three.provider_status, Some(202));
        assert_eq!(three.provider_request.as_deref(), Some("req-1"));
        assert!(three.outcome.unwrap().contains("not that it was delivered"));
        // Proposing it again can't make a second email.
        let after = r.propose_reply(&b).await.unwrap();
        assert_eq!(
            (after.id.as_str(), after.state.as_str()),
            (fresh.id.as_str(), "accepted")
        );
        // The item says it was sent.
        let page = r.inbox(None, None).await.unwrap();
        let item = page.replies.iter().find(|i| i.id == b).unwrap();
        assert_eq!(item.email_state.as_deref(), Some("accepted"));
    });
    let sends = w.sends();
    assert_eq!(
        sends.len(),
        1,
        "the double approval sent {} times",
        sends.len()
    );
    let (path, body) = &sends[0];
    assert_eq!(path, "/v1.0/me/messages/m-b/reply");
    let to = body["message"]["toRecipients"].as_array().unwrap();
    assert_eq!(to.len(), 1);
    assert_eq!(to[0]["emailAddress"]["address"], "acme@acme.test");
    assert_eq!(
        body["message"]["subject"],
        "Re: Will the export fix ship before Friday?"
    );
    assert!(body["message"].get("ccRecipients").is_none());
    assert!(body["message"].get("bccRecipients").is_none());
    let html = body["message"]["body"]["content"].as_str().unwrap();
    assert!(
        html.contains("it ships &lt;b&gt;Thursday&lt;/b&gt; &amp; not later."),
        "{html}"
    );
    assert!(!html.contains("<b>"), "{html}");

    // 3. Interrupted right after Outlook accepts it.
    let id = session(async || {
        let app = w.app();
        let p = app.routines.propose_reply(&c).await.unwrap();
        app.routines
            .outbox_service()
            .unwrap()
            .stop_after_next_send();
        let left = app
            .routines
            .approve_email(&p.id, p.approval.as_deref().unwrap())
            .await
            .unwrap();
        // The process "died" before recording Outlook's answer.
        assert_eq!(left.state, "sending");
        p.id
    });
    assert_eq!(w.sends().len(), 2, "Outlook accepted the third");

    // Restart. Within a request's time the row is left alone; after it,
    // it's uncertain, shown in Inbox, and never sent again by itself.
    session(async || {
        let app = w.app();
        let page = app.routines.inbox(None, None).await.unwrap();
        let e = page.emails.iter().find(|e| e.id == id).unwrap();
        assert_eq!(e.state, "sending");
        let later =
            Outbox::new(app.db.clone(), &app.vault, w.ms.microsoft()).with_clock(Arc::new(|| {
                Utc::now().timestamp_millis() + LEASE_MS + 1_000
            }));
        let shown = later.attention().await.unwrap();
        let e = shown.iter().find(|e| e.id == id).unwrap();
        assert_eq!(e.state, "uncertain");
        assert!(e.outcome.as_deref().unwrap().contains("Check Sent Items"));
        // Proposing it again, pumping, and listing again send nothing.
        let again = app.routines.propose_reply(&c).await.unwrap();
        assert_eq!(
            (again.id.as_str(), again.state.as_str()),
            (id.as_str(), "uncertain")
        );
        later.pump().await.unwrap();
        let page = app.routines.inbox(None, None).await.unwrap();
        let e = page.emails.iter().find(|e| e.id == id).unwrap();
        assert_eq!(e.state, "uncertain");
        // Inbox shows it on its item, waiting on the user, and counts the
        // item once.
        let item = page.replies.iter().find(|r| r.id == c).unwrap();
        assert_eq!(item.email_state.as_deref(), Some("uncertain"));
        assert_eq!(page.total as usize, page.replies.len());
    });
    assert_eq!(w.sends().len(), 2, "the uncertain email was resent");

    // Check Sent Items finds it, and settles it as sent.
    session(async || {
        let app = w.app();
        let e = app.routines.check_sent_items(&id).await.unwrap();
        assert_eq!(e.state, "accepted");
        assert!(e.outcome.unwrap().contains("Found in Sent Items"));
        let page = app.routines.inbox(None, None).await.unwrap();
        assert!(page.emails.iter().all(|e| e.id != id));
    });
    assert_eq!(w.sends().len(), 2);
}

#[test]
fn send_again_asks_for_the_attempt_it_saw_and_check_sent_items_can_find_nothing() {
    let w = World::new("outlook-send-again", true);
    let _rt = &w.rt;
    let id = session(async || {
        let app = w.app();
        let c = World::item(&app, "m-c").await;
        app.routines
            .save_reply_draft(&c, "m-c", "Done.")
            .await
            .unwrap();
        let p = app.routines.propose_reply(&c).await.unwrap();
        // Outlook throttles this one (so nothing is sent), and the process
        // stops before recording that: MiniCoder can't tell, so after a
        // restart it's uncertain, and Sent Items doesn't have it.
        w.ms.state.lock().unwrap().throttle_sends = 1;
        app.routines
            .outbox_service()
            .unwrap()
            .stop_after_next_send();
        app.routines
            .approve_email(&p.id, p.approval.as_deref().unwrap())
            .await
            .unwrap();
        p.id
    });
    assert!(w.sends().is_empty());
    session(async || {
        let app = w.app();
        let later =
            Outbox::new(app.db.clone(), &app.vault, w.ms.microsoft()).with_clock(Arc::new(|| {
                Utc::now().timestamp_millis() + LEASE_MS + 1_000
            }));
        later.attention().await.unwrap();
        // Not in Sent Items: it stays uncertain.
        let e = app.routines.check_sent_items(&id).await.unwrap();
        assert_eq!(e.state, "uncertain");
        assert!(e.outcome.as_deref().unwrap().contains("Not in Sent Items"));
        // Send again names the attempt the user saw.
        assert!(
            app.routines
                .send_email_again(&id, e.attempts + 1)
                .await
                .is_err()
        );
        let sent = app
            .routines
            .send_email_again(&id, e.attempts)
            .await
            .unwrap();
        assert_eq!((sent.state.as_str(), sent.attempts), ("accepted", 2));
        // A second click changes nothing.
        let again = app
            .routines
            .send_email_again(&id, e.attempts)
            .await
            .unwrap();
        assert_eq!(again.attempts, 2);
    });
    assert_eq!(w.sends().len(), 1);
}

#[test]
fn throttling_is_waited_out_then_sent_once() {
    let w = World::new("outlook-send-throttle", true);
    let _rt = &w.rt;
    w.ms.state.lock().unwrap().throttle_sends = 1;
    session(async || {
        let app = w.app();
        let a = World::item(&app, "m-a").await;
        app.routines
            .save_reply_draft(&a, "m-a", "Refund on its way.")
            .await
            .unwrap();
        let p = app.routines.propose_reply(&a).await.unwrap();
        let e = app
            .routines
            .approve_email(&p.id, p.approval.as_deref().unwrap())
            .await
            .unwrap();
        assert_eq!(e.state, "queued");
        assert_eq!(e.provider_status, Some(429));
        assert!(e.not_before.is_some());
        assert!(e.outcome.unwrap().contains("Nothing was sent yet"));
        // Graph asked for a second; the outbox tries again by itself.
        let sent = until(|| {
            let e = app.db.with(|s| s.outbox_email(&p.id)).unwrap().unwrap();
            (e.state == "accepted").then_some(e)
        })
        .await;
        assert_eq!(sent.attempts, 2);
    });
    assert_eq!(w.sends().len(), 1);
}

#[test]
fn sending_needs_also_send_mail() {
    let w = World::new("outlook-send-scope", false);
    let _rt = &w.rt;
    // Without the opt-in, no sign-in asked for Mail.Send.
    let status = w
        .app()
        .db
        .with(|s| s.list_connections())
        .unwrap()
        .into_iter()
        .find(|c| c.name == "outlook")
        .unwrap();
    let scope = flow_app::connections::statuses(&w.app().db, &w.app().vault)
        .unwrap()
        .into_iter()
        .find(|c| c.connection.id == status.id)
        .unwrap()
        .scope
        .unwrap();
    assert!(!scope.contains("Mail.Send"), "{scope}");
    session(async || {
        let app = w.app();
        let b = World::item(&app, "m-b").await;
        app.routines
            .save_reply_draft(&b, "m-b", "Thursday.")
            .await
            .unwrap();
        let err = app.routines.propose_reply(&b).await.unwrap_err();
        assert!(err.contains("Also send mail"), "{err}");
        // With it, the same draft can be proposed.
        reconnect_to_send(&app, true).await;
        let p = app.routines.propose_reply(&b).await.unwrap();
        assert_eq!(p.state, "proposed");
    });
    assert!(w.sends().is_empty());
}
