//! Phase 2 of docs/EMAIL-CONNECTOR-PLAN.md, end to end against a stand-in
//! Microsoft: a routine that catches up on one Outlook folder with delta
//! queries. The runner stops between pages of a sync, another message
//! arrives and one is moved out while it's down, and after a restart every
//! message shows once, the moved one is reported gone, and each run starts
//! from the sync point the last successful one committed. Then an empty
//! change set, and an expired sync point behind a throttled answer.

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use common::microsoft::*;
use common::*;
use flow_app::AppServices;
use flow_core::Workflow;
use flow_core::run::RunStatus;
use flow_trigger::testing::PausedClock;
use serde_json::{Value, json};

const ROUTINE: &str = "cli-outlook-catch-up";

fn routine() -> Workflow {
    let mut wf = example("outlook-catch-up.json");
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "mail" => {
                n.config["folder"] = json!(SUPPORT);
                n.config["folderName"] = json!("Customer Support");
                n.config["account"] = json!(ACCOUNT);
                assert_eq!(n.config["catchUp"], true);
            }
            _ => {}
        }
    }
    wf
}

fn mail_out(app: &AppServices, run: &str) -> Value {
    let record = app.db.with(|s| s.load_run(run)).unwrap();
    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
    record.nodes["mail"].outputs.as_ref().unwrap()["out"].clone()
}

/// The message ids a run showed as new.
fn shown(out: &Value) -> BTreeSet<String> {
    out["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["messages"].as_array().unwrap().clone())
        .map(|id| id.as_str().unwrap().to_string())
        .collect()
}

fn ids(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The delta token a committed sync point names.
fn token(out: &Value) -> String {
    let link = out["checkpoint"]["baseline"]["deltaLink"].as_str().unwrap();
    link.rsplit("$deltatoken=").next().unwrap().to_string()
}

#[test]
fn catches_up_after_a_stop_between_pages_and_an_expired_sync_point() {
    let dir = scratch("outlook-catch-up");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let ms = rt.block_on(FakeMicrosoft::start());
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let clock = Arc::new(PausedClock::new(Utc::now()));
    let app = || {
        services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        )
    };
    let delta_requests = |token: &str| {
        ms.state
            .lock()
            .unwrap()
            .graph_paths
            .iter()
            .filter(|p| p.contains(&format!("$deltatoken={token}")))
            .count()
    };
    let mut every_shown: Vec<String> = Vec::new();

    session(async || {
        let app = app();
        connect(&app).await;
        app.db.with(|s| s.import(&routine())).unwrap();
        app.routines.publish(ROUTINE).await.unwrap();
    });

    // The first run is the baseline: the window's messages, in two pages.
    let first = session(async || run_once(&app(), &clock, ROUTINE).await);
    let first_token = session(async || {
        let app = app();
        let out = mail_out(&app, &first);
        assert_eq!(out["sync"]["status"], "baseline");
        assert_eq!(out["pages"], 2);
        assert_eq!(shown(&out), ids(&["m-acme-1", "m-acme-2", "m-globex"]));
        let text = out["markdown"].as_str().unwrap();
        assert!(
            text.starts_with("**First sync** of **Customer Support**"),
            "{text}"
        );
        let committed = app
            .db
            .with(|s| s.baseline(ROUTINE, "mail"))
            .unwrap()
            .unwrap();
        assert_eq!(committed.version, 1);
        every_shown.extend(shown(&out));
        token(&out)
    });

    // Three messages arrive. The runner stops between pages of the next
    // sync.
    for (i, minutes) in [(1, 20), (2, 15), (3, 10)] {
        ms.deliver(
            SUPPORT,
            message(
                &format!("m-new-{i}"),
                &format!("conv-new-{i}"),
                &format!("Question {i}"),
                "Hooli",
                minutes,
            ),
        );
    }
    ms.state.lock().unwrap().hang_later_pages = true;
    session(async || run_until_hung(&app(), &clock, &ms).await);
    assert_eq!(delta_requests(&first_token), 1);

    // While it's down, another message arrives and one is moved out.
    ms.state.lock().unwrap().hang_later_pages = false;
    ms.deliver(
        SUPPORT,
        message("m-new-4", "conv-new-4", "Question 4", "Hooli", 1),
    );
    ms.move_message("m-globex", SUPPORT, BILLING);

    // After the restart the cut-off run is in History as interrupted, and
    // nothing it read counted. The next run starts again from the sync
    // point the first committed.
    let second = session(async || run_once(&app(), &clock, ROUTINE).await);
    assert_eq!(delta_requests(&first_token), 2);
    let second_token = session(async || {
        let app = app();
        let runs = app.db.with(|s| s.list_runs(ROUTINE)).unwrap();
        assert_eq!(
            runs.iter()
                .filter(|r| r.status == RunStatus::Interrupted)
                .count(),
            1
        );
        let out = mail_out(&app, &second);
        assert_eq!(out["sync"]["status"], "changes");
        assert_eq!(
            shown(&out),
            ids(&["m-new-1", "m-new-2", "m-new-3", "m-new-4"])
        );
        let removed: Vec<&str> = out["removed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(removed, ["m-globex"]);
        let shown_text = serde_json::to_string(
            app.db.with(|s| s.load_run(&second)).unwrap().nodes["show"]
                .outputs
                .as_ref()
                .unwrap(),
        )
        .unwrap();
        assert!(shown_text.contains("4 new messages"), "{shown_text}");
        assert!(
            shown_text.contains("- Login loop on Safari · Globex"),
            "{shown_text}"
        );
        let committed = app
            .db
            .with(|s| s.baseline(ROUTINE, "mail"))
            .unwrap()
            .unwrap();
        assert_eq!(committed.version, 2);
        assert_eq!(committed.baseline["messages"].as_object().unwrap().len(), 6);
        every_shown.extend(shown(&out));
        token(&out)
    });
    assert_ne!(second_token, first_token);

    // Nothing changed: an empty change set, from the new sync point.
    let third = session(async || run_once(&app(), &clock, ROUTINE).await);
    assert_eq!(delta_requests(&second_token), 1);
    session(async || {
        let app = app();
        let out = mail_out(&app, &third);
        // Even nothing new moves the sync point on.
        let committed = app
            .db
            .with(|s| s.baseline(ROUTINE, "mail"))
            .unwrap()
            .unwrap();
        assert_eq!(committed.version, 3);
        assert_eq!(out["sync"]["status"], "changes");
        assert_eq!(out["count"], 0);
        assert!(out["removed"].as_array().unwrap().is_empty());
        let text = out["markdown"].as_str().unwrap();
        assert!(
            text.starts_with("**Nothing new** in **Customer Support**"),
            "{text}"
        );
    });

    // The sync point expires, a message arrives, and Outlook is busy at
    // first: the run waits as asked, rebuilds the folder's state, and shows
    // only the new message.
    ms.expire_sync_points();
    ms.deliver(
        SUPPORT,
        message("m-new-5", "conv-new-5", "Question 5", "Hooli", 1),
    );
    ms.state.lock().unwrap().throttle = 1;
    let fourth = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        let out = mail_out(&app, &fourth);
        assert_eq!(out["sync"]["status"], "rebuilt");
        assert_eq!(out["sync"]["waited"], 1);
        assert_eq!(shown(&out), ids(&["m-new-5"]));
        assert!(out["removed"].as_array().unwrap().is_empty());
        let text = out["markdown"].as_str().unwrap();
        assert!(text.starts_with("> **Sync rebuilt.**"), "{text}");
        every_shown.extend(shown(&out));
        let committed = app
            .db
            .with(|s| s.baseline(ROUTINE, "mail"))
            .unwrap()
            .unwrap();
        assert_eq!(committed.version, 4);
    });

    // Every message that arrived showed exactly once.
    let unique: BTreeSet<&String> = every_shown.iter().collect();
    assert_eq!(unique.len(), every_shown.len(), "{every_shown:?}");
    assert_eq!(unique.len(), 8);
    drop(rt);
}
