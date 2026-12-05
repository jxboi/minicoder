//! A stand-in for Notion's API, for the Notion tests: one workspace with
//! two databases, of which the integration can see only the shared ones.
//! Answers `GET /v1/users/me`, `POST /v1/search`, `GET
//! /v1/data_sources/{id}` and `POST /v1/data_sources/{id}/query`, and
//! records each request's path. Pages keep their state, so a test can
//! edit, add, archive and rename between runs (Phase 2), and later result
//! pages can be made to hang, as if the runner stopped mid-read.

use std::collections::{BTreeMap, BTreeSet};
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
    /// Pages by data source, properties keyed by property id.
    pub pages: BTreeMap<String, Vec<Value>>,
    /// Each data source's properties: (id, name, type).
    pub schema: BTreeMap<String, Vec<(String, String, String)>>,
    /// Result pages after the first never answer while set.
    pub hang_later_pages: bool,
    /// Requests waiting on a page that never answers.
    pub hung: usize,
}

/// A stand-in for Notion.
#[derive(Clone)]
pub struct FakeNotion {
    /// The API base, `http://127.0.0.1:<port>/v1`.
    pub api: String,
    pub state: Arc<Mutex<State>>,
}

pub fn ago(minutes: i64) -> String {
    (Utc::now() - chrono::Duration::minutes(minutes))
        .format("%Y-%m-%dT%H:%M:%S.000Z")
        .to_string()
}

/// A page's id from its number, as the stand-in numbers them.
pub fn page_id(n: u32) -> String {
    format!("a1111111-0000-4000-8000-{n:012}")
}

pub fn page(id: &str, source: &str, title: &str, status: &str, minutes_ago: i64) -> Value {
    json!({
        "object": "page",
        "id": id,
        "url": format!("https://www.notion.so/{}", id.replace('-', "")),
        "last_edited_time": ago(minutes_ago),
        "archived": false,
        "in_trash": false,
        "parent": { "type": "data_source_id", "data_source_id": source },
        "properties": {
            "title": { "id": "title", "type": "title", "title": if title.is_empty() { json!([]) } else { json!([{ "type": "text", "plain_text": title }]) } },
            "st": { "id": "st", "type": "status", "status": { "name": status } },
            "ar": { "id": "ar", "type": "select", "select": { "name": "Billing" } },
            "vo": { "id": "vo", "type": "number", "number": 3 },
        },
    })
}

fn schema() -> Vec<(String, String, String)> {
    [
        ("title", "Name", "title"),
        ("st", "Status", "status"),
        ("ar", "Area", "select"),
        ("vo", "Votes", "number"),
        ("du", "Due", "date"),
    ]
    .into_iter()
    .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
    .collect()
}

/// A stored page as Notion sends it: properties keyed by their names.
fn wire(page: &Value, schema: &[(String, String, String)]) -> Value {
    let mut p = page.clone();
    let props: serde_json::Map<String, Value> = page["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, v)| {
            let name = schema
                .iter()
                .find(|(pid, _, _)| pid == id)
                .map_or(id.clone(), |(_, n, _)| n.clone());
            (name, v.clone())
        })
        .collect();
    p["properties"] = Value::Object(props);
    p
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
                pages: [FEEDBACK, ROADMAP]
                    .into_iter()
                    .map(|s| (s.to_string(), pages(s)))
                    .collect(),
                schema: [FEEDBACK, ROADMAP]
                    .into_iter()
                    .map(|s| (s.to_string(), schema()))
                    .collect(),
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
                    if hangs(&state, head, body) {
                        std::future::pending::<()>().await;
                    }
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

    fn with_page<T>(&self, id: &str, f: impl FnOnce(&mut Value) -> T) -> T {
        let mut st = self.state.lock().unwrap();
        let page = st
            .pages
            .values_mut()
            .flatten()
            .find(|p| p["id"] == id)
            .expect("no such page");
        f(page)
    }

    /// Sets a page's status, edited `minutes_ago`.
    pub fn edit_status(&self, id: &str, status: &str, minutes_ago: i64) {
        self.with_page(id, |p| {
            p["properties"]["st"]["status"] = json!({ "name": status });
            p["last_edited_time"] = json!(ago(minutes_ago));
        });
    }

    /// Sets a page's Due date (`YYYY-MM-DD`), edited `minutes_ago`.
    pub fn edit_due(&self, id: &str, day: &str, minutes_ago: i64) {
        self.with_page(id, |p| {
            p["properties"]["du"] =
                json!({ "id": "du", "type": "date", "date": { "start": day, "end": null } });
            p["last_edited_time"] = json!(ago(minutes_ago));
        });
    }

    /// Sets a page's title, edited `minutes_ago`: text a page holds.
    pub fn edit_title(&self, id: &str, title: &str, minutes_ago: i64) {
        self.with_page(id, |p| {
            p["properties"]["title"]["title"] = json!([{ "type": "text", "plain_text": title }]);
            p["last_edited_time"] = json!(ago(minutes_ago));
        });
    }

    /// Edits only a page's body: its edit time moves, no property does.
    pub fn edit_body(&self, id: &str, minutes_ago: i64) {
        self.with_page(id, |p| p["last_edited_time"] = json!(ago(minutes_ago)));
    }

    /// Archives a page: Notion's query leaves it out from now on.
    pub fn archive(&self, id: &str) {
        self.with_page(id, |p| {
            p["archived"] = json!(true);
            p["last_edited_time"] = json!(ago(0));
        });
    }

    pub fn add(&self, source: &str, page: Value) {
        self.state
            .lock()
            .unwrap()
            .pages
            .entry(source.to_string())
            .or_default()
            .push(page);
    }

    /// Renames a property of a data source; pages keep their values.
    pub fn rename(&self, source: &str, id: &str, name: &str) {
        let mut st = self.state.lock().unwrap();
        for p in st.schema.get_mut(source).unwrap() {
            if p.0 == id {
                p.1 = name.to_string();
            }
        }
    }

    /// Query requests so far.
    pub fn query_count(&self) -> usize {
        self.state.lock().unwrap().queries.len()
    }
}

/// Whether this request is a later result page that never answers.
fn hangs(state: &Mutex<State>, head: &str, body: &str) -> bool {
    let mut st = state.lock().unwrap();
    if st.hang_later_pages && head.contains("/query") && body.contains("start_cursor") {
        st.hung += 1;
        return true;
    }
    false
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
        ("GET", p) if p.starts_with("/v1/data_sources/") && !p.ends_with("/query") => {
            let id = p.trim_start_matches("/v1/data_sources/");
            let st = state.lock().unwrap();
            if !st.shared.contains(id) {
                drop(st);
                return error404();
            }
            let properties: serde_json::Map<String, Value> = st.schema[id]
                .iter()
                .map(|(pid, name, ty)| (name.clone(), json!({ "id": pid, "name": name, "type": ty, ty.clone(): {} })))
                .collect();
            reply(200, &json!({ "object": "data_source", "id": id, "properties": properties }).to_string())
        }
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
            let st = state.lock().unwrap();
            let schema = st.schema[id].clone();
            // Notion's query leaves out archived and trashed pages.
            let mut rows: Vec<Value> = st.pages[id]
                .iter()
                .filter(|p| p["archived"] != true && p["in_trash"] != true)
                .filter(|p| p["last_edited_time"].as_str().unwrap_or_default() >= since.as_str())
                .map(|p| wire(p, &schema))
                .collect();
            drop(st);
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
