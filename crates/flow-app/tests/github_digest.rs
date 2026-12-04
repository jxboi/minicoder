//! Phase 1 of docs/GITHUB-ISSUES-DIGEST-PLAN.md: a published routine reads
//! one repository's open issues on schedule.
//!
//! Against a local stand-in for the GitHub API: publishing shows the
//! connection, repository and read permission and binds them to the
//! revision; the runner reads every page of that repository (pull
//! requests left out) with the editor's hub nowhere in sight; an input
//! naming another repository changes nothing; a failed page marks the
//! fetch incomplete and says why. After a restart the run is in History,
//! and the test saved from it replays the recorded issues with GitHub
//! unreachable.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use common::*;
use flow_app::AppServices;
use flow_app::cases::NewCase;
use flow_app::connections::{self, NewConnection};
use flow_app::routines::{self, Runner, RunnerOptions};
use flow_core::run::{RunStatus, RunTrigger};
use flow_core::{ConnectionKind, Workflow};
use flow_runtime::RunRequest;
use flow_store::routines::QueueState;
use flow_trigger::testing::PausedClock;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DIGEST: &str = "cli-github-digest";

/// A stand-in for the GitHub API: two pages of `octo-org/octo-app`'s
/// issues (one of them a pull request); page 2 answers 502 while `fail`
/// is set. Records each request's path.
struct FakeGithub {
    base: String,
    paths: Arc<Mutex<Vec<String>>>,
    fail: Arc<AtomicBool>,
}

fn issue(n: u64, title: &str, labels: &[&str]) -> Value {
    json!({
        "id": 9000 + n,
        "number": n,
        "title": title,
        "state": "open",
        "labels": labels.iter().map(|l| json!({ "name": l })).collect::<Vec<_>>(),
        "html_url": format!("https://github.com/octo-org/octo-app/issues/{n}"),
    })
}

async fn fake_github() -> FakeGithub {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let paths = Arc::new(Mutex::new(Vec::new()));
    let fail = Arc::new(AtomicBool::new(false));
    let (log, failing) = (paths.clone(), fail.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = request.split(' ').nth(1).unwrap_or("").to_string();
            log.lock().unwrap().push(path.clone());
            let (status, link, body) = if path.ends_with("page=1") {
                let mut pr = issue(13, "Bump deps", &[]);
                pr["pull_request"] = json!({ "url": "x" });
                (
                    "200 OK",
                    "link: <https://api.github.com/repositories/77/issues?page=2>; rel=\"next\"\r\n",
                    json!([
                        issue(12, "Export closes the app before saving", &["bug"]),
                        pr,
                        issue(11, "Dark theme for Settings", &["enhancement"]),
                    ]),
                )
            } else if failing.load(Ordering::SeqCst) {
                ("502 Bad Gateway", "", json!({ "message": "Server Error" }))
            } else {
                ("200 OK", "", json!([issue(10, "Crash on empty repo", &[])]))
            };
            let body = body.to_string();
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{link}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    FakeGithub { base, paths, fail }
}

fn digest() -> Workflow {
    let mut wf = example("github-digest.json");
    // Due every minute, so the paused clock reaches it quickly.
    let clock = wf.nodes.iter_mut().find(|n| n.id == "morning").unwrap();
    clock.config["cron"] = json!("* * * * *");
    wf
}

fn runner(app: &AppServices, clock: Arc<PausedClock>) -> Runner {
    Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            clock,
            ..RunnerOptions::default()
        },
    )
}

/// The runner admits the next due time and dispatches it; returns the
/// finished run's id.
async fn scheduled_run(app: &AppServices, clock: &Arc<PausedClock>) -> String {
    let before = app.db.with(|s| s.queue(Some(DIGEST))).unwrap().len();
    clock.jump(chrono::Duration::minutes(1));
    let runner = runner(app, clock.clone());
    runner.admit_due().await.unwrap();
    runner.dispatch().await.unwrap();
    until(|| {
        let q = app.db.with(|s| s.queue(Some(DIGEST))).unwrap();
        (q.len() == before + 1 && q[before].state == QueueState::Done)
            .then(|| q[before].run_id.clone())
    })
    .await
}

fn shown(app: &AppServices, run_id: &str) -> String {
    let record = app.db.with(|s| s.load_run(run_id)).unwrap();
    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
    flow_runtime::shown(&record)[0]
        .value
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_published_digest_reads_one_repository_and_replays_offline() {
    let dir = scratch("github-digest");
    let path = dir.join("minicoder.db");

    // Session 1: publish, run on schedule, save the run as a test.
    let (run_id, paths) = session(async || {
        let github = fake_github().await;
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        let engine = app.runtime.engine().clone();
        app.db.with(|s| s.import(&digest())).unwrap();

        // Without the connection, publishing says so.
        let status = app.routines.status(DIGEST).await.unwrap();
        assert!(
            status
                .problems
                .iter()
                .any(|p| p.contains("there's no connection named `github`")),
            "{:?}",
            status.problems
        );
        connections::create(
            &app.db,
            &app.vault,
            NewConnection {
                name: "github".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["127.0.0.1".into()],
            },
            "ghp_test_token",
        )
        .unwrap();

        // Before publishing: what it will read, with what, and how.
        let status = app.routines.status(DIGEST).await.unwrap();
        assert!(status.problems.is_empty(), "{:?}", status.problems);
        let binding = &status.draft_bindings[0];
        assert_eq!(
            (
                binding.service.as_str(),
                binding.connection.as_str(),
                binding.resource.as_str(),
                binding.permission.as_str()
            ),
            ("GitHub", "github", "octo-org/octo-app", "read")
        );

        // A repository taken from the run's input can't be published.
        let mut templated = digest();
        let read = templated
            .nodes
            .iter_mut()
            .find(|n| n.id == "issues")
            .unwrap();
        read.config["repository"] = json!("{{ input.repository }}");
        app.db.with(|s| s.save(&templated)).unwrap();
        let refused = routines::publish(&app.db, &engine, DIGEST)
            .await
            .unwrap_err();
        assert!(refused.contains("can't be a template"), "{refused}");

        app.db.with(|s| s.save(&digest())).unwrap();
        app.routines.publish(DIGEST).await.unwrap();
        let status = app.routines.status(DIGEST).await.unwrap();
        let revision = status.revision.unwrap();
        assert_eq!(revision.bindings, status.draft_bindings);

        // The runner reads both pages; the pull request is left out.
        let clock = Arc::new(PausedClock::new(Utc::now()));
        let run_id = scheduled_run(&app, &clock).await;
        let list = shown(&app, &run_id);
        assert!(
            list.starts_with("**3 open issues** in [octo-org/octo-app]"),
            "{list}"
        );
        assert!(list.contains(
            "- [#12](https://github.com/octo-org/octo-app/issues/12) Export closes the app before saving · `bug`"
        ));
        assert!(list.contains("[#10]"), "{list}");
        assert!(!list.contains("Bump deps"), "{list}");
        let record = app.db.with(|s| s.load_run(&run_id)).unwrap();
        assert!(matches!(record.trigger, Some(RunTrigger { ref node, .. }) if node == "morning"));

        // An input naming another repository is ignored: the revision's
        // binding decides what's read.
        let revision_wf = app.db.with(|s| s.revision(&revision.id)).unwrap().workflow;
        let request = RunRequest::new(
            revision_wf,
            json!({ "repository": "evil/other", "repo": "evil/other", "owner": "evil" }),
        )
        .with_options(flow_engine::RunOptions {
            trigger: Some("morning".into()),
            ..Default::default()
        });
        let started = app.runtime.start(request, Arc::new(|_| {})).unwrap();
        let redirected = started.wait().await.unwrap();
        assert_eq!(redirected.status, RunStatus::Succeeded);
        assert!(
            flow_runtime::shown(&redirected)[0]
                .value
                .as_str()
                .unwrap()
                .contains("octo-org/octo-app")
        );

        // A page that fails: the list so far, marked incomplete, and why.
        github.fail.store(true, Ordering::SeqCst);
        let failed = scheduled_run(&app, &clock).await;
        let partial = shown(&app, &failed);
        assert!(
            partial.starts_with(
                "> **Incomplete fetch.** Page 2 failed: GitHub answered 502 Bad Gateway: Server Error"
            ),
            "{partial}"
        );
        let out = &app.db.with(|s| s.load_run(&failed)).unwrap().nodes["issues"];
        let out = &out.outputs.as_ref().unwrap()["out"];
        assert_eq!(out["complete"], false);
        assert_eq!(out["count"], 2);
        github.fail.store(false, Ordering::SeqCst);

        // Save the complete run as a test: its issues are recorded.
        let draft = app.routines.capture_test(&run_id).await.unwrap();
        assert_eq!(draft.recorded["issues"]["out"]["count"], 3);
        let saved = app
            .routines
            .save_test(NewCase {
                workflow_id: draft.workflow_id,
                name: "Three open issues".into(),
                trigger_node: draft.trigger_node,
                input: draft.input,
                redact: vec![],
                expectations: draft.expectations,
                source_run_id: Some(run_id.clone()),
                recorded: Some(draft.recorded),
            })
            .await
            .unwrap();
        assert_eq!(saved.recorded_nodes, ["issues"]);
        let paths = github.paths.lock().unwrap().clone();
        (run_id, paths)
    });

    // Every request read the bound repository, page by page.
    assert!(!paths.is_empty());
    for p in &paths {
        assert!(
            p.starts_with("/repos/octo-org/octo-app/issues?state=open&per_page=100&page="),
            "{p}"
        );
    }

    // Session 2: GitHub is unreachable. History still has the run, and the
    // saved test replays its recording.
    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), "http://127.0.0.1:9");
        let history = app.routines.history(DIGEST).await.unwrap();
        let run = history.iter().find(|r| r.run.id == run_id).unwrap();
        assert!(
            run.shown[0]
                .value
                .as_str()
                .unwrap()
                .contains("[#12](https://github.com/octo-org/octo-app/issues/12)")
        );
        let before = app.db.with(|s| s.list_runs(DIGEST)).unwrap().len();
        let report = tokio::time::timeout(
            Duration::from_secs(20),
            app.routines.run_tests(DIGEST, None),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(report.ok(), "{report:#?}");
        assert_eq!(report.passed, 1);
        // Test runs leave History alone.
        assert_eq!(app.db.with(|s| s.list_runs(DIGEST)).unwrap().len(), before);

        // A case without a recording refuses to read the network.
        let draft = app.routines.capture_test(&run_id).await.unwrap();
        app.routines
            .save_test(NewCase {
                workflow_id: draft.workflow_id,
                name: "No recording".into(),
                trigger_node: draft.trigger_node,
                input: draft.input,
                redact: vec![],
                expectations: draft.expectations,
                source_run_id: None,
                recorded: None,
            })
            .await
            .unwrap();
        let report = app.routines.run_tests(DIGEST, None).await.unwrap();
        let bare = report
            .cases
            .iter()
            .find(|c| c.name == "No recording")
            .unwrap();
        assert!(!bare.passed);
        assert!(
            bare.error.as_deref().unwrap().contains("has no recording"),
            "{bare:?}"
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}
