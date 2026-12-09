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
use flow_ai::testing::Scripted;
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
    every_minute("github-digest.json")
}

fn every_minute(file: &str) -> Workflow {
    let mut wf = example(file);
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
    scheduled_run_of(app, clock, DIGEST).await
}

async fn scheduled_run_of(app: &AppServices, clock: &Arc<PausedClock>, id: &str) -> String {
    let before = app.db.with(|s| s.queue(Some(id))).unwrap().len();
    clock.jump(chrono::Duration::minutes(1));
    let runner = runner(app, clock.clone());
    runner.admit_due().await.unwrap();
    runner.dispatch().await.unwrap();
    until(|| {
        let q = app.db.with(|s| s.queue(Some(id))).unwrap();
        (q.len() == before + 1 && q[before].state == QueueState::Done)
            .then(|| q[before].run_id.clone())
    })
    .await
}

fn github_connection(app: &AppServices) {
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
        github_connection(&app);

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
                id: None,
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
                id: None,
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

const SUMMARY: &str = "cli-github-digest-summary";

fn with_summary(max_cost: f64) -> Workflow {
    let mut wf = every_minute("github-digest-summary.json");
    let node = wf.nodes.iter_mut().find(|n| n.id == "summary").unwrap();
    node.config["maxCost"] = json!(max_cost);
    wf
}

/// Phase 2: the summary links only to fetched issues; without the model
/// or the budget for it, the list still goes out and says why.
#[test]
fn a_summary_links_only_fetched_issues_and_falls_back_to_the_list() {
    let dir = scratch("github-digest-summary");
    let path = dir.join("minicoder.db");

    let model = Arc::new(
        Scripted::new()
            .text(
                &json!({ "items": [
                    { "number": 12, "reason": "Export loses work; confirm it's a bug and schedule a fix." },
                    { "number": 99, "reason": "An issue that wasn't fetched." },
                ]})
                .to_string(),
            )
            .error(flow_ai::AiError::Protocol("overloaded".into())),
    );
    let run_id = session(async || {
        let github = fake_github().await;
        let ai = Arc::new(flow_ai::Ai::with_provider(model.clone()));
        let app = services_with_ai(&path, Arc::new(Host::default()), &github.base, ai);
        github_connection(&app);

        // Publishing needs a budget, and shows the model and the budget.
        app.db.with(|s| s.import(&with_summary(0.0))).unwrap();
        let refused = app.routines.publish(SUMMARY).await.unwrap_err();
        assert!(refused.contains("set Max cost per run"), "{refused}");
        app.db.with(|s| s.save(&with_summary(0.05))).unwrap();
        let status = app.routines.status(SUMMARY).await.unwrap();
        assert!(status.problems.is_empty(), "{:?}", status.problems);
        let ai_binding = status
            .draft_bindings
            .iter()
            .find(|b| b.node == "summary")
            .unwrap();
        assert_eq!(
            (
                ai_binding.service.as_str(),
                ai_binding.resource.as_str(),
                ai_binding.permission.as_str()
            ),
            ("AI model", "claude-haiku-5-5", "up to $0.05 a run")
        );
        app.routines.publish(SUMMARY).await.unwrap();

        // The picks link to fetched issues; #99 isn't one, so it's dropped.
        let clock = Arc::new(PausedClock::new(Utc::now()));
        let run_id = scheduled_run_of(&app, &clock, SUMMARY).await;
        let digest = shown(&app, &run_id);
        assert!(digest.starts_with("**Needs a decision**"), "{digest}");
        assert!(digest.contains(
            "- [#12 Export closes the app before saving](https://github.com/octo-org/octo-app/issues/12): Export loses work"
        ), "{digest}");
        assert!(!digest.contains("#99"), "{digest}");
        assert!(digest.contains("**3 open issues**"), "{digest}");
        let record = app.db.with(|s| s.load_run(&run_id)).unwrap();
        let out = &record.nodes["summary"].outputs.as_ref().unwrap()["out"];
        assert_eq!(out["summary"]["discarded"], 1);
        assert!(out["cost"].as_f64().unwrap() > 0.0);
        let prompt = model.requests()[0].messages[0].text();
        assert!(
            prompt.contains("Export closes the app before saving"),
            "{prompt}"
        );
        assert!(
            !prompt.contains("Bump deps"),
            "the pull request was left out: {prompt}"
        );

        // The model fails: the list still goes out, saying why.
        let failed = scheduled_run_of(&app, &clock, SUMMARY).await;
        let digest = shown(&app, &failed);
        assert!(
            digest.starts_with("> **Summary skipped.** the model couldn't be reached"),
            "{digest}"
        );
        assert!(digest.contains("[#12](https://github.com/octo-org/octo-app/issues/12)"));

        // A budget too small for the request: nothing is sent.
        app.db.with(|s| s.save(&with_summary(0.000_01))).unwrap();
        app.routines.publish(SUMMARY).await.unwrap();
        let sent = model.requests().len();
        let poor = scheduled_run_of(&app, &clock, SUMMARY).await;
        let digest = shown(&app, &poor);
        assert!(
            digest.contains("over this step's budget of $0.00001 a run"),
            "{digest}"
        );
        assert!(digest.contains("**3 open issues**"), "{digest}");
        assert_eq!(model.requests().len(), sent);

        // A test saved from the summarized run records both outside calls.
        let draft = app.routines.capture_test(&run_id).await.unwrap();
        let saved = app
            .routines
            .save_test(NewCase {
                id: None,
                workflow_id: draft.workflow_id,
                name: "Picks #12".into(),
                trigger_node: draft.trigger_node,
                input: draft.input,
                redact: vec![],
                expectations: draft.expectations,
                source_run_id: Some(run_id.clone()),
                recorded: Some(draft.recorded),
            })
            .await
            .unwrap();
        assert_eq!(saved.recorded_nodes, ["issues", "summary"]);
        run_id
    });

    // No model key and no GitHub: History has the summary, and the test
    // replays it without asking a model.
    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), "http://127.0.0.1:9");
        let history = app.routines.history(SUMMARY).await.unwrap();
        let run = history.iter().find(|r| r.run.id == run_id).unwrap();
        assert!(
            run.shown[0]
                .value
                .as_str()
                .unwrap()
                .starts_with("**Needs a decision**")
        );
        let report = app.routines.run_tests(SUMMARY, None).await.unwrap();
        assert!(report.ok(), "{report:#?}");
    });

    // With GitHub up and no model key, the list goes out and says why.
    session(async || {
        let github = fake_github().await;
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        // This session's vault is new: save the connection's value again.
        let saved = app.db.with(|s| s.list_connections()).unwrap();
        connections::update(
            &app.db,
            &app.vault,
            saved[0].clone(),
            Some("ghp_test_token".into()),
        )
        .unwrap();
        // Later than session 1's clock got to.
        let clock = Arc::new(PausedClock::new(Utc::now() + chrono::Duration::minutes(10)));
        app.db.with(|s| s.save(&with_summary(0.05))).unwrap();
        app.routines.publish(SUMMARY).await.unwrap();
        let run = scheduled_run_of(&app, &clock, SUMMARY).await;
        let digest = shown(&app, &run);
        assert!(
            digest.starts_with("> **Summary skipped.** the model isn't available"),
            "{digest}"
        );
        assert!(digest.contains("**3 open issues**"), "{digest}");
    });
    let _ = std::fs::remove_dir_all(&dir);
}

const CHANGES: &str = "cli-github-digest-changes";

/// A repository whose issues change from day to day: the open list, and
/// what a single-issue read says about each number.
#[derive(Default)]
struct Day {
    open: Vec<(u64, &'static str)>,
    closed: Vec<u64>,
    fail: bool,
}

struct FakeRepo {
    base: String,
    day: Arc<Mutex<Day>>,
    paths: Arc<Mutex<Vec<String>>>,
}

async fn fake_repo() -> FakeRepo {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let day = Arc::new(Mutex::new(Day::default()));
    let paths = Arc::new(Mutex::new(Vec::new()));
    let (today, log) = (day.clone(), paths.clone());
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
            let (status, body) = {
                let d = today.lock().unwrap();
                let repo = path
                    .strip_prefix("/repos/")
                    .and_then(|p| p.split("/issues").next())
                    .unwrap_or("")
                    .to_string();
                let one = |n: u64, title: &str, state: &str| {
                    json!({
                        "id": 9000 + n,
                        "number": n,
                        "title": title,
                        "state": state,
                        "state_reason": if state == "closed" { json!("completed") } else { Value::Null },
                        "labels": [],
                        "html_url": format!("https://github.com/{repo}/issues/{n}"),
                        "repository_url": format!("https://api.github.com/repos/{repo}"),
                    })
                };
                if path.contains("/issues?") {
                    if d.fail {
                        ("502 Bad Gateway", json!({ "message": "Server Error" }))
                    } else {
                        let list: Vec<Value> =
                            d.open.iter().map(|(n, t)| one(*n, t, "open")).collect();
                        ("200 OK", json!(list))
                    }
                } else {
                    let n: u64 = path.rsplit('/').next().unwrap_or("0").parse().unwrap_or(0);
                    if let Some((_, t)) = d.open.iter().find(|(m, _)| *m == n) {
                        ("200 OK", one(n, t, "open"))
                    } else if d.closed.contains(&n) {
                        ("200 OK", one(n, "Crash on empty repo", "closed"))
                    } else {
                        ("404 Not Found", json!({ "message": "Not Found" }))
                    }
                }
            };
            let body = body.to_string();
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    FakeRepo { base, day, paths }
}

fn baseline_version(app: &AppServices) -> Option<i64> {
    app.db
        .with(|s| s.baseline(CHANGES, "issues"))
        .unwrap()
        .map(|b| b.version)
}

/// Phase 3: the plan's Monday–Wednesday case, then identical data, a
/// reopened issue and a new repository. Preview compares without moving
/// the baseline; the summary being skipped (no model key) doesn't stop
/// a complete list from counting as a successful digest.
#[test]
fn changes_since_the_last_digest_follow_the_baseline() {
    let dir = scratch("github-digest-changes");
    let path = dir.join("minicoder.db");
    session(async || {
        let github = fake_repo().await;
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        github_connection(&app);
        app.db
            .with(|s| s.import(&every_minute("github-digest-changes.json")))
            .unwrap();
        app.routines.publish(CHANGES).await.unwrap();
        let clock = Arc::new(PausedClock::new(Utc::now()));
        let set = |open: Vec<(u64, &'static str)>, closed: Vec<u64>, fail: bool| {
            *github.day.lock().unwrap() = Day { open, closed, fail };
        };

        // Monday: #10 and #11 are open; the first digest sets the baseline,
        // with the summary skipped.
        set(
            vec![(11, "Dark theme"), (10, "Crash on empty repo")],
            vec![],
            false,
        );
        let monday = scheduled_run_of(&app, &clock, CHANGES).await;
        let digest = shown(&app, &monday);
        assert!(digest.starts_with("> **Summary skipped.**"), "{digest}");
        assert!(
            digest.contains("> **First digest.** These 2 open issues are the baseline"),
            "{digest}"
        );
        assert_eq!(baseline_version(&app), Some(1));

        // Preview of the draft compares but leaves the baseline alone.
        let draft = app.db.with(|s| s.load(CHANGES)).unwrap();
        let request = RunRequest::new(draft, json!({})).with_options(flow_engine::RunOptions {
            trigger: Some("morning".into()),
            ..Default::default()
        });
        let preview = app
            .runtime
            .start(request, Arc::new(|_| {}))
            .unwrap()
            .wait()
            .await
            .unwrap();
        let text = flow_runtime::shown(&preview)[0]
            .value
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            text.contains("**Since the last digest:** no changes; 2 still open."),
            "{text}"
        );
        assert_eq!(baseline_version(&app), Some(1));

        // Tuesday: the fetch fails. Nothing is compared and the baseline stays.
        set(vec![], vec![], true);
        let tuesday = scheduled_run_of(&app, &clock, CHANGES).await;
        let digest = shown(&app, &tuesday);
        assert!(
            digest.contains("> **Changes not compared:** the fetch was incomplete. The last digest's baseline is kept."),
            "{digest}"
        );
        assert_eq!(baseline_version(&app), Some(1));

        // Wednesday: #12 is new, #10 is gone from the list and GitHub says
        // it's closed, #11 is still open.
        set(
            vec![(12, "Export loses work"), (11, "Dark theme")],
            vec![10],
            false,
        );
        github.paths.lock().unwrap().clear();
        let wednesday = scheduled_run_of(&app, &clock, CHANGES).await;
        let digest = shown(&app, &wednesday);
        assert!(
            digest.contains("**Since the last digest:** 1 new · 1 closed · 1 still open"),
            "{digest}"
        );
        assert!(
            digest.contains(
                "- New: [#12](https://github.com/octo-org/octo-app/issues/12) Export loses work\n"
            ),
            "{digest}"
        );
        assert!(digest.contains("- Closed: [#10](https://github.com/octo-org/octo-app/issues/10) Crash on empty repo (closed)\n"), "{digest}");
        assert!(!digest.contains("New: [#11]"), "{digest}");
        // #10 was confirmed one by one before it was called closed.
        assert!(
            github
                .paths
                .lock()
                .unwrap()
                .iter()
                .any(|p| p == "/repos/octo-org/octo-app/issues/10"),
            "{:?}",
            github.paths.lock().unwrap()
        );
        assert_eq!(baseline_version(&app), Some(2));
        let out = &app.db.with(|s| s.load_run(&wednesday)).unwrap().nodes["issues"];
        let changes = &out.outputs.as_ref().unwrap()["out"]["changes"];
        assert_eq!(changes["stillOpen"], 1);

        // Thursday: the same data reports no changes.
        let thursday = scheduled_run_of(&app, &clock, CHANGES).await;
        let digest = shown(&app, &thursday);
        assert!(
            digest.contains("**Since the last digest:** no changes; 2 still open."),
            "{digest}"
        );
        assert_eq!(baseline_version(&app), Some(3));

        // Friday: #10 is open again: reopened, not new.
        set(
            vec![
                (12, "Export loses work"),
                (11, "Dark theme"),
                (10, "Crash on empty repo"),
            ],
            vec![],
            false,
        );
        let friday = scheduled_run_of(&app, &clock, CHANGES).await;
        let digest = shown(&app, &friday);
        assert!(
            digest.contains("**Since the last digest:** 1 reopened · 2 still open"),
            "{digest}"
        );
        assert!(digest.contains("- Reopened: [#10]"), "{digest}");

        // An issue missing from the list that GitHub no longer has is
        // reported as gone, not closed.
        set(
            vec![(12, "Export loses work"), (11, "Dark theme")],
            vec![],
            false,
        );
        let later = scheduled_run_of(&app, &clock, CHANGES).await;
        let digest = shown(&app, &later);
        assert!(digest.contains("1 gone · 2 still open"), "{digest}");
        assert!(digest.contains("- No longer here: [#10]"), "{digest}");

        // A new repository starts a fresh baseline.
        let mut moved = every_minute("github-digest-changes.json");
        moved
            .nodes
            .iter_mut()
            .find(|n| n.id == "issues")
            .unwrap()
            .config["repository"] = json!("octo-org/other");
        app.db.with(|s| s.save(&moved)).unwrap();
        app.routines.publish(CHANGES).await.unwrap();
        set(vec![(1, "Hello")], vec![], false);
        let other = scheduled_run_of(&app, &clock, CHANGES).await;
        let digest = shown(&app, &other);
        assert!(
            digest.contains("> **New baseline:** the repository changed from octo-org/octo-app, so this open issue starts a fresh comparison."),
            "{digest}"
        );
        let stored = app
            .db
            .with(|s| s.baseline(CHANGES, "issues"))
            .unwrap()
            .unwrap();
        assert_eq!(stored.baseline["repository"], "octo-org/other");
        assert_eq!(stored.run_id, other);
    });
    let _ = std::fs::remove_dir_all(&dir);
}
