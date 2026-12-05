//! Phase 1 of docs/ROUTINE-INBOX-PLAN.md: **Inbox** lists the pending
//! label suggestions of every routine, and deciding one there goes through
//! the same decision service as **Live**, so a decision or an expiry in
//! one view stops a stale action in the other.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use common::*;
use flow_ai::testing::Scripted;
use flow_app::AppServices;
use flow_app::connections::{self, NewConnection};
use flow_app::labels::{Decision, InboxLabel};
use flow_app::routines::{self, Runner, RunnerOptions};
use flow_core::{ConnectionKind, Workflow};
use flow_store::routines::QueueState;
use flow_trigger::testing::PausedClock;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const APP: &str = "octo-org/octo-app";
const DOCS: &str = "octo-org/octo-docs";
const APP_DIGEST: &str = "inbox-app-digest";
const DOCS_DIGEST: &str = "inbox-docs-digest";

/// Each issue's labels, by repository and number.
type Issues = Arc<Mutex<BTreeMap<(String, u64), Vec<String>>>>;

/// Issues by repository and number, on a stand-in GitHub that records
/// every label write.
#[derive(Clone, Default)]
struct FakeGitHub {
    base: String,
    issues: Issues,
    writes: Arc<Mutex<Vec<String>>>,
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> (String, String, Value) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = socket.read(&mut chunk).await.unwrap_or(0);
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).into_owned();
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text[..end]
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if buf.len() >= end + 4 + length || n == 0 {
                let mut parts = text.split(' ');
                let method = parts.next().unwrap_or("").to_string();
                let path = parts.next().unwrap_or("").to_string();
                let body = serde_json::from_str(&text[end + 4..]).unwrap_or(Value::Null);
                return (method, path, body);
            }
        }
        if n == 0 {
            return (String::new(), String::new(), Value::Null);
        }
    }
}

/// GitHub's id for an issue: distinct across the two repositories.
fn issue_id(repo: &str, n: u64) -> u64 {
    if repo == APP { 9000 + n } else { 7000 + n }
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
                let (method, path, body) = read_request(&mut socket).await;
                let (status, reply) = served.answer(&method, &path, &body);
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

    fn answer(&self, method: &str, path: &str, body: &Value) -> (&'static str, Value) {
        // /repos/{owner}/{name}/issues[/{n}[/labels]]
        let mut parts = path.trim_start_matches("/repos/").splitn(3, '/');
        let repo = format!(
            "{}/{}",
            parts.next().unwrap_or(""),
            parts.next().unwrap_or("")
        );
        let rest = parts.next().unwrap_or("");
        let one = |n: u64, labels: &[String]| {
            json!({
                "id": issue_id(&repo, n),
                "number": n,
                "title": format!("Issue {n} in {repo}"),
                "body": "It stopped working after the update.",
                "state": "open",
                "labels": labels.iter().map(|l| json!({ "name": l })).collect::<Vec<_>>(),
                "html_url": format!("https://github.com/{repo}/issues/{n}"),
                "repository_url": format!("https://api.github.com/repos/{repo}"),
            })
        };
        let number = rest
            .strip_prefix("issues/")
            .and_then(|r| r.split('/').next())
            .and_then(|n| n.parse::<u64>().ok());
        let mut all = self.issues.lock().unwrap();
        match number {
            None => {
                let list: Vec<Value> = all
                    .iter()
                    .filter(|((r, _), _)| *r == repo)
                    .rev()
                    .map(|((_, n), l)| one(*n, l))
                    .collect();
                ("200 OK", json!(list))
            }
            Some(n) => match all.get_mut(&(repo.clone(), n)) {
                None => ("404 Not Found", json!({ "message": "Not Found" })),
                Some(labels) if method == "POST" => {
                    self.writes.lock().unwrap().push(format!("{repo}#{n}"));
                    for l in body["labels"].as_array().into_iter().flatten() {
                        let l = l.as_str().unwrap().to_string();
                        if !labels.contains(&l) {
                            labels.push(l);
                        }
                    }
                    let names: Vec<Value> = labels.iter().map(|l| json!({ "name": l })).collect();
                    ("200 OK", json!(names))
                }
                Some(labels) => {
                    let labels = labels.clone();
                    ("200 OK", one(n, &labels))
                }
            },
        }
    }

    fn put(&self, repo: &str, n: u64) {
        self.issues
            .lock()
            .unwrap()
            .insert((repo.to_string(), n), Vec::new());
    }

    fn labels_of(&self, repo: &str, n: u64) -> Vec<String> {
        self.issues.lock().unwrap()[&(repo.to_string(), n)].clone()
    }

    fn writes(&self) -> Vec<String> {
        self.writes.lock().unwrap().clone()
    }
}

/// The labels example for `repo`, without the summary step, due every
/// minute.
fn digest_for(id: &str, name: &str, repo: &str) -> Workflow {
    let mut wf = example("github-digest-labels.json");
    wf.id = id.into();
    wf.name = name.into();
    wf.nodes.retain(|n| n.id != "summary");
    for e in &mut wf.edges {
        if e.target == "summary" {
            e.target = "labels".into();
        }
    }
    wf.edges.retain(|e| e.source != "summary");
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "issues" | "labels" => n.config["repository"] = json!(repo),
            _ => {}
        }
    }
    wf
}

/// One scheduled run of each published digest, by the runner alone (the
/// desktop isn't involved).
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

fn find<'a>(items: &'a [InboxLabel], repo: &str, n: i64) -> &'a InboxLabel {
    items
        .iter()
        .find(|i| i.proposal.repository == repo && i.proposal.number == n)
        .unwrap_or_else(|| panic!("no suggestion for {repo}#{n}"))
}

#[test]
fn inbox_decides_every_routines_suggestions_through_one_service() {
    let dir = scratch("inbox");
    let path = dir.join("minicoder.db");
    // Both runs get the same answer; each keeps the issues it fetched.
    let answer = json!({ "proposals": [
        { "number": 12, "label": "bug", "reason": "Export stopped working." },
        { "number": 13, "label": "bug", "reason": "Search stopped working." },
        { "number": 7, "label": "documentation", "reason": "The guide skips a step." },
        { "number": 8, "label": "documentation", "reason": "A link is broken." },
    ]})
    .to_string();
    let model = Arc::new(Scripted::new().text(&answer).text(&answer));
    let ai = Arc::new(flow_ai::Ai::with_provider(model));
    // GitHub outlives both sessions: it gets a runtime of its own.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let github = rt.block_on(FakeGitHub::start());
    for (repo, n) in [(APP, 12), (APP, 13), (DOCS, 7), (DOCS, 8)] {
        github.put(repo, n);
    }

    // The desktop is closed: the runner runs both digests.
    session(async || {
        let app = services_with_ai(&path, Arc::new(Host::default()), &github.base, ai.clone());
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
        for wf in [
            digest_for(APP_DIGEST, "App issues", APP),
            digest_for(DOCS_DIGEST, "Docs issues", DOCS),
        ] {
            app.db.with(|s| s.import(&wf)).unwrap();
            app.routines.publish(&wf.id).await.unwrap();
        }
        run_both(&app, &Arc::new(PausedClock::new(Utc::now()))).await;
    });

    // The desktop opens again.
    session(async || {
        let app = services_with_ai(&path, Arc::new(Host::default()), &github.base, ai.clone());
        // The keychain outlives the process; these tests' doesn't.
        for c in app.db.with(|s| s.list_connections()).unwrap() {
            app.vault.0.set_secret(&c.id, "ghp_test_token").unwrap();
        }

        // Every routine's suggestions, paged in a stable order, with the
        // count across all pages.
        let first = app.routines.inbox(None, Some(3)).await.unwrap();
        assert_eq!((first.items.len(), first.total), (3, 4));
        let rest = app
            .routines
            .inbox(first.next.as_deref(), Some(3))
            .await
            .unwrap();
        assert_eq!((rest.items.len(), rest.total, rest.next), (1, 4, None));
        let all: Vec<InboxLabel> = first.items.into_iter().chain(rest.items).collect();
        let again = app.routines.inbox(None, Some(10)).await.unwrap();
        assert_eq!(
            again
                .items
                .iter()
                .map(|i| &i.proposal.id)
                .collect::<Vec<_>>(),
            all.iter().map(|i| &i.proposal.id).collect::<Vec<_>>(),
            "the order is stable"
        );
        let export = find(&all, APP, 12);
        assert_eq!(
            (
                export.routine.as_str(),
                export.proposal.label.as_str(),
                export.proposal.reason.as_str(),
                export.proposal.url.as_str(),
            ),
            (
                "App issues",
                "bug",
                "Export stopped working.",
                "https://github.com/octo-org/octo-app/issues/12"
            )
        );
        assert_eq!(find(&all, DOCS, 7).routine, "Docs issues");
        let (export, search, guide, link) = (
            export.proposal.clone(),
            find(&all, APP, 13).proposal.clone(),
            find(&all, DOCS, 7).proposal.clone(),
            find(&all, DOCS, 8).proposal.clone(),
        );

        // Approve one, skip the other, from Inbox.
        let approved = app.routines.decide_label(&export.id, true).await.unwrap();
        assert_eq!(approved.state, "applied", "{:?}", approved.outcome);
        let skipped = app.routines.decide_label(&guide.id, false).await.unwrap();
        assert_eq!(skipped.state, "skipped");
        assert_eq!(github.writes(), [format!("{APP}#12")]);
        assert_eq!(github.labels_of(APP, 12), ["bug"]);
        assert!(github.labels_of(DOCS, 7).is_empty());

        // Skipped in Live, then approved from a stale Inbox row: the
        // proposal stays skipped and GitHub isn't written to.
        let live = app.routines.label_proposals(APP_DIGEST).await.unwrap();
        let in_live = live.iter().find(|p| p.id == search.id).unwrap();
        assert_eq!(in_live.state, "pending");
        app.routines.decide_label(&search.id, false).await.unwrap();
        let stale = app.routines.decide_label(&search.id, true).await.unwrap();
        assert_eq!(stale.state, "skipped");
        assert_eq!(github.writes().len(), 1);

        // A day later the last one has expired: Inbox neither lists nor
        // counts it, and Live can't approve it.
        let later = app
            .routines
            .labels()
            .clone()
            .with_clock(Arc::new(|| flow_nodes::now_ms() + 25 * 3_600_000));
        let after = later.inbox(None, 25).await.unwrap();
        assert_eq!((after.items.len(), after.total), (0, 0));
        let refused = later.decide(&link.id, Decision::Approve).await.unwrap_err();
        assert!(refused.contains("expired"), "{refused}");
        assert_eq!(github.writes().len(), 1);

        // History shows each outcome on the run that suggested it.
        for (wf, expected) in [
            (APP_DIGEST, [(12, "applied"), (13, "skipped")]),
            (DOCS_DIGEST, [(7, "skipped"), (8, "expired")]),
        ] {
            let history = app.routines.history(wf).await.unwrap();
            let states: Vec<(i64, &str)> = history[0]
                .labels
                .iter()
                .map(|p| (p.number, p.state.as_str()))
                .collect();
            assert_eq!(states, expected, "{wf}");
        }
    });
    drop(rt);
}
