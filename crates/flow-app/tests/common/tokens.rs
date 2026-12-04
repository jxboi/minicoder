//! A stand-in GitHub that checks tokens, and the runner, for the Inbox
//! tests (failures and alerts).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use flow_app::AppServices;
use flow_app::routines::{self, Runner, RunnerOptions};
use flow_store::routines::QueueState;
use flow_trigger::testing::PausedClock;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A stand-in GitHub that answers only the tokens it accepts, with one
/// open issue in every repository.
#[derive(Clone, Default)]
pub struct TokenGitHub {
    pub base: String,
    accepted: Arc<Mutex<BTreeSet<String>>>,
}

impl TokenGitHub {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = TokenGitHub {
            base: format!("http://{}", listener.local_addr().unwrap()),
            ..TokenGitHub::default()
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

    pub fn accept(&self, token: &str) {
        self.accepted.lock().unwrap().insert(token.into());
    }
}

/// The keychain outlives each process; the tests' doesn't. Puts back the
/// values saved so far, by connection name.
pub fn restore_keychain(app: &AppServices, keychain: &Mutex<BTreeMap<String, String>>) {
    let saved = keychain.lock().unwrap();
    for c in app.db.with(|s| s.list_connections()).unwrap() {
        if let Some(v) = saved.get(&c.name) {
            app.vault.0.set_secret(&c.id, v).unwrap();
        }
    }
}

/// One scheduled run of each of `workflows`, by the runner alone.
pub async fn run_due(app: &AppServices, clock: &Arc<PausedClock>, workflows: &[&str]) {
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
        let done = workflows.iter().all(|wf| {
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
