//! Phase 3 of docs/PUBLISHED-ROUTINES-PLAN.md: Pause and Resume, the
//! draft against the active revision, rerunning interrupted runs, **Live**
//! and **History**, and the runner's LaunchAgent, against a fake
//! (`launchctl` and `~/Library/LaunchAgents` are never touched).

mod common;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, TimeZone, Utc};
use common::*;
use flow_app::routines::{self, Routines, Runner, RunnerLock, RunnerOptions};
use flow_app::supervisor::{AgentState, Job, LaunchAgents, Supervisor};
use flow_core::run::RunStatus;
use flow_store::routines::{Admitted, QueueState};
use flow_trigger::Clock;
use flow_trigger::testing::PausedClock;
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

/// 2026-12-03 01:00:30 UTC (09:00:30 in Singapore).
fn morning() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 3, 1, 0, 30).unwrap()
}

fn rewind(path: &Path, workflow_id: &str, to: DateTime<Utc>) {
    let conn = rusqlite::Connection::open(path).unwrap();
    for sql in [
        "UPDATE trigger_cursors SET cursor = ?2 WHERE workflow_id = ?1",
        "UPDATE published SET published_at = ?2 WHERE workflow_id = ?1",
    ] {
        conn.execute(sql, rusqlite::params![workflow_id, to.timestamp_millis()])
            .unwrap();
    }
}

/// Waits for a run to finish and returns what it showed.
async fn shown(app: &flow_app::AppServices, run_id: &str) -> String {
    let record = until(|| {
        app.db
            .with(|s| s.load_run(run_id))
            .ok()
            .filter(|r| r.status.is_finished())
    })
    .await;
    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
    flow_runtime::shown(&record)[0]
        .value
        .as_str()
        .unwrap()
        .to_string()
}

/// `~/Library/LaunchAgents` and `launchctl`, in memory. A loaded job
/// "runs" (has a pid) until a test stops it.
#[derive(Default)]
struct FakeAgents {
    plists: Mutex<HashMap<String, String>>,
    jobs: Mutex<HashMap<String, Job>>,
    calls: Mutex<Vec<String>>,
}

impl FakeAgents {
    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }
    /// The runner exits and launchd hasn't restarted it.
    fn crash(&self, label: &str) {
        self.jobs.lock().unwrap().insert(
            label.into(),
            Job {
                pid: None,
                last_exit: Some(1),
            },
        );
    }
    fn installed(&self) -> Vec<String> {
        self.plists.lock().unwrap().keys().cloned().collect()
    }
    fn loaded(&self) -> Vec<String> {
        self.jobs.lock().unwrap().keys().cloned().collect()
    }
}

impl LaunchAgents for FakeAgents {
    fn plist_path(&self, label: &str) -> PathBuf {
        PathBuf::from("/fake/LaunchAgents").join(format!("{label}.plist"))
    }
    fn read_plist(&self, label: &str) -> Result<Option<String>, String> {
        Ok(self.plists.lock().unwrap().get(label).cloned())
    }
    fn write_plist(&self, label: &str, contents: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("write {label}"));
        self.plists
            .lock()
            .unwrap()
            .insert(label.into(), contents.into());
        Ok(())
    }
    fn remove_plist(&self, label: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("remove {label}"));
        self.plists.lock().unwrap().remove(label);
        Ok(())
    }
    fn load(&self, label: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("load {label}"));
        if !self.plists.lock().unwrap().contains_key(label) {
            return Err("no plist".into());
        }
        self.jobs.lock().unwrap().insert(
            label.into(),
            Job {
                pid: Some(4242),
                last_exit: None,
            },
        );
        Ok(())
    }
    fn unload(&self, label: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("unload {label}"));
        self.jobs.lock().unwrap().remove(label);
        Ok(())
    }
    fn job(&self, label: &str) -> Result<Option<Job>, String> {
        Ok(self.jobs.lock().unwrap().get(label).cloned())
    }
}

const LABEL: &str = "test.minicoder.runner";
const CLI: &str = "/opt/minicoder/minicoder-cli";

/// Routines for the database at `path` (its folder is the data folder),
/// supervised through `agents`.
fn routines_for(app: &flow_app::AppServices, path: &Path, agents: Arc<FakeAgents>) -> Routines {
    Routines::new(
        app.db.clone(),
        app.runtime.engine().clone(),
        Some(path.parent().unwrap().to_path_buf()),
        Supervisor::new(agents, Ok(PathBuf::from(CLI)), Some(LABEL.into())),
    )
}

/// Pause stops new admissions and holds what's queued, which stays
/// listed; Resume skips the times missed while paused and dispatches the
/// queued run. The agent goes when the last routine is paused and comes
/// back on Resume.
#[test]
fn pause_holds_admissions_and_queued_work() {
    let path = copy_fixture("pause");
    paused().block_on(async {
        let app = services(&path, Arc::new(Host::default()));
        let agents = Arc::new(FakeAgents::default());
        let routines = routines_for(&app, &path, agents.clone());
        let live = routines.publish(SHIFT).await.unwrap();
        assert_eq!(live.revision.as_ref().unwrap().number, 1);
        assert_eq!(live.runner.agent.state, AgentState::Running);
        assert_eq!(
            agents.calls(),
            [format!("write {LABEL}"), format!("load {LABEL}")]
        );

        rewind(&path, SHIFT, morning());
        let clock = Arc::new(PausedClock::new(morning()));
        clock.jump(chrono::Duration::seconds(45));
        let held = runner(&app, clock.clone(), true);
        held.admit_due().await.unwrap();
        let queued = app.db.with(|s| s.queue(Some(SHIFT))).unwrap();
        assert_eq!(queued.len(), 1);
        let run_id = queued[0].run_id.clone();

        let live = routines.pause(SHIFT).await.unwrap();
        assert!(live.paused_at.is_some());
        assert_eq!(live.next_run, None, "nothing is due while paused");
        assert_eq!(live.queue.len(), 1, "queued work stays visible");
        assert_eq!(live.queue[0].run_id, run_id);
        assert_eq!(live.queue[0].revision, 1);
        // The last active routine paused: the agent is removed.
        assert_eq!(live.runner.agent.state, AgentState::Idle);
        assert_eq!(
            agents.calls(),
            [format!("unload {LABEL}"), format!("remove {LABEL}")]
        );

        // Paused: a due time admits nothing (the cursor stays), and the
        // queued run isn't dispatched.
        clock.jump(chrono::Duration::minutes(3));
        let runner = runner(&app, clock.clone(), false);
        runner.admit_due().await.unwrap();
        let admitted = app
            .db
            .with(|s| {
                s.admit(&flow_store::routines::Admission {
                    workflow_id: SHIFT.into(),
                    node: "clock".into(),
                    kind: "trigger.schedule".into(),
                    input: json!({}),
                    detail: "by hand".into(),
                    scheduled_at: Some(clock.now().timestamp_millis()),
                })
            })
            .unwrap();
        assert_eq!(admitted, Admitted::Paused);
        assert!(runner.dispatch().await.unwrap().is_empty());
        assert_eq!(app.db.with(|s| s.queue(Some(SHIFT))).unwrap().len(), 1);

        // Resume: the cursor moves to now (missed times are skipped), the
        // queued run goes, and the agent is back.
        let live = routines.resume(SHIFT).await.unwrap();
        assert_eq!(live.paused_at, None);
        assert_eq!(live.runner.agent.state, AgentState::Running);
        let cursor = app.db.with(|s| s.trigger_cursor(SHIFT, "clock")).unwrap();
        assert!(cursor.unwrap() > morning().timestamp_millis() + 60_000);
        assert_eq!(
            runner.dispatch().await.unwrap(),
            std::slice::from_ref(&run_id)
        );
        assert!(shown(&app, &run_id).await.starts_with("Shift pulse at"));
    });
}

/// Manual Preview runs the draft; scheduled runs run the active revision;
/// republishing changes the revision the next admission pins. **Live**
/// says when the draft has edits that aren't published.
#[test]
fn drafts_preview_while_the_revision_runs() {
    let path = copy_fixture("draft");
    paused().block_on(async {
        let app = services(&path, Arc::new(Host::default()));
        let routines = routines_for(&app, &path, Arc::new(FakeAgents::default()));
        routines.publish(SHIFT).await.unwrap();
        rewind(&path, SHIFT, morning());

        let mut draft = app.db.with(|s| s.load(SHIFT)).unwrap();
        let brief = draft.nodes.iter_mut().find(|n| n.id == "brief").unwrap();
        brief.config = json!({ "template": "Draft at {{ input.time }}" });
        flow_app::triggers::save_workflow(&app.db, &app.triggers, draft.clone())
            .await
            .unwrap();
        let live = routines.status(SHIFT).await.unwrap();
        assert!(live.unpublished_edits);
        assert_eq!(live.revision.as_ref().unwrap().number, 1);

        // Preview: a manual run of the draft.
        let started = app
            .runtime
            .start(
                flow_runtime::RunRequest::new(draft.clone(), json!({})),
                Arc::new(|_| {}),
            )
            .unwrap();
        let record = started.wait().await.unwrap();
        let preview = flow_runtime::shown(&record)[0].value.clone();
        assert!(
            preview.as_str().unwrap().starts_with("Draft at"),
            "{preview}"
        );

        // Scheduled: the active revision.
        let clock = Arc::new(PausedClock::new(morning()));
        clock.jump(chrono::Duration::seconds(45));
        let runner = runner(&app, clock.clone(), false);
        runner.admit_due().await.unwrap();
        let first = runner.dispatch().await.unwrap();
        assert!(shown(&app, &first[0]).await.starts_with("Shift pulse at"));

        // Republish: the next admission pins revision 2.
        let live = routines.publish(SHIFT).await.unwrap();
        assert!(!live.unpublished_edits);
        assert_eq!(live.revision.as_ref().unwrap().number, 2);
        clock.jump(chrono::Duration::minutes(1));
        until(|| {
            let q = app.db.with(|s| s.queued_run(&first[0])).unwrap().unwrap();
            (q.state == QueueState::Done).then_some(())
        })
        .await;
        runner.admit_due().await.unwrap();
        let second = runner.dispatch().await.unwrap();
        assert_eq!(second.len(), 1);
        assert!(shown(&app, &second[0]).await.starts_with("Draft at"));

        let history = routines.history(SHIFT).await.unwrap();
        let revisions: Vec<i64> = history.iter().map(|r| r.revision).collect();
        assert_eq!(revisions, [2, 1], "newest first, with their revisions");
        assert_eq!(history[0].run.trigger.as_ref().unwrap().node, "clock");
        assert!(
            history[0].shown[0]
                .value
                .as_str()
                .unwrap()
                .starts_with("Draft at"),
            "{:?}",
            history[0].shown
        );
        // The Preview run isn't the routine's.
        assert_eq!(history.len(), 2);
        let live = routines.status(SHIFT).await.unwrap();
        assert_eq!(live.last_run.unwrap().run.id, second[0]);
    });
}

/// An interrupted run can be rerun once, on its revision, under a new id;
/// History links the two.
#[test]
fn interrupted_runs_can_be_rerun() {
    let path = copy_fixture("rerun");
    paused().block_on(async {
        let app = services(&path, Arc::new(Host::default()));
        let routines = routines_for(&app, &path, Arc::new(FakeAgents::default()));
        routines.publish(SHIFT).await.unwrap();
        rewind(&path, SHIFT, morning());
        let clock = Arc::new(PausedClock::new(morning()));
        clock.jump(chrono::Duration::seconds(45));
        let runner = runner(&app, clock, false);
        runner.admit_due().await.unwrap();
        // Claimed, then the runner dies before the run saves anything.
        let claimed = app.db.with(|s| s.claim_next("gone")).unwrap().unwrap();
        let recovered = runner.recover().await.unwrap();
        assert_eq!(recovered.interrupted, std::slice::from_ref(&claimed.run_id));

        let history = routines.history(SHIFT).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].run.status, RunStatus::Interrupted);
        assert!(history[0].can_rerun);

        // Only interrupted runs.
        let manual = app.db.with(|s| s.list_runs(SHIFT)).unwrap();
        let legacy = manual.iter().find(|r| r.id != claimed.run_id).unwrap();
        assert!(routines.rerun(&legacy.id).await.is_err());

        let again = routines.rerun(&claimed.run_id).await.unwrap();
        assert_ne!(again.run_id, claimed.run_id);
        assert_eq!(again.revision, 1);
        assert_eq!(again.state, "queued");
        let refused = routines.rerun(&claimed.run_id).await.unwrap_err();
        assert!(refused.contains("rerun already"), "{refused}");

        assert_eq!(
            runner.dispatch().await.unwrap(),
            std::slice::from_ref(&again.run_id)
        );
        assert!(
            shown(&app, &again.run_id)
                .await
                .starts_with("Shift pulse at")
        );
        let history = routines.history(SHIFT).await.unwrap();
        assert_eq!(history[0].run.id, again.run_id);
        assert_eq!(
            history[0].rerun_of.as_deref(),
            Some(claimed.run_id.as_str())
        );
        assert!(history[1].rerun && !history[1].can_rerun);

        // Unpublished: nothing to rerun into.
        routines.unpublish(SHIFT).await.unwrap();
        assert!(
            routines
                .history(SHIFT)
                .await
                .unwrap()
                .iter()
                .all(|r| !r.can_rerun)
        );
    });
}

/// **Live**: next run, a due time the runner missed, the runner's lock.
#[test]
fn live_reports_the_next_run_and_the_runner() {
    let path = copy_fixture("live");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let routines = routines_for(&app, &path, Arc::new(FakeAgents::default()));
        let before = routines.status(SHIFT).await.unwrap();
        assert!(before.revision.is_none());
        assert!(before.problems.is_empty(), "{:?}", before.problems);
        let approve = routines.status(APPROVE).await.unwrap();
        assert!(approve.problems.iter().any(|p| p.contains("no Schedule")));

        let live = routines.publish(SHIFT).await.unwrap();
        let next = live.next_run.unwrap();
        let now = Utc::now().timestamp_millis();
        assert!(next > now && next <= now + 60_000, "every minute");
        assert!(!live.runner.online, "no runner holds the lock");
        assert_eq!(live.overdue_since, None);

        // The runner has been away for ten minutes.
        rewind(&path, SHIFT, Utc::now() - chrono::Duration::minutes(10));
        let live = routines.status(SHIFT).await.unwrap();
        assert!(live.overdue_since.unwrap() < now - 8 * 60_000);

        let lock = RunnerLock::acquire(path.parent().unwrap()).unwrap();
        assert!(routines.runner().await.online);
        drop(lock);
        assert!(!routines.runner().await.online);
    });
}

/// The agent: installed with the first routine, kept for the second,
/// removed with the last; Live reports it stopped, missing or outdated,
/// and Repair fixes each.
#[test]
fn the_launch_agent_follows_the_routines() {
    let path = copy_fixture("agent");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let agents = Arc::new(FakeAgents::default());
        let routines = routines_for(&app, &path, agents.clone());
        let dir = path.parent().unwrap();
        assert_eq!(routines.runner().await.agent.state, AgentState::Idle);

        // A second routine: a copy of the brief.
        let mut other = app.db.with(|s| s.load(SHIFT)).unwrap();
        other.id = "brief-2".into();
        other.name = "Brief 2".into();
        app.db.with(|s| s.import(&other)).unwrap();

        let live = routines.publish(SHIFT).await.unwrap();
        assert_eq!(live.runner.agent.state, AgentState::Running);
        assert_eq!(agents.installed(), [LABEL]);
        let plist = agents.read_plist(LABEL).unwrap().unwrap();
        assert!(
            plist.contains(&format!("<string>{CLI}</string>")),
            "{plist}"
        );
        assert!(plist.contains(&format!("<string>{}</string>", dir.display())));
        assert!(plist.contains("<key>KeepAlive</key>"));
        agents.calls();

        routines.publish("brief-2").await.unwrap();
        assert!(agents.calls().is_empty(), "already running: left alone");
        routines.unpublish(SHIFT).await.unwrap();
        assert!(agents.calls().is_empty(), "brief-2 still needs it");

        // Stopped: Live says so, and Repair restarts it.
        agents.crash(LABEL);
        let runner = routines.runner().await;
        assert_eq!(runner.agent.state, AgentState::Stopped);
        assert!(runner.agent.repairable);
        assert!(
            runner.agent.detail.contains("code 1"),
            "{}",
            runner.agent.detail
        );
        let runner = routines.repair().await;
        assert_eq!(runner.agent.state, AgentState::Running);
        assert_eq!(
            agents.calls(),
            [format!("unload {LABEL}"), format!("load {LABEL}")]
        );

        // Missing (someone deleted it and it was unloaded).
        agents.unload(LABEL).unwrap();
        agents.remove_plist(LABEL).unwrap();
        agents.calls();
        assert_eq!(routines.runner().await.agent.state, AgentState::Missing);
        assert_eq!(routines.repair().await.agent.state, AgentState::Running);

        // Outdated: it starts another binary.
        agents.write_plist(LABEL, "<plist>old</plist>").unwrap();
        assert_eq!(routines.runner().await.agent.state, AgentState::Outdated);
        agents.calls();
        assert_eq!(routines.repair().await.agent.state, AgentState::Running);
        assert_eq!(
            agents.calls(),
            [
                format!("unload {LABEL}"),
                format!("write {LABEL}"),
                format!("load {LABEL}")
            ]
        );

        // The last routine goes: so does the agent.
        routines.unpublish("brief-2").await.unwrap();
        assert!(agents.installed().is_empty());
        assert!(agents.loaded().is_empty());
        assert_eq!(routines.runner().await.agent.state, AgentState::Idle);

        // A leftover plist with nothing published: Live offers Repair,
        // which removes it.
        agents.write_plist(LABEL, "<plist/>").unwrap();
        assert_eq!(routines.runner().await.agent.state, AgentState::Leftover);
        routines.repair().await;
        assert!(agents.installed().is_empty());
    });
}

/// No supervision here (another OS, no data folder, turned off): Live
/// says so plainly, and publishing still works.
#[test]
fn unsupported_supervision_is_reported() {
    let path = copy_fixture("unsupported");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let live = app.routines.publish(SHIFT).await.unwrap();
        assert_eq!(live.runner.agent.state, AgentState::Unsupported);
        assert!(!live.runner.agent.repairable);
        assert_eq!(live.runner.agent.detail, "tests");

        let off = Supervisor::off("Runner supervision isn't supported on plan9 yet");
        let status = off.sync(Some(Path::new("/tmp")), true);
        assert_eq!(status.state, AgentState::Unsupported);
        assert!(status.detail.contains("plan9"));

        let agents = Arc::new(FakeAgents::default());
        let memory = Supervisor::new(agents.clone(), Ok(PathBuf::from(CLI)), None);
        let status = memory.sync(None, true);
        assert_eq!(status.state, AgentState::Unsupported);
        assert!(status.detail.contains("data folder"));
        assert!(agents.calls().is_empty());

        // No minicoder-cli to start: said, not thrown.
        let lost = Supervisor::new(
            agents.clone(),
            Err("couldn't find minicoder-cli".into()),
            None,
        );
        let status = lost.sync(Some(path.parent().unwrap()), true);
        assert_eq!(status.state, AgentState::Missing);
        assert!(
            status.detail.contains("couldn't find minicoder-cli"),
            "{}",
            status.detail
        );
    });
}
