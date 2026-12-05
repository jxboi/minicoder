//! Phase 4 of docs/EMAIL-CONNECTOR-PLAN.md, end to end against a stand-in
//! Microsoft and a scripted model: **Draft reply** on an Inbox item. A
//! draft's exact text survives restarting MiniCoder. A follow-up marked
//! before the draft is reopened shows beside it, and answering it instead
//! keeps the text. Drafting makes no Graph request at all, so nothing
//! writes to Outlook; the routine's own reads are all GETs.

mod common;

use std::sync::Arc;

use chrono::Utc;
use common::microsoft::*;
use common::*;
use flow_ai::testing::Scripted;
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

fn fill(ms: &FakeMicrosoft) {
    let mut st = ms.state.lock().unwrap();
    st.mailbox.insert(
        SUPPORT.to_string(),
        vec![message(
            "m-q",
            "conv-acme",
            "Will the export fix ship before Friday?",
            "Acme",
            120,
        )],
    );
    st.texts.insert(
        "m-q".into(),
        "Hi Sam, will the export fix ship before Friday?".into(),
    );
    st.texts.insert(
        "m-q2".into(),
        "Thanks! One more thing: can we get the CSV in UTF-8?".into(),
    );
}

fn pick(message: &str, question: &str, quote: &str) -> String {
    json!({ "items": [{ "messageId": message, "question": question, "quote": quote }] }).to_string()
}

#[test]
fn a_draft_survives_a_restart_and_shows_a_newer_question_beside_it() {
    let dir = scratch("outlook-drafts");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let ms = rt.block_on(FakeMicrosoft::start());
    fill(&ms);
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let asks = "Acme asks whether the export fix ships before Friday.";
    let utf8 = "Acme asks for the CSV in UTF-8.";
    let model = Arc::new(
        Scripted::new()
            .text(&pick(
                "m-q",
                asks,
                "will the export fix ship before Friday?",
            ))
            .text(&pick("m-q2", utf8, "can we get the CSV in UTF-8?")),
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
    session(async || run_once(&app(), &clock, ROUTINE).await);
    let graph_before = ms.state.lock().unwrap().graph_requests.len();

    // Draft a reply: the question, the recipient and the text together.
    let text = "Hi Acme,\n\nYes: the export fix ships Thursday, a day early.\n\n— Sam\n";
    let id = session(async || {
        let app = app();
        let item = app.routines.inbox(None, None).await.unwrap().replies[0].clone();
        assert_eq!(item.message_id, "m-q");
        let view = app.routines.reply_draft(&item.id).await.unwrap();
        assert!(view.draft.is_none());
        assert!(!view.newer);
        app.routines
            .save_reply_draft(&item.id, "m-q", "Hi Acme,")
            .await
            .unwrap();
        let view = app
            .routines
            .save_reply_draft(&item.id, "m-q", text)
            .await
            .unwrap();
        let draft = view.draft.unwrap();
        assert_eq!(draft.message_id, "m-q");
        assert_eq!(draft.to_name, "Acme");
        assert_eq!(draft.to_address, item.from_address);
        assert_eq!(draft.question, asks);
        assert_eq!(draft.quote, "will the export fix ship before Friday?");
        item.id
    });

    // Restart MiniCoder: the exact text comes back, and Inbox says there's
    // a draft.
    session(async || {
        let app = app();
        let view = app.routines.reply_draft(&id).await.unwrap();
        assert_eq!(view.draft.as_ref().unwrap().body, text);
        assert!(!view.newer);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert!(page.replies[0].draft_saved_at.is_some());
    });
    assert_eq!(
        ms.state.lock().unwrap().graph_requests.len(),
        graph_before,
        "drafting called Graph"
    );

    // A follow-up arrives and a run marks it before the draft is reopened.
    ms.deliver(
        SUPPORT,
        message("m-q2", "conv-acme", "Re: Export fix", "Acme", 1),
    );
    session(async || run_once(&app(), &clock, ROUTINE).await);
    let graph_before = ms.state.lock().unwrap().graph_requests.len();
    session(async || {
        let app = app();
        let view = app.routines.reply_draft(&id).await.unwrap();
        // Beside the draft: the newer question, with its quote and link.
        assert!(view.newer);
        assert_eq!(view.item.message_id, "m-q2");
        assert_eq!(view.item.question, utf8);
        assert_eq!(view.item.quote, "can we get the CSV in UTF-8?");
        assert!(view.item.link.as_deref().unwrap().contains("m-q2"));
        let draft = view.draft.unwrap();
        assert_eq!(draft.message_id, "m-q");
        assert_eq!(draft.body, text);

        // Answering the newer one instead keeps the text.
        let more = format!("{text}P.S. UTF-8 is the default from Thursday too.\n");
        let view = app
            .routines
            .save_reply_draft(&id, "m-q2", &more)
            .await
            .unwrap();
        assert!(!view.newer);
        let draft = view.draft.unwrap();
        assert_eq!(draft.message_id, "m-q2");
        assert_eq!(draft.question, utf8);
        assert_eq!(draft.body, more);
        // A stale editor still naming the old message can't move it back.
        assert!(
            app.routines
                .save_reply_draft(&id, "m-q", text)
                .await
                .is_err()
        );
    });

    // Drafting leaves Outlook untouched: no Graph request while drafting,
    // and every request the routine made reads.
    let st = ms.state.lock().unwrap();
    assert_eq!(
        st.graph_requests.len(),
        graph_before,
        "drafting called Graph"
    );
    assert!(!st.graph_requests.is_empty());
    for r in &st.graph_requests {
        assert!(r.starts_with("GET "), "{r} writes to Outlook");
        for write in ["/send", "/reply", "/createReply", "/move", "/copy"] {
            assert!(!r.contains(write), "{r}");
        }
    }
    drop(st);
    assert_eq!(model.requests().len(), 2);
    drop(rt);
}
