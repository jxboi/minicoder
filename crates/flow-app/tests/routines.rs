//! Phases 1 and 2 of docs/PUBLISHED-ROUTINES-PLAN.md: revisions, and the
//! background runner, on an on-disk database (the Phase 0 fixture where it
//! matters) and tokio's paused clock.

mod common;

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use common::*;
use flow_app::routines::{self, Runner, RunnerLock, RunnerOptions};
use flow_core::run::{NodeStatus, RunStatus};
use flow_store::routines::{Admission, Admitted, INTERRUPTED, QueueState};
use flow_trigger::testing::PausedClock;
use flow_trigger::{TriggerHub, TriggerSettings};
use serde_json::json;

fn paused() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
}

fn runner(app: &flow_app::AppServices, clock: Arc<PausedClock>, hold_dispatch: bool) -> Runner {
    Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            clock,
            hold_dispatch,
            ..RunnerOptions::default()
        },
    )
}

/// 2026-12-03 01:00:30 UTC (09:00:30 in Singapore): half a minute before
/// the Shift Brief's next tick.
fn morning() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 3, 1, 0, 30).unwrap()
}

/// Sets every cursor of a workflow, as if it had been published then.
fn rewind(path: &std::path::Path, workflow_id: &str, to: DateTime<Utc>) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute(
        "UPDATE trigger_cursors SET cursor = ?2 WHERE workflow_id = ?1",
        rusqlite::params![workflow_id, to.timestamp_millis()],
    )
    .unwrap();
    conn.execute(
        "UPDATE published SET published_at = ?2 WHERE workflow_id = ?1",
        rusqlite::params![workflow_id, to.timestamp_millis()],
    )
    .unwrap();
}

/// Phase 1: the fixture migrates with its history and switches; a draft
/// edit leaves the revision alone; a publish advances the pointer; a
/// failed publish keeps the previous revision active.
#[test]
fn revisions_are_published_from_drafts_and_survive_edits() {
    let path = copy_fixture("revisions");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        // The fixture after migration: history and trigger switch kept.
        assert_eq!(app.db.with(|s| s.list_runs(SHIFT)).unwrap().len(), 2);
        assert_eq!(app.db.with(|s| s.triggers_enabled()).unwrap(), [SHIFT]);
        assert_eq!(app.db.with(|s| s.published(SHIFT)).unwrap(), None);

        let engine = app.runtime.engine().clone();
        let first = routines::publish(&app.db, &engine, SHIFT).await.unwrap();
        assert_eq!(first.number, 1);
        let active = app.db.with(|s| s.published(SHIFT)).unwrap().unwrap();
        assert_eq!(active.revision_id, first.id);

        // A draft edit is only a draft.
        let mut draft = app.db.with(|s| s.load(SHIFT)).unwrap();
        let brief = draft.nodes.iter_mut().find(|n| n.id == "brief").unwrap();
        brief.config = json!({ "template": "Pulse v2 at {{ input.time }}" });
        flow_app::triggers::save_workflow(&app.db, &app.triggers, draft.clone())
            .await
            .unwrap();
        let kept = app.db.with(|s| s.revision(&first.id)).unwrap();
        assert_eq!(kept, first);
        assert_eq!(
            app.db
                .with(|s| s.published(SHIFT))
                .unwrap()
                .unwrap()
                .revision_id,
            first.id
        );

        // A draft that can't be published leaves the active revision.
        let mut broken = draft.clone();
        broken.nodes.push(
            serde_json::from_value(json!({
                "id": "post", "kind": "data.http", "label": "Post it",
                "position": { "x": 0, "y": 0 }, "config": { "url": "https://example.com" }
            }))
            .unwrap(),
        );
        app.db.with(|s| s.save(&broken)).unwrap();
        let refused = routines::publish(&app.db, &engine, SHIFT)
            .await
            .unwrap_err();
        assert!(
            refused.contains("“Post it” (data.http) can't run"),
            "{refused}"
        );
        assert_eq!(app.db.with(|s| s.revisions(SHIFT)).unwrap().len(), 1);
        assert_eq!(
            app.db
                .with(|s| s.published(SHIFT))
                .unwrap()
                .unwrap()
                .revision_id,
            first.id
        );

        // The fixed draft publishes as revision 2.
        app.db.with(|s| s.save(&draft)).unwrap();
        let second = routines::publish(&app.db, &engine, SHIFT).await.unwrap();
        assert_eq!(second.number, 2);
        assert_eq!(second.workflow.nodes, draft.nodes);
        let active = app.db.with(|s| s.published(SHIFT)).unwrap().unwrap();
        assert_eq!((active.revision_id, active.number), (second.id.clone(), 2));
        let numbers: Vec<i64> = app
            .db
            .with(|s| s.revisions(SHIFT))
            .unwrap()
            .iter()
            .map(|r| r.number)
            .collect();
        assert_eq!(numbers, [2, 1]);

        // A workflow with no schedule has nothing to publish yet.
        let refused = routines::publish(&app.db, &engine, APPROVE)
            .await
            .unwrap_err();
        assert!(
            refused
                .contains("no Schedule, Webhook, Form, Mini app submitted or List changed trigger"),
            "{refused}"
        );
        assert!(refused.contains("logic.approve"), "{refused}");
    });
}

/// Phase 2: the runner admits the due time with a new run id and the
/// active revision, then dispatches that revision through the runtime;
/// History has the run under the same id.
#[test]
fn a_published_schedule_runs_on_the_runner() {
    let path = copy_fixture("runner");
    paused().block_on(async {
        let app = services(&path, Arc::new(Host::default()));
        let engine = app.runtime.engine().clone();
        let revision = routines::publish(&app.db, &engine, SHIFT).await.unwrap();
        rewind(&path, SHIFT, morning());
        let clock = Arc::new(PausedClock::new(morning()));
        let runner = runner(&app, clock, false);
        assert_eq!(runner.recover().await.unwrap(), Default::default());
        let cancel = tokio_util::sync::CancellationToken::new();
        let task = tokio::spawn({
            let (runner, cancel) = (runner.clone(), cancel.clone());
            async move { runner.run(cancel).await }
        });

        tokio::time::sleep(Duration::from_secs(31)).await;
        let queue = until(|| {
            let q = app.db.with(|s| s.queue(Some(SHIFT))).unwrap();
            q.first().filter(|q| q.state == QueueState::Done).cloned()
        })
        .await;
        assert_eq!(queue.revision_id, revision.id);
        assert_eq!(
            queue.scheduled_at,
            Some(
                Utc.with_ymd_and_hms(2026, 12, 3, 1, 1, 0)
                    .unwrap()
                    .timestamp_millis()
            )
        );
        let record = app.db.with(|s| s.load_run(&queue.run_id)).unwrap();
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        assert_eq!(record.trigger.as_ref().unwrap().node, "clock");
        assert_eq!(
            flow_runtime::shown(&record)[0].value,
            "Shift pulse at 2026-12-03T09:01:00+08:00 (Asia/Singapore)"
        );
        assert_eq!(record.nodes["manual"].status, NodeStatus::Skipped);

        // And the next minute, another one.
        tokio::time::sleep(Duration::from_secs(60)).await;
        until(|| {
            let q = app.db.with(|s| s.queue(Some(SHIFT))).unwrap();
            (q.len() == 2 && q[1].state == QueueState::Done).then_some(())
        })
        .await;
        cancel.cancel();
        task.await.unwrap();
    });
}

/// Phase 2: a runner that was off for five due times admits one run for
/// the latest of them, keeping its scheduled time and time zone.
#[test]
fn missed_times_are_coalesced_into_one_run() {
    let path = copy_fixture("coalesce");
    paused().block_on(async {
        let app = services(&path, Arc::new(Host::default()));
        let engine = app.runtime.engine().clone();
        routines::publish(&app.db, &engine, SHIFT).await.unwrap();
        rewind(&path, SHIFT, morning());
        let clock = Arc::new(PausedClock::new(morning()));
        clock.jump(chrono::Duration::minutes(5));
        let runner = runner(&app, clock, true);

        runner.admit_due().await.unwrap();
        let queue = app.db.with(|s| s.queue(Some(SHIFT))).unwrap();
        assert_eq!(queue.len(), 1);
        let run = &queue[0];
        assert_eq!(run.state, QueueState::Queued);
        assert_eq!(
            run.scheduled_at,
            Some(
                Utc.with_ymd_and_hms(2026, 12, 3, 1, 5, 0)
                    .unwrap()
                    .timestamp_millis()
            )
        );
        assert_eq!(run.input["time"], "2026-12-03T09:05:00+08:00");
        assert_eq!(run.input["timezone"], "Asia/Singapore");
        assert_eq!(run.input["missed"], 4);
        assert_eq!(run.input["late"], true);
        assert!(
            run.detail.contains("1 run for 5 missed times"),
            "{}",
            run.detail
        );
        assert_eq!(
            app.db.with(|s| s.trigger_cursor(SHIFT, "clock")).unwrap(),
            run.scheduled_at
        );

        // Nothing more is due, and nothing more is queued.
        runner.admit_due().await.unwrap();
        assert_eq!(app.db.with(|s| s.queue(Some(SHIFT))).unwrap().len(), 1);
    });
}

/// Phase 2: the runner stops between admission and dispatch. The restart
/// dispatches the same run, under its original id, with the revision it
/// was admitted with, even though a newer one was published meanwhile.
#[test]
fn a_restart_recovers_a_queued_run_with_its_id_and_revision() {
    let path = copy_fixture("restart");
    let start = morning();
    let (run_id, first) = paused().block_on(async {
        let app = services(&path, Arc::new(Host::default()));
        let engine = app.runtime.engine().clone();
        let first = routines::publish(&app.db, &engine, SHIFT).await.unwrap();
        rewind(&path, SHIFT, start);
        let clock = Arc::new(PausedClock::new(start));
        clock.jump(chrono::Duration::seconds(45));
        let runner = runner(&app, clock, true);
        runner.admit_due().await.unwrap();
        assert!(runner.dispatch().await.unwrap().is_empty(), "held");
        let queue = app.db.with(|s| s.queue(Some(SHIFT))).unwrap();
        assert_eq!(queue.len(), 1);
        (queue[0].run_id.clone(), first)
        // The runtime is dropped here: the runner "crashes".
    });

    // Meanwhile, an edit is published.
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let mut draft = app.db.with(|s| s.load(SHIFT)).unwrap();
        let brief = draft.nodes.iter_mut().find(|n| n.id == "brief").unwrap();
        brief.config = json!({ "template": "Revision 2 at {{ input.time }}" });
        app.db.with(|s| s.save(&draft)).unwrap();
        let second = routines::publish(&app.db, app.runtime.engine(), SHIFT)
            .await
            .unwrap();
        assert_eq!(second.number, 2);
    });

    paused().block_on(async {
        let app = services(&path, Arc::new(Host::default()));
        let clock = Arc::new(PausedClock::new(start + chrono::Duration::seconds(50)));
        let runner = runner(&app, clock, false);
        let recovered = runner.recover().await.unwrap();
        assert_eq!(recovered.queued, std::slice::from_ref(&run_id));
        assert!(recovered.interrupted.is_empty());
        assert_eq!(
            runner.dispatch().await.unwrap(),
            std::slice::from_ref(&run_id)
        );
        let record = until(|| {
            app.db
                .with(|s| s.load_run(&run_id))
                .ok()
                .filter(|r| r.status.is_finished())
        })
        .await;
        assert_eq!(record.status, RunStatus::Succeeded);
        assert_eq!(
            flow_runtime::shown(&record)[0].value,
            "Shift pulse at 2026-12-03T09:01:00+08:00 (Asia/Singapore)",
            "revision 1 ran, not the newer one"
        );
        let queued = app.db.with(|s| s.queued_run(&run_id)).unwrap().unwrap();
        assert_eq!(queued.revision_id, first.id);
        until(|| {
            let q = app.db.with(|s| s.queued_run(&run_id)).unwrap().unwrap();
            (q.state == QueueState::Done).then_some(())
        })
        .await;
    });
}

/// Phase 2: a run that was executing when the runner died ends up
/// Interrupted on the next start. The editor starting in between (legacy
/// restore) leaves it alone, and doesn't cancel it as it would its own.
#[test]
fn an_executing_run_ends_interrupted_after_a_crash() {
    let path = scratch("crash").join("minicoder.db");
    // A routine with a slow step. Published through the store: the
    // runner's node allowlist is the app's publish check, not the store's.
    let slow: flow_core::Workflow = serde_json::from_value(json!({
        "id": "slow", "name": "Slow routine",
        "nodes": [
            { "id": "tick", "kind": "trigger.schedule", "position": { "x": 0, "y": 0 },
              "config": { "cron": "0 9 * * *", "timezone": "UTC" } },
            { "id": "wait", "kind": "logic.delay", "position": { "x": 0, "y": 0 },
              "config": { "seconds": 600 } },
            { "id": "show", "kind": "output.display", "position": { "x": 0, "y": 0 }, "config": {} }
        ],
        "edges": [
            { "id": "a", "source": "tick", "sourcePort": "out", "target": "wait", "targetPort": "in" },
            { "id": "b", "source": "wait", "sourcePort": "out", "target": "show", "targetPort": "in" }
        ]
    }))
    .unwrap();
    let run_id = session(async || {
        let app = services(&path, Arc::new(Host::default()));
        app.db.with(|s| s.import(&slow)).unwrap();
        app.db
            .with(|s| s.publish(&slow, &["tick".into()], 0))
            .unwrap();
        let admitted = app
            .db
            .with(|s| {
                s.admit(&Admission::schedule(
                    "slow",
                    "tick",
                    "trigger.schedule",
                    json!({ "time": "2026-12-03T09:00:00+00:00" }),
                    "0 9 * * *".into(),
                    1,
                ))
            })
            .unwrap();
        let Admitted::Queued { run_id, .. } = admitted else {
            panic!("{admitted:?}")
        };
        let runner = runner(&app, Arc::new(PausedClock::new(morning())), false);
        runner.dispatch().await.unwrap();
        until(|| {
            app.db
                .with(|s| s.load_run(&run_id))
                .ok()
                .filter(|r| r.nodes.get("wait").is_some_and(|n| n.started_ms.is_some()))
        })
        .await;
        run_id
        // The runtime is dropped mid-step: the runner "crashes".
    });

    // The editor opens the database first: its restore leaves the run be.
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        assert!(flow_app::restore_paused(&app.runtime, Arc::new(|_| {})).is_empty());
        let run = app.db.with(|s| s.load_run(&run_id)).unwrap();
        assert_eq!(run.status, RunStatus::Running);
    });

    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let runner = runner(&app, Arc::new(PausedClock::new(morning())), false);
        let recovered = runner.recover().await.unwrap();
        assert_eq!(recovered.interrupted, std::slice::from_ref(&run_id));
        assert!(recovered.queued.is_empty());
        let run = app.db.with(|s| s.load_run(&run_id)).unwrap();
        assert_eq!(run.status, RunStatus::Interrupted);
        assert_eq!(run.error.as_deref(), Some(INTERRUPTED));
        assert_eq!(run.nodes["wait"].status, NodeStatus::Cancelled);
        assert_eq!(
            app.db
                .with(|s| s.queued_run(&run_id))
                .unwrap()
                .unwrap()
                .state,
            QueueState::Interrupted
        );
        // Not retried on its own.
        assert!(runner.dispatch().await.unwrap().is_empty());
    });
}

/// Phase 2: the editor's hub still has the workflow's schedule on in
/// memory when it is published (by another process, as far as it knows).
/// It stops admitting work: only the runner runs it now.
#[test]
fn an_old_trigger_stops_admitting_work_after_publication() {
    let path = copy_fixture("ownership");
    paused().block_on(async {
        let host = Arc::new(Host::default());
        let app = services(&path, host.clone());
        let clock = Arc::new(PausedClock::new(morning()));
        let hub = TriggerHub::with_clock(
            app.runtime.clone(),
            host.clone(),
            TriggerSettings { webhook_port: 0 },
            clock.clone(),
        );
        flow_app::triggers::guard(&app.db, &hub);
        let restored = flow_app::triggers::restore(&app.db, &hub).await;
        assert!(restored[0].1.as_ref().unwrap().enabled);

        // Another process publishes it.
        let other = services(&path, Arc::new(Host::default()));
        routines::publish(&other.db, other.runtime.engine(), SHIFT)
            .await
            .unwrap();

        tokio::time::sleep(Duration::from_secs(31)).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(host.runs.lock().unwrap().is_empty(), "the old trigger ran");
        assert_eq!(app.db.with(|s| s.list_runs(SHIFT)).unwrap().len(), 2);
        let status = hub.status(SHIFT);
        assert_eq!(
            status.triggers[0].error.as_deref(),
            Some(flow_app::triggers::PUBLISHED)
        );

        // And the legacy switch no longer turns it on.
        let again = TriggerHub::with_clock(
            app.runtime.clone(),
            host.clone(),
            TriggerSettings { webhook_port: 0 },
            clock,
        );
        assert!(
            flow_app::triggers::restore(&app.db, &again)
                .await
                .is_empty()
        );
        let refused = flow_app::triggers::enable(&app.db, &again, SHIFT)
            .await
            .unwrap_err();
        assert_eq!(refused, flow_app::triggers::PUBLISHED);
        hub.shutdown().await;
    });
}

/// Phase 2: one runner per data folder.
#[test]
fn a_second_runner_is_refused_on_the_same_data_folder() {
    let dir = scratch("lock");
    let first = RunnerLock::acquire(&dir).unwrap();
    let second = RunnerLock::acquire(&dir).err().expect("refused");
    assert!(second.contains("another runner"), "{second}");
    // Another folder is another runner.
    assert!(RunnerLock::acquire(&scratch("lock-other")).is_ok());
    drop(first);
    assert!(RunnerLock::acquire(&dir).is_ok());
}
