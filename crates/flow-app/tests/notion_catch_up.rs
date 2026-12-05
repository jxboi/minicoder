//! Phase 2 of docs/NOTION-CONNECTOR-PLAN.md, end to end against a stand-in
//! Notion: a routine that catches up on one database. The first run is the
//! baseline. The runner stops between result pages; while it's down one
//! page's status is edited, one page is added, one archived and one edited
//! only in its body, and a day passes. After the restart the new page
//! shows once, the status change once with its old and new value, the
//! archived page is listed as gone, the body-only edit stays quiet, and
//! the next run starts from the committed mark. Then an empty change set,
//! an edit inside the two-minute overlap, and a renamed property.

mod common;

use std::sync::Arc;

use chrono::{DateTime, Utc};
use common::microsoft::run_once;
use common::notion::*;
use common::*;
use flow_app::AppServices;
use flow_core::Workflow;
use flow_core::run::RunStatus;
use flow_trigger::testing::PausedClock;
use serde_json::{Value, json};

const ROUTINE: &str = "notion-catch-up";

fn routine() -> Workflow {
    let mut wf = example("notion-catch-up.json");
    wf.id = ROUTINE.into();
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "notion" => {
                n.config["dataSource"] = json!(FEEDBACK);
                n.config["workspace"] = json!(WORKSPACE);
                n.config["hours"] = json!(24);
                assert_eq!(n.config["catchUp"], true);
            }
            _ => {}
        }
    }
    wf
}

fn notion_out(app: &AppServices, run: &str) -> Value {
    let record = app.db.with(|s| s.load_run(run)).unwrap();
    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
    record.nodes["notion"].outputs.as_ref().unwrap()["out"].clone()
}

fn shown(app: &AppServices, run: &str) -> String {
    let record = app.db.with(|s| s.load_run(run)).unwrap();
    record.nodes["show"].outputs.as_ref().unwrap()["display"]["value"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn ids(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect()
}

fn version(app: &AppServices) -> i64 {
    app.db
        .with(|s| s.baseline(ROUTINE, "notion"))
        .unwrap()
        .map_or(0, |b| b.version)
}

fn committed(app: &AppServices) -> Value {
    app.db
        .with(|s| s.baseline(ROUTINE, "notion"))
        .unwrap()
        .unwrap()
        .baseline
}

/// The `on_or_after` of the latest query.
fn last_since(notion: &FakeNotion) -> String {
    let st = notion.state.lock().unwrap();
    st.queries.last().unwrap()["filter"]["last_edited_time"]["on_or_after"]
        .as_str()
        .unwrap()
        .to_string()
}

fn minus_two_minutes(t: &str) -> String {
    let t = DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&Utc);
    (t - chrono::Duration::minutes(2))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// As if the runner slept: moves the committed state's last full pass
/// back by a day, so the next run makes the daily full pass.
fn a_day_passes(path: &std::path::Path) {
    let db = rusqlite::Connection::open(path).unwrap();
    let text: String = db
        .query_row(
            "SELECT baseline FROM digest_baselines WHERE workflow_id = ?1 AND node_id = 'notion'",
            [ROUTINE],
            |r| r.get(0),
        )
        .unwrap();
    let mut state: Value = serde_json::from_str(&text).unwrap();
    let day_ago = (Utc::now() - chrono::Duration::hours(25))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    state["fullPassAt"] = json!(day_ago);
    db.execute(
        "UPDATE digest_baselines SET baseline = ?2 WHERE workflow_id = ?1 AND node_id = 'notion'",
        rusqlite::params![ROUTINE, state.to_string()],
    )
    .unwrap();
}

/// Starts a scheduled run and returns once the stand-in holds one of its
/// later result pages: the caller ends the session, as if the runner
/// stopped between pages.
async fn run_until_hung(app: &AppServices, clock: &Arc<PausedClock>, notion: &FakeNotion) {
    clock.jump(chrono::Duration::minutes(1));
    let runner = microsoft::runner(app, clock);
    runner.recover().await.unwrap();
    runner.admit_due().await.unwrap();
    runner.dispatch().await.unwrap();
    until(|| (notion.state.lock().unwrap().hung > 0).then_some(())).await;
}

#[test]
fn catches_up_after_a_stop_between_pages_with_new_changed_gone_and_quiet_pages() {
    let dir = scratch("notion-catch-up");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let notion = rt.block_on(FakeNotion::start());
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let clock = Arc::new(PausedClock::new(Utc::now()));
    let app = || services_with_notion(&path, Arc::new(Host::default()), &notion.api, keys.clone());
    let (p1, p2, p3) = (page_id(1), page_id(2), page_id(3));

    session(async || {
        let app = app();
        app.notion.connect(TOKEN, None).await.unwrap();
        app.db.with(|s| s.import(&routine())).unwrap();
        app.routines.publish(ROUTINE).await.unwrap();
    });

    // The first run is the baseline: the window's pages, all shown.
    let first = session(async || run_once(&app(), &clock, ROUTINE).await);
    let first_mark = session(async || {
        let app = app();
        let out = notion_out(&app, &first);
        assert_eq!(out["sync"]["status"], "baseline");
        assert_eq!(out["pages"], 2);
        assert_eq!(ids(&out["new"]), [p1.clone(), p2.clone(), p3.clone()]);
        assert!(out["changed"].as_array().unwrap().is_empty());
        let text = shown(&app, &first);
        assert!(
            text.starts_with(
                "**First sync** of **Customer Feedback**: 3 entries edited in the last 1 day."
            ),
            "{text}"
        );
        assert!(text.contains("### New · 3"), "{text}");
        assert!(text.contains("(untitled)"), "{text}");
        assert_eq!(version(&app), 1);
        let state = committed(&app);
        assert_eq!(state["pages"].as_object().unwrap().len(), 3);
        // Snapshots are keyed by property id.
        assert!(state["pages"][&p1]["props"]["st"].is_array());
        assert_eq!(state["schema"]["st"]["name"], "Status");
        state["mark"].as_str().unwrap().to_string()
    });

    // A day passes, so the next run makes the daily full pass over every
    // stored page, and the runner stops between its result pages.
    a_day_passes(&path);
    notion.state.lock().unwrap().hang_later_pages = true;
    session(async || run_until_hung(&app(), &clock, &notion).await);
    session(async || assert_eq!(version(&app()), 1));

    // While it's down: one status edit, one new page, one archived page
    // and one body-only edit.
    notion.state.lock().unwrap().hang_later_pages = false;
    notion.edit_status(&p3, "Urgent", 3);
    notion.add(
        FEEDBACK,
        page(&page_id(5), FEEDBACK, "Refunds take weeks", "New", 2),
    );
    notion.archive(&p2);
    notion.edit_body(&p1, 1);

    let second = session(async || run_once(&app(), &clock, ROUTINE).await);
    let second_mark = session(async || {
        let app = app();
        let runs = app.db.with(|s| s.list_runs(ROUTINE)).unwrap();
        assert_eq!(
            runs.iter()
                .filter(|r| r.status == RunStatus::Interrupted)
                .count(),
            1
        );
        let out = notion_out(&app, &second);
        assert_eq!(out["sync"]["status"], "full");
        assert_eq!(ids(&out["new"]), [page_id(5)]);
        assert_eq!(ids(&out["changed"]), [p3.as_str()]);
        assert_eq!(
            out["changed"][0]["changes"],
            json!([{ "id": "st", "property": "Status", "old": "Planned", "new": "Urgent" }])
        );
        assert_eq!(ids(&out["gone"]), [p2.as_str()]);
        assert_eq!(out["sync"]["quiet"], 1);
        let text = shown(&app, &second);
        assert!(
            text.starts_with("**1 new, 1 changed, 1 gone** in **Customer Feedback** since"),
            "{text}"
        );
        assert!(
            text.contains("- Status: ~~Planned~~ → **Urgent**"),
            "{text}"
        );
        assert!(text.contains("### Gone · 1\n- [(untitled)]("), "{text}");
        assert!(
            text.contains("1 entry was edited without a change to a tracked property"),
            "{text}"
        );
        // The interrupted run committed nothing: this one compared with
        // the first run's state.
        assert_eq!(out["checkpoint"]["basedOn"], 1);
        assert_eq!(version(&app), 2);
        let state = committed(&app);
        assert_eq!(state["pages"].as_object().unwrap().len(), 3);
        assert!(state["pages"].get(&p2).is_none());
        let mark = state["mark"].as_str().unwrap().to_string();
        assert!(mark > first_mark);
        mark
    });

    // Nothing changed: an empty change set, from the committed mark. The
    // newest page comes back inside the two-minute overlap and isn't shown
    // again.
    let third = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        assert_eq!(last_since(&notion), minus_two_minutes(&second_mark));
        let out = notion_out(&app, &third);
        assert_eq!(out["sync"]["status"], "changes");
        assert_eq!(out["count"], 0);
        assert!(out["window"]["since"].as_str().unwrap() < second_mark.as_str());
        let text = shown(&app, &third);
        assert!(
            text.starts_with("**Nothing changed** in **Customer Feedback** since"),
            "{text}"
        );
        assert_eq!(version(&app), 3);
    });

    // An edit Notion lists late, inside the overlap before the mark: shown
    // once, then never again.
    let mark = DateTime::parse_from_rfc3339(&second_mark)
        .unwrap()
        .with_timezone(&Utc);
    let mut late = page(&page_id(6), FEEDBACK, "Late listing", "New", 0);
    late["last_edited_time"] = json!(
        (mark - chrono::Duration::seconds(50))
            .format("%Y-%m-%dT%H:%M:%S.000Z")
            .to_string()
    );
    notion.add(FEEDBACK, late);
    let fourth = session(async || run_once(&app(), &clock, ROUTINE).await);
    let fifth = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        assert_eq!(ids(&notion_out(&app, &fourth)["new"]), [page_id(6)]);
        assert_eq!(notion_out(&app, &fifth)["count"], 0);
    });

    // A tracked property is renamed and one value changes: the snapshot is
    // rebuilt by property id, and only the real change shows.
    notion.rename(FEEDBACK, "st", "Stage");
    notion.edit_status(&p1, "Done", 0);
    let sixth = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        let out = notion_out(&app, &sixth);
        assert_eq!(out["sync"]["status"], "rebuilt");
        assert_eq!(out["sync"]["reason"], "Status was renamed to Stage");
        assert!(out["new"].as_array().unwrap().is_empty());
        assert!(out["gone"].as_array().unwrap().is_empty());
        assert_eq!(ids(&out["changed"]), [p1.as_str()]);
        assert_eq!(out["changed"][0]["changes"][0]["property"], "Stage");
        assert_eq!(out["changed"][0]["changes"][0]["old"], "Urgent");
        let text = shown(&app, &sixth);
        assert!(
            text.starts_with("> **Snapshot rebuilt.** Status was renamed to Stage."),
            "{text}"
        );
        assert_eq!(committed(&app)["schema"]["st"]["name"], "Stage");
    });
    // And the next run is quiet again.
    let seventh = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        let out = notion_out(&app, &seventh);
        assert_eq!(out["sync"]["status"], "changes");
        assert_eq!(out["count"], 0);
    });
    drop(rt);
}

#[test]
fn a_failed_run_or_an_unfinished_read_commits_nothing() {
    let dir = scratch("notion-catch-up-failed");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let notion = rt.block_on(FakeNotion::start());
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let clock = Arc::new(PausedClock::new(Utc::now()));
    let app = || services_with_notion(&path, Arc::new(Host::default()), &notion.api, keys.clone());
    session(async || {
        let app = app();
        app.notion.connect(TOKEN, None).await.unwrap();
        app.db.with(|s| s.import(&routine())).unwrap();
        app.routines.publish(ROUTINE).await.unwrap();
    });
    let first = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        notion_out(&app, &first);
        assert_eq!(version(&app), 1);
    });

    // A new page, then the database is unshared: the run fails and the
    // state stays where it was.
    notion.add(
        FEEDBACK,
        page(&page_id(5), FEEDBACK, "Refunds take weeks", "New", 1),
    );
    notion.unshare(FEEDBACK);
    let failed = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        let record = app.db.with(|s| s.load_run(&failed)).unwrap();
        assert_eq!(record.status, RunStatus::Failed);
        assert_eq!(version(&app), 1);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.failures.len(), 1);
    });

    // Shared again: the next run shows the new page, which the failed run
    // didn't use up.
    notion.share(FEEDBACK);
    let recovered = session(async || run_once(&app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        let out = notion_out(&app, &recovered);
        assert_eq!(ids(&out["new"]), [page_id(5)]);
        assert_eq!(version(&app), 2);
    });
    drop(rt);
}
