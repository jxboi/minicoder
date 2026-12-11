//! Phase 0 of docs/PUBLISHED-ROUTINES-PLAN.md: the compatibility baseline.
//!
//! `tests/fixtures/legacy/minicoder.db` is a data folder's database as the
//! build before published routines wrote it (schema version 6), made by
//! `write_legacy_fixture` below. It holds:
//!
//! - Singapore Shift Brief with its triggers switched on (legacy mode),
//!   and two finished runs: one from its Manual trigger, one from its
//!   schedule;
//! - Publish note (now Review a note), with a run paused on its approval.
//!
//! These tests copy it to a temp folder and check that the current build
//! opens it, still runs the legacy workflow (by hand and from its
//! schedule), and answers the saved approval after a restart.

mod common;

use std::sync::Arc;
use std::time::Duration;

use chrono::TimeZone;
use common::*;
use flow_core::run::{RunStatus, RunTrigger};
use flow_engine::RunOptions;
use flow_runtime::RunRequest;
use flow_trigger::testing::PausedClock;
use flow_trigger::{TriggerHub, TriggerSettings};
use serde_json::json;

/// Writes the fixture. Run by hand, and only from a build whose schema is
/// the one the fixture stands for:
/// `cargo test -p flow-app --test legacy_fixture -- --ignored write_legacy_fixture`
#[test]
#[ignore = "writes the checked-in fixture"]
fn write_legacy_fixture() {
    let dir = scratch("write-legacy-fixture");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let shift = example("shift-brief.json");
        let approve = example("approve.json");
        app.db.with(|s| s.import(&shift)).unwrap();
        app.db.with(|s| s.import(&approve)).unwrap();
        app.db
            .with(|s| s.set_triggers_enabled(SHIFT, true))
            .unwrap();

        // A run from the editor…
        let manual = app
            .runtime
            .start(
                RunRequest::new(shift.clone(), json!({ "note": "Fixture handover" })),
                Arc::new(|_| {}),
            )
            .unwrap();
        assert_eq!(manual.wait().await.unwrap().status, RunStatus::Succeeded);
        // …and one from its schedule, as the trigger hub starts them.
        let spec = flow_trigger::CronSpec::parse("* * * * *", "Asia/Singapore").unwrap();
        let at = chrono::Utc.with_ymd_and_hms(2026, 12, 1, 1, 0, 0).unwrap();
        let scheduled = app
            .runtime
            .start(
                RunRequest::new(shift, spec.event(at, false))
                    .with_options(RunOptions {
                        trigger: Some("clock".into()),
                        ..Default::default()
                    })
                    .triggered_by(RunTrigger {
                        kind: flow_trigger::SCHEDULE.into(),
                        node: "clock".into(),
                        detail: "* * * * *".into(),
                        parent: None,
                    }),
                Arc::new(|_| {}),
            )
            .unwrap();
        assert_eq!(scheduled.wait().await.unwrap().status, RunStatus::Succeeded);

        // A run paused on its approval when the app quit.
        let paused = app
            .runtime
            .start(
                RunRequest::new(approve, json!({ "note": "Fixture note" })),
                Arc::new(|_| {}),
            )
            .unwrap();
        let id = paused.run_id.clone();
        until(|| {
            app.db
                .with(|s| s.load_run(&id))
                .ok()
                .filter(|r| r.status == RunStatus::Waiting)
        })
        .await;
    });
    assert_legacy_schema(&path);
    let destination = fixture_dir();
    std::fs::create_dir_all(&destination).unwrap();
    std::fs::copy(path, destination.join("minicoder.db")).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The fixture opens, and keeps its workflows, switches and history.
#[test]
fn the_fixture_opens_with_its_workflows_switches_and_history() {
    let path = copy_fixture("open");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let listed = app.db.with(|s| s.list()).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(app.db.with(|s| s.triggers_enabled()).unwrap(), [SHIFT]);

        let runs = app.db.with(|s| s.list_runs(SHIFT)).unwrap();
        assert_eq!(runs.len(), 2);
        assert!(runs.iter().all(|r| r.status == RunStatus::Succeeded));
        assert_eq!(
            runs.iter()
                .filter_map(|r| r.trigger.as_ref())
                .map(|t| t.node.as_str())
                .collect::<Vec<_>>(),
            ["clock"]
        );
        let paused = app.db.with(|s| s.list_runs(APPROVE)).unwrap();
        assert_eq!(paused.len(), 1);
        assert_eq!(paused[0].status, RunStatus::Waiting);
    });
}

/// Preview runs the draft with no trigger selected. The Manual trigger uses
/// the form values and the Schedule node supplies a sample tick.
#[test]
fn its_legacy_workflow_still_runs() {
    let path = copy_fixture("runs");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let draft = app.db.with(|s| s.load(SHIFT)).unwrap();
        let record = app
            .runtime
            .start(
                RunRequest::new(draft, json!({ "note": "Day shift handed over" })),
                Arc::new(|_| {}),
            )
            .unwrap()
            .wait()
            .await
            .unwrap();
        assert_eq!(record.status, RunStatus::Succeeded);
        let shown = flow_runtime::shown(&record);
        let [scheduled, manual] = shown.as_slice() else {
            panic!("expected both Preview outputs, got {shown:?}");
        };
        assert_eq!(manual.node, "manual");
        assert_eq!(manual.value, "Desk handover: Day shift handed over");
        assert_eq!(scheduled.node, "scheduled");
        let tick = &record.nodes["clock"].outputs.as_ref().unwrap()["out"];
        assert_eq!(tick["timezone"], "Asia/Singapore");
        let time = tick["time"].as_str().unwrap();
        assert_eq!(
            scheduled.value,
            format!("Shift pulse at {time} (Asia/Singapore)")
        );
        assert!(record.trigger.is_none());
        assert_eq!(app.db.with(|s| s.list_runs(SHIFT)).unwrap().len(), 3);
    });
}

#[test]
fn its_switched_on_schedule_fires_on_the_paused_clock() {
    let path = copy_fixture("schedule");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    rt.block_on(async {
        let host = Arc::new(Host::default());
        let app = services(&path, host.clone());
        let start = chrono::Utc.with_ymd_and_hms(2026, 12, 3, 1, 0, 30).unwrap();
        let hub = TriggerHub::with_clock(
            app.runtime.clone(),
            host.clone(),
            TriggerSettings { webhook_port: 0 },
            Arc::new(PausedClock::new(start)),
        );
        let restored = flow_app::triggers::restore(&app.db, &hub).await;
        assert_eq!(restored.len(), 1);
        assert!(restored[0].1.as_ref().unwrap().enabled);

        tokio::time::sleep(Duration::from_secs(31)).await;
        let runs = until(|| {
            let runs = host.runs.lock().unwrap().clone();
            (!runs.is_empty()).then_some(runs)
        })
        .await;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, RunStatus::Succeeded);
        let shown = flow_runtime::shown(&runs[0]);
        assert_eq!(
            shown[0].value,
            "Shift pulse at 2026-12-03T09:01:00+08:00 (Asia/Singapore)"
        );
        hub.shutdown().await;
    });
}

/// The saved approval is picked up after a restart and answering it
/// finishes the run; nothing that had finished runs again.
#[test]
fn its_saved_approval_is_answered_after_a_restart() {
    let path = copy_fixture("approval");
    let run_id = session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let paused = app.db.with(|s| s.list_runs(APPROVE)).unwrap();
        let run_id = paused[0].id.clone();
        let restored = flow_app::restore_paused(&app.runtime, Arc::new(|_| {}));
        assert_eq!(restored, std::slice::from_ref(&run_id));
        let (_, wait) = until(|| app.runtime.waits().open().into_iter().next()).await;
        assert_eq!(wait.message, "Publish “Fixture note”?");
        flow_app::waits::answer(
            &app.runtime,
            &run_id,
            &wait.key,
            Some("Approve".into()),
            None,
            serde_json::Value::Null,
            "preview",
        )
        .unwrap();
        let done = until(|| {
            app.db
                .with(|s| s.load_run(&run_id))
                .ok()
                .filter(|r| r.status.is_finished())
        })
        .await;
        assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.error);
        let shown = flow_runtime::shown(&done);
        assert_eq!(shown[0].value["choice"], "Approve");
        assert_eq!(shown[0].value["input"]["note"], "Fixture note");
        run_id
    });
    // Another start finds nothing left to pick up.
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        assert!(flow_app::restore_paused(&app.runtime, Arc::new(|_| {})).is_empty());
        let run = app.db.with(|s| s.load_run(&run_id)).unwrap();
        assert_eq!(run.status, RunStatus::Succeeded);
    });
}
