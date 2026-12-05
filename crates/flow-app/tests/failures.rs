//! Phase 2 of docs/ROUTINE-INBOX-PLAN.md: a published routine's runs that
//! fail because GitHub refuses its connection show in **Inbox** as one item
//! per routine and connection, counted once per run across restarts, and
//! the item closes when a later run uses the connection successfully.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use common::*;
use flow_app::AppServices;
use flow_app::connections::{self, NewConnection};
use flow_app::routines::{self, Runner, RunnerOptions};
use flow_core::run::RunStatus;
use flow_core::{ConnectionKind, Workflow};
use flow_store::routines::QueueState;
use flow_trigger::testing::PausedClock;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const APP: &str = "octo-org/octo-app";
const DOCS: &str = "octo-org/octo-docs";
const APP_DIGEST: &str = "failing-app-digest";
const DOCS_DIGEST: &str = "failing-docs-digest";

/// A stand-in GitHub that answers only the tokens it accepts, with one
/// open issue in every repository.
#[derive(Clone, Default)]
struct FakeGitHub {
    base: String,
    accepted: Arc<Mutex<BTreeSet<String>>>,
}

impl FakeGitHub {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = FakeGitHub {
            base: format!("http://{}", listener.local_addr().unwrap()),
            ..FakeGitHub::default()
        };
        let served = fake.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                while !String::from_utf8_lossy(&buf).contains("\r\n\r\n") {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                let token = head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("authorization")
                        .then(|| v.trim().trim_start_matches("Bearer ").to_string())
                });
                let ok = token.is_some_and(|t| served.accepted.lock().unwrap().contains(&t));
                let (status, reply) = if ok {
                    let repo = path
                        .trim_start_matches("/repos/")
                        .splitn(3, '/')
                        .take(2)
                        .collect::<Vec<_>>()
                        .join("/");
                    let issue = json!({
                        "id": 9001, "number": 1, "title": "It broke",
                        "body": "", "state": "open", "labels": [],
                        "html_url": format!("https://github.com/{repo}/issues/1"),
                        "repository_url": format!("https://api.github.com/repos/{repo}"),
                    });
                    ("200 OK", json!([issue]))
                } else {
                    ("401 Unauthorized", json!({ "message": "Bad credentials" }))
                };
                let reply = reply.to_string();
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        fake
    }

    fn accept(&self, token: &str) {
        self.accepted.lock().unwrap().insert(token.into());
    }
}

/// The labels example cut down to its schedule and GitHub step, reading
/// `repo` with `connection`, due every minute.
fn digest_for(id: &str, name: &str, repo: &str, connection: &str) -> Workflow {
    let mut wf = example("github-digest-labels.json");
    wf.id = id.into();
    wf.name = name.into();
    wf.nodes.retain(|n| n.id == "morning" || n.id == "issues");
    wf.edges
        .retain(|e| e.source == "morning" && e.target == "issues");
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "issues" => {
                n.config["repository"] = json!(repo);
                n.config["connection"] = json!(connection);
            }
            _ => {}
        }
    }
    wf
}

/// The keychain outlives each process; the tests' doesn't. Puts back the
/// values saved so far, by connection name.
fn restore_keychain(app: &AppServices, keychain: &Mutex<BTreeMap<String, String>>) {
    let saved = keychain.lock().unwrap();
    for c in app.db.with(|s| s.list_connections()).unwrap() {
        if let Some(v) = saved.get(&c.name) {
            app.vault.0.set_secret(&c.id, v).unwrap();
        }
    }
}

/// One scheduled run of each published digest, by the runner alone.
async fn run_both(app: &AppServices, clock: &Arc<PausedClock>) {
    clock.jump(chrono::Duration::minutes(1));
    let runner = Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            clock: clock.clone(),
            ..RunnerOptions::default()
        },
    );
    runner.admit_due().await.unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        runner.dispatch().await.unwrap();
        let done = [APP_DIGEST, DOCS_DIGEST].iter().all(|wf| {
            let q = app.db.with(|s| s.queue(Some(wf))).unwrap();
            !q.is_empty() && q.iter().all(|i| i.state == QueueState::Done)
        });
        if done {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the digests didn't finish"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[test]
fn refused_connections_group_in_inbox_and_close_when_repaired() {
    let dir = scratch("failures");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let github = rt.block_on(FakeGitHub::start());
    // Both tokens have expired: GitHub accepts neither.
    let keychain = Mutex::new(BTreeMap::from([
        ("github".to_string(), "ghp_expired_app".to_string()),
        ("github_docs".to_string(), "ghp_expired_docs".to_string()),
    ]));
    let clock = Arc::new(PausedClock::new(Utc::now()));

    // The desktop is closed: the runner runs both digests twice.
    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        for name in ["github", "github_docs"] {
            let value = keychain.lock().unwrap()[name].clone();
            connections::create(
                &app.db,
                &app.vault,
                NewConnection {
                    name: name.into(),
                    kind: ConnectionKind::Bearer,
                    header: None,
                    host_allowlist: vec!["127.0.0.1".into()],
                },
                &value,
            )
            .unwrap();
        }
        for wf in [
            digest_for(APP_DIGEST, "App issues", APP, "github"),
            digest_for(DOCS_DIGEST, "Docs issues", DOCS, "github_docs"),
        ] {
            app.db.with(|s| s.import(&wf)).unwrap();
            app.routines.publish(&wf.id).await.unwrap();
        }
        run_both(&app, &clock).await;
        run_both(&app, &clock).await;
    });

    // The runner restarts and runs them a third time.
    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        restore_keychain(&app, &keychain);
        run_both(&app, &clock).await;
    });

    // The desktop opens: one item per routine and connection.
    let app_connection = session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        restore_keychain(&app, &keychain);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(
            (page.failures.len(), page.items.len(), page.total),
            (2, 0, 2)
        );
        let app_group = page
            .failures
            .iter()
            .find(|g| g.workflow_id == APP_DIGEST)
            .unwrap();
        assert_eq!(
            (
                app_group.routine.as_str(),
                app_group.reason.as_str(),
                app_group.connection.as_deref(),
                app_group.occurrences,
            ),
            ("App issues", "reauthorize", Some("github"), 3)
        );
        assert!(app_group.first_at < app_group.latest_at);

        // The three failed runs are in History, the latest one linked.
        let history = app.routines.history(APP_DIGEST).await.unwrap();
        assert_eq!(history.len(), 3);
        assert!(history.iter().all(|r| r.run.status == RunStatus::Failed));
        assert_eq!(history[0].run.id, app_group.latest_run);
        let error = history[0].run.error.clone().unwrap_or_default();
        assert!(error.contains("Settings → Connections"), "{error}");

        // Its author sets a new token in Settings → Connections.
        let connection = app
            .db
            .with(|s| s.connection_by_name("github"))
            .unwrap()
            .unwrap();
        connections::update(
            &app.db,
            &app.vault,
            connection.clone(),
            Some("ghp_fresh_app".into()),
        )
        .unwrap();
        keychain
            .lock()
            .unwrap()
            .insert("github".into(), "ghp_fresh_app".into());
        github.accept("ghp_fresh_app");
        connection.id
    });

    // The runner's next runs: the app digest works again, the docs one
    // still fails.
    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        restore_keychain(&app, &keychain);
        run_both(&app, &clock).await;
    });

    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!((page.failures.len(), page.total), (1, 1));
        let docs = &page.failures[0];
        assert_eq!(
            (docs.workflow_id.as_str(), docs.occurrences),
            (DOCS_DIGEST, 4)
        );

        let closed = app.db.with(|s| s.failure_groups(APP_DIGEST)).unwrap();
        assert_eq!(closed.len(), 1);
        assert_eq!(
            (
                closed[0].closed_by.as_deref(),
                closed[0].connection_id.as_str()
            ),
            (Some("recovered"), app_connection.as_str())
        );
        let history = app.routines.history(APP_DIGEST).await.unwrap();
        let statuses: Vec<RunStatus> = history.iter().map(|r| r.run.status).collect();
        assert_eq!(
            statuses,
            [
                RunStatus::Succeeded,
                RunStatus::Failed,
                RunStatus::Failed,
                RunStatus::Failed
            ]
        );

        // Unpublishing the docs digest retires its item.
        app.routines.unpublish(DOCS_DIGEST).await.unwrap();
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!((page.failures.len(), page.total), (0, 0));
    });
    drop(rt);
}
