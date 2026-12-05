//! A local GitHub repository for issue workflow tests.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const REPO: &str = "octo-org/octo-app";

/// One issue on the fake GitHub.
#[derive(Clone)]
struct Issue {
    title: &'static str,
    body: &'static str,
    labels: Vec<String>,
    open: bool,
}

/// A repository that serves its issues and takes label writes, recording
/// each write.
pub struct FakeRepo {
    pub base: String,
    issues: Arc<Mutex<BTreeMap<u64, Issue>>>,
    writes: Arc<Mutex<Vec<(String, Value)>>>,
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

pub async fn fake_repo() -> FakeRepo {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let issues: Arc<Mutex<BTreeMap<u64, Issue>>> = Arc::default();
    let writes: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let (repo_issues, log) = (issues.clone(), writes.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let (method, path, body) = read_request(&mut socket).await;
            let (status, reply) = {
                let mut all = repo_issues.lock().unwrap();
                let one = |n: u64, i: &Issue| {
                    json!({
                        "id": 9000 + n,
                        "number": n,
                        "title": i.title,
                        "body": i.body,
                        "state": if i.open { "open" } else { "closed" },
                        "labels": i.labels.iter().map(|l| json!({ "name": l })).collect::<Vec<_>>(),
                        "html_url": format!("https://github.com/{REPO}/issues/{n}"),
                        "repository_url": format!("https://api.github.com/repos/{REPO}"),
                    })
                };
                let number = |p: &str| -> u64 {
                    p.split("/issues/")
                        .nth(1)
                        .and_then(|rest| rest.split('/').next())
                        .and_then(|n| n.parse().ok())
                        .unwrap_or(0)
                };
                if method == "GET" && path.starts_with(&format!("/repos/{REPO}/issues?")) {
                    let list: Vec<Value> = all
                        .iter()
                        .filter(|(_, i)| i.open)
                        .rev()
                        .map(|(n, i)| one(*n, i))
                        .collect();
                    ("200 OK", json!(list))
                } else if method == "POST" && path.ends_with("/labels") {
                    log.lock().unwrap().push((path.clone(), body.clone()));
                    let n = number(&path);
                    match all.get_mut(&n) {
                        Some(i) => {
                            for l in body["labels"].as_array().into_iter().flatten() {
                                let l = l.as_str().unwrap().to_string();
                                if !i.labels.contains(&l) {
                                    i.labels.push(l);
                                }
                            }
                            let names: Vec<Value> =
                                i.labels.iter().map(|l| json!({ "name": l })).collect();
                            ("200 OK", json!(names))
                        }
                        None => ("404 Not Found", json!({ "message": "Not Found" })),
                    }
                } else {
                    let n = number(&path);
                    match all.get(&n) {
                        Some(i) => ("200 OK", one(n, i)),
                        None => ("404 Not Found", json!({ "message": "Not Found" })),
                    }
                }
            };
            let reply = reply.to_string();
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    FakeRepo {
        base,
        issues,
        writes,
    }
}

impl FakeRepo {
    pub fn put(&self, n: u64, title: &'static str, body: &'static str, labels: &[&str]) {
        self.issues.lock().unwrap().insert(
            n,
            Issue {
                title,
                body,
                labels: labels.iter().map(|l| l.to_string()).collect(),
                open: true,
            },
        );
    }

    #[allow(dead_code)]
    pub fn add_label(&self, n: u64, label: &str) {
        self.issues
            .lock()
            .unwrap()
            .get_mut(&n)
            .unwrap()
            .labels
            .push(label.into());
    }

    pub fn labels_of(&self, n: u64) -> Vec<String> {
        self.issues.lock().unwrap()[&n].labels.clone()
    }

    pub fn writes(&self) -> Vec<(String, Value)> {
        self.writes.lock().unwrap().clone()
    }
}
