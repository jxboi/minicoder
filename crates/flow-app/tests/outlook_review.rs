//! Phase 3b of docs/EMAIL-CONNECTOR-PLAN.md, end to end against a stand-in
//! Microsoft and a scripted model: the conversations **What needs a
//! reply?** marks become Inbox items. Given the 3a fixture, Inbox shows one
//! item linked to the question. Once reviewed it stays closed through a
//! rerun that marks the same question, and reopens when a later question
//! arrives in the conversation. A review of a question that's no longer
//! the latest is refused, and unpublishing the routine retires its item.

mod common;

use std::sync::Arc;

use chrono::Utc;
use common::microsoft::*;
use common::*;
use flow_ai::testing::Scripted;
use flow_app::AppServices;
use flow_core::Workflow;
use flow_core::run::RunStatus;
use flow_store::replies::Reviewed;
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

/// The 3a fixture: a question, its follow-up and an FYI.
fn fill(ms: &FakeMicrosoft) {
    let mut st = ms.state.lock().unwrap();
    st.mailbox.insert(
        SUPPORT.to_string(),
        vec![
            message(
                "m-up",
                "conv-acme",
                "Re: Will the export fix ship before Friday?",
                "Acme",
                20,
            ),
            message("m-fyi", "conv-globex", "Office closed Monday", "Globex", 60),
            message(
                "m-q",
                "conv-acme",
                "Will the export fix ship before Friday?",
                "Acme",
                120,
            ),
        ],
    );
    for (id, text) in [
        ("m-q", "Hi Sam, will the export fix ship before Friday?"),
        (
            "m-up",
            "Adding to my last mail: we export about 40k rows a day.",
        ),
        ("m-fyi", "FYI: our office is closed on Monday."),
        (
            "m-q2",
            "Thanks! One more thing: can we get the CSV in UTF-8?",
        ),
    ] {
        st.texts.insert(id.into(), text.into());
    }
}

fn pick(message: &str, question: &str, quote: &str) -> String {
    json!({ "items": [{ "messageId": message, "question": question, "quote": quote }] }).to_string()
}

fn succeeded(app: &AppServices, id: &str) {
    let record = app.db.with(|s| s.load_run(id)).unwrap();
    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
}

#[test]
fn a_reviewed_question_stays_closed_until_a_new_one_arrives() {
    let dir = scratch("outlook-review");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let ms = rt.block_on(FakeMicrosoft::start());
    fill(&ms);
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let asks = "Acme asks whether the export fix ships before Friday.";
    let model = Arc::new(
        Scripted::new()
            .text(&pick(
                "m-q",
                asks,
                "will the export fix ship before Friday?",
            ))
            .text(&pick(
                "m-q",
                asks,
                "will the export fix ship before Friday?",
            ))
            .text(&pick(
                "m-q2",
                "Acme asks for the CSV in UTF-8.",
                "can we get the CSV in UTF-8?",
            )),
    );
    let ai = Arc::new(flow_ai::Ai::with_provider(model.clone()));
    let clock = Arc::new(PausedClock::new(Utc::now()));
    let app = || {
        services_with_microsoft_ai(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
            ai.clone(),
        )
    };
    session(async || {
        let app = app();
        connect(&app).await;
        reconnect(&app, true).await;
        app.db.with(|s| s.import(&routine())).unwrap();
        app.routines.publish(ROUTINE).await.unwrap();
    });

    // The scheduled run marks the question: one Inbox item, linked to it.
    let first = session(async || run_once(&app(), &clock, ROUTINE).await);
    let item = session(async || {
        let app = app();
        succeeded(&app, &first);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.replies.len(), 1, "{:?}", page.replies);
        assert_eq!(page.total, 1);
        let item = page.replies[0].clone();
        assert_eq!(item.workflow_id, ROUTINE);
        assert_eq!(item.conversation_id, "conv-acme");
        assert_eq!(item.message_id, "m-q");
        assert_eq!(item.state, "open");
        assert_eq!(item.run_id, first);
        assert_eq!(item.question, asks);
        assert_eq!(item.from_name, "Acme");
        assert_eq!(
            item.link.as_deref(),
            Some("https://outlook.office365.com/owa/?ItemID=m-q&exvsurl=1")
        );
        assert_eq!(item.reopened, 0);
        item
    });

    // Reviewed, for the question the person saw. Again is a no-op.
    session(async || {
        let app = app();
        let done = app.routines.review_reply(&item.id, "m-q").await.unwrap();
        let Reviewed::Now(done) = done else {
            panic!("{done:?}")
        };
        assert_eq!(done.state, "reviewed");
        assert_eq!(done.reviewed_message.as_deref(), Some("m-q"));
        assert!(matches!(
            app.routines.review_reply(&item.id, "m-q").await.unwrap(),
            Reviewed::Already(_)
        ));
        let page = app.routines.inbox(None, None).await.unwrap();
        assert!(page.replies.is_empty());
        assert_eq!(page.total, 0);
    });

    // A rerun marks the same question again: the item stays closed.
    let second = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        succeeded(&app, &second);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert!(page.replies.is_empty(), "{:?}", page.replies);
        let all = app.db.with(|s| s.reply_items(ROUTINE)).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].state, "reviewed");
    });

    // A later question in the conversation reopens it.
    ms.deliver(
        SUPPORT,
        message("m-q2", "conv-acme", "Re: Export fix", "Acme", 1),
    );
    let third = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        succeeded(&app, &third);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.replies.len(), 1, "{:?}", page.replies);
        let again = &page.replies[0];
        assert_eq!(again.id, item.id, "the same item, not a second one");
        assert_eq!(again.state, "open");
        assert_eq!(again.message_id, "m-q2");
        assert_eq!(again.question, "Acme asks for the CSV in UTF-8.");
        assert_eq!(again.run_id, third);
        assert_eq!(again.reopened, 1);
        assert_eq!(again.reviewed_message.as_deref(), Some("m-q"));

        // Reviewing what the person saw before the new question is refused.
        let stale = app.routines.review_reply(&item.id, "m-q").await.unwrap();
        let Reviewed::Newer(now) = stale else {
            panic!("{stale:?}")
        };
        assert_eq!(now.message_id, "m-q2");
        assert_eq!(now.state, "open");
    });

    // Unpublished, the routine won't mark it again: the item is retired.
    session(async || {
        let app = app();
        app.routines.unpublish(ROUTINE).await.unwrap();
        let page = app.routines.inbox(None, None).await.unwrap();
        assert!(page.replies.is_empty());
        let all = app.db.with(|s| s.reply_items(ROUTINE)).unwrap();
        assert_eq!(all[0].state, "retired");
    });

    // History and the Inbox keep marks and quotes, never message text.
    session(async || {
        let app = app();
        let all = serde_json::to_string(&app.db.with(|s| s.reply_items(ROUTINE)).unwrap()).unwrap();
        for text in ["Hi Sam", "40k rows", "office is closed"] {
            assert!(!all.contains(text), "{text} is in the Inbox");
        }
    });
    assert_eq!(model.requests().len(), 3);
    drop(rt);
}
