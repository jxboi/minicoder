//! A stand-in for Notion's API, for the Notion tests: one workspace with
//! two databases, of which the integration can see only the shared ones.
//! Answers `GET /v1/users/me`, `POST /v1/search` and `POST
//! /v1/data_sources/{id}/query`, and records each request's path.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const TOKEN: &str = "ntn_test_integration_token";
pub const WORKSPACE: &str = "6b1c5e7a-2d4f-4b8e-9c1a-7e3f5d2b9a10";
pub const FEEDBACK: &str = "2f1e9c4a-0b7d-4c1e-9a55-3d2b8e6f7a10";
pub const ROADMAP: &str = "7c3d1b2a-4e5f-4a6b-8c7d-9e0f1a2b3c4d";

#[derive(Default)]
pub struct State {
    /// Data sources shared with the integration.
    pub shared: BTreeSet<String>,
    /// Paths asked for, in order.
    pub paths: Vec<String>,
    /// Query bodies, in order.
    pub queries: Vec<Value>,
}

/// A stand-in for Notion.
#[derive(Clone)]
pub struct FakeNotion {
    /// The API base, `http://127.0.0.1:<port>/v1`.
    pub api: String,
    pub state: Arc<Mutex<State>>,
}

fn ago(minutes: i64) -> String {
    (Utc::now() - chrono::Duration::minutes(minutes))
        .format("%Y-%m-%dT%H:%M:%S.000Z")
        .to_string()
}

pub fn page(id: &str, source: &str, title: &str, status: &str, minutes_ago: i64) -> Value {
    json!({
        "object": "page",
        "id": id,
        "url": format!("https://www.notion.so/{}", id.replace('-', "")),
        "last_edited_time": ago(minutes_ago),
        "parent": { "type": "data_source_id", "data_source_id": source },
        "properties": {
            "Name": { "id": "title", "type": "title", "title": if title.is_empty() { json!([]) } else { json!([{ "type": "text", "plain_text": title }]) } },
            "Status": { "id": "st", "type": "status", "status": { "name": status } },
            "Area": { "id": "ar", "type": "select", "select": { "name": "Billing" } },
            "Votes": { "id": "vo", "type": "number", "number": 3 },
        },
    })
}

fn pages(source: &str) -> Vec<Value> {
    if source == FEEDBACK {
        vec![
            page(
                "a1111111-0000-4000-8000-000000000001",
                FEEDBACK,
                "Checkout fails on Safari",
                "Urgent",
                20,
            ),
            page(
                "a1111111-0000-4000-8000-000000000002",
                FEEDBACK,
                "",
                "New",
                45,
            ),
            page(
                "a1111111-0000-4000-8000-000000000003",
                FEEDBACK,
                "Export to CSV",
                "Planned",
                120,
            ),
            // Older than a day: outside the window.
            page(
                "a1111111-0000-4000-8000-000000000004",
                FEEDBACK,
                "Old request",
                "Done",
                60 * 30,
            ),
        ]
    } else {
        vec![page(
            "b2222222-0000-4000-8000-000000000001",
            ROADMAP,
            "Q1 launch",
            "Planned",
            10,
        )]
    }
}

fn reply(status: u16, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

impl FakeNotion {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = FakeNotion {
            api: format!("http://{}/v1", listener.local_addr().unwrap()),
            state: Arc::new(Mutex::new(State {
                shared: BTreeSet::from([FEEDBACK.to_string()]),
                ..State::default()
            })),
        };
        let state = fake.state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let state = state.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = vec![0; 8192];
                    loop {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf);
                        if let Some(end) = text.find("\r\n\r\n") {
                            let len = text[..end]
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if buf.len() >= end + 4 + len {
                                break;
                            }
                        }
                    }
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                    let response = answer(&state, head, body);
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        fake
    }

    pub fn unshare(&self, source: &str) {
        self.state.lock().unwrap().shared.remove(source);
    }

    pub fn share(&self, source: &str) {
        self.state.lock().unwrap().shared.insert(source.to_string());
    }
}

fn answer(state: &Mutex<State>, head: &str, body: &str) -> String {
    let line = head.lines().next().unwrap_or_default();
    let mut parts = line.split_whitespace();
    let (method, path) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let lower = head.to_ascii_lowercase();
    state.lock().unwrap().paths.push(format!("{method} {path}"));
    if !lower.contains("notion-version: 2025-09-03") {
        return reply(400, &json!({ "object": "error", "code": "missing_version", "message": "Notion-Version header failed validation" }).to_string());
    }
    if !lower.contains(&format!("authorization: bearer {TOKEN}")) {
        return reply(401, &json!({ "object": "error", "status": 401, "code": "unauthorized", "message": "API token is invalid." }).to_string());
    }
    let error404 = || {
        reply(404, &json!({ "object": "error", "status": 404, "code": "object_not_found",
            "message": "Could not find data_source. Make sure the relevant pages and databases are shared with your integration." }).to_string())
    };
    match (method, path) {
        ("GET", "/v1/users/me") => reply(
            200,
            &json!({ "object": "user", "id": "bot-minicoder", "type": "bot", "name": "MiniCoder",
                     "bot": { "owner": { "type": "workspace", "workspace": true }, "workspace_name": "Acme", "workspace_id": WORKSPACE } })
            .to_string(),
        ),
        ("POST", "/v1/search") => {
            let shared = state.lock().unwrap().shared.clone();
            let results: Vec<Value> = [(FEEDBACK, "Customer Feedback"), (ROADMAP, "Roadmap")]
                .into_iter()
                .filter(|(id, _)| shared.contains(*id))
                .map(|(id, name)| json!({ "object": "data_source", "id": id, "title": [{ "plain_text": name }] }))
                .collect();
            reply(200, &json!({ "object": "list", "results": results, "has_more": false, "next_cursor": null }).to_string())
        }
        ("POST", p) if p.starts_with("/v1/data_sources/") && p.ends_with("/query") => {
            let id = p.trim_start_matches("/v1/data_sources/").trim_end_matches("/query");
            if !state.lock().unwrap().shared.contains(id) {
                return error404();
            }
            let b: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            state.lock().unwrap().queries.push(b.clone());
            let since = b["filter"]["last_edited_time"]["on_or_after"].as_str().unwrap_or_default().to_string();
            let mut rows: Vec<Value> = pages(id)
                .into_iter()
                .filter(|p| p["last_edited_time"].as_str().unwrap_or_default() >= since.as_str())
                .collect();
            rows.sort_by(|a, b| b["last_edited_time"].as_str().cmp(&a["last_edited_time"].as_str()));
            // Two rows a page, so a read follows the cursor.
            let start: usize = b["start_cursor"].as_str().and_then(|c| c.strip_prefix("at-")).and_then(|n| n.parse().ok()).unwrap_or(0);
            let end = (start + 2).min(rows.len());
            let more = end < rows.len();
            reply(
                200,
                &json!({ "object": "list", "results": rows[start.min(end)..end], "has_more": more,
                         "next_cursor": if more { json!(format!("at-{end}")) } else { Value::Null } })
                .to_string(),
            )
        }
        _ => error404(),
    }
}
