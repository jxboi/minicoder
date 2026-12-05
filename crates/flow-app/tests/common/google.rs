//! A stand-in for Google sign-in and the Gmail API, for the Gmail tests: a
//! mailbox whose messages carry labels that can be added and removed, a
//! history that can expire, message lists and history pages (two at a
//! time, so every test follows pages), and the ways Gmail misbehaves
//! (refused tokens, throttling). It enforces the scopes: with
//! `gmail.metadata`, a message's text is a 403.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use flow_app::AppServices;
use flow_nodes::oauth::Google;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const ACCOUNT: &str = "sam@example.com";
pub const SUPPORT: &str = "Label_7";
pub const BILLING: &str = "Label_9";

const METADATA: &str = "https://www.googleapis.com/auth/gmail.metadata";
const READONLY: &str = "https://www.googleapis.com/auth/gmail.readonly";

/// Entries a list or history page holds.
const PAGE: usize = 2;

/// A message in the stand-in mailbox.
#[derive(Clone, Debug)]
pub struct Message {
    pub id: String,
    pub thread: String,
    pub labels: BTreeSet<String>,
    pub subject: String,
    pub from: String,
    pub received_ms: i64,
    pub text: String,
}

#[derive(Default)]
pub struct State {
    /// Code → the scopes the sign-in asked for.
    codes: BTreeMap<String, String>,
    /// Refresh token → (still good, scopes).
    refresh: BTreeMap<String, (bool, String)>,
    /// Access token → scopes.
    access: BTreeMap<String, String>,
    issued: usize,
    pub refreshes: usize,
    /// Each Gmail API request as `METHOD target`, to check nothing writes.
    pub requests: Vec<String>,
    pub messages: BTreeMap<String, Message>,
    /// History: (id, record).
    history: Vec<(u64, Value)>,
    pub history_id: u64,
    /// History ids below this have expired.
    oldest_history: u64,
    /// The next this-many requests are throttled.
    pub throttle: usize,
    /// Client secrets token requests carried.
    pub secrets_seen: Vec<String>,
}

/// A stand-in for Google sign-in and Gmail.
#[derive(Clone)]
pub struct FakeGoogle {
    pub base: String,
    pub state: Arc<Mutex<State>>,
}

fn reply(status: &str, body: &str, extra: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn params(text: &str) -> BTreeMap<String, String> {
    url::Url::parse(&format!("http://x/?{text}"))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

fn error(status: &str, code: u16, message: &str) -> String {
    reply(
        status,
        &json!({ "error": { "code": code, "message": message } }).to_string(),
        "",
    )
}

impl Message {
    pub fn new(id: &str, thread: &str, subject: &str, from: &str, minutes_ago: i64) -> Self {
        Self {
            id: id.into(),
            thread: thread.into(),
            labels: BTreeSet::from(["UNREAD".to_string()]),
            subject: subject.into(),
            from: from.into(),
            received_ms: (Utc::now() - chrono::Duration::minutes(minutes_ago)).timestamp_millis(),
            text: String::new(),
        }
    }

    fn resource(&self, full: bool) -> Value {
        let mut payload = json!({
            "mimeType": "multipart/alternative",
            "headers": [
                { "name": "From", "value": format!("{} <{}@acme.test>", self.from, self.from.to_lowercase()) },
                { "name": "Subject", "value": self.subject },
                { "name": "Date", "value": "Fri, 5 Dec 2026 09:00:00 +0000" },
            ],
        });
        if full {
            let quoted = format!("{}\n\nOn Mon, Sam wrote:\n> an earlier message", self.text);
            payload["parts"] = json!([
                { "mimeType": "text/plain", "body": { "data": base64url(quoted.as_bytes()) } },
                { "mimeType": "application/pdf", "filename": "invoice.pdf", "body": { "attachmentId": "att-1" } },
            ]);
        }
        json!({
            "id": self.id,
            "threadId": self.thread,
            "labelIds": self.labels,
            "internalDate": self.received_ms.to_string(),
            "historyId": "1",
            "payload": payload,
        })
    }

    fn summary(&self) -> Value {
        json!({ "id": self.id, "threadId": self.thread, "labelIds": self.labels })
    }
}

fn base64url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

impl FakeGoogle {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = FakeGoogle {
            base: format!("http://{}", listener.local_addr().unwrap()),
            state: Arc::new(Mutex::new(State {
                history_id: 100,
                ..State::default()
            })),
        };
        let served = fake.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let served = served.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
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
                    let response = served.answer(&text);
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        fake
    }

    pub fn google(&self) -> Google {
        Google::local(&self.base)
    }

    fn answer(&self, request: &str) -> String {
        let (head, body) = request.split_once("\r\n\r\n").unwrap_or((request, ""));
        let target = head.split(' ').nth(1).unwrap_or("/").to_string();
        let method = head.split(' ').next().unwrap_or_default().to_string();
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let mut st = self.state.lock().unwrap();
        if path == "/auth" {
            // The user signs in and consents: back to the app with a code.
            let p = params(query);
            assert_eq!(p["code_challenge_method"], "S256");
            assert_eq!(p["access_type"], "offline");
            assert!(p["redirect_uri"].starts_with("http://127.0.0.1:"));
            for scope in p["scope"].split_whitespace() {
                assert!(
                    scope == METADATA || scope == READONLY,
                    "MiniCoder asked Google for {scope}"
                );
            }
            let code = format!("code-{}", st.codes.len());
            st.codes.insert(code.clone(), p["scope"].clone());
            let location = format!("{}?code={code}&state={}", p["redirect_uri"], p["state"]);
            return reply("302 Found", "", &format!("location: {location}\r\n"));
        }
        if path == "/token" {
            let p = params(body);
            if let Some(secret) = p.get("client_secret") {
                st.secrets_seen.push(secret.clone());
            }
            let scope = match p["grant_type"].as_str() {
                "authorization_code" => {
                    assert!(p["code_verifier"].len() >= 43);
                    st.codes.remove(&p["code"])
                }
                "refresh_token" => {
                    st.refreshes += 1;
                    match st.refresh.get(&p["refresh_token"]) {
                        Some((true, scope)) => Some(scope.clone()),
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some(scope) = scope else {
                return reply(
                    "400 Bad Request",
                    &json!({ "error": "invalid_grant", "error_description": "Token has been expired or revoked." }).to_string(),
                    "",
                );
            };
            st.issued += 1;
            let (rt, at) = (format!("g-rt-{}", st.issued), format!("g-at-{}", st.issued));
            st.refresh.insert(rt.clone(), (true, scope.clone()));
            st.access.insert(at.clone(), scope.clone());
            // Google leaves the refresh token out of refresh answers.
            let mut answer = json!({ "access_token": at, "expires_in": 3599, "scope": scope, "token_type": "Bearer" });
            if p["grant_type"] == "authorization_code" {
                answer["refresh_token"] = json!(rt);
            }
            return reply("200 OK", &answer.to_string(), "");
        }
        let token = head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("authorization")
                .then(|| v.trim().trim_start_matches("Bearer ").to_string())
        });
        let Some(scope) = token.and_then(|t| st.access.get(&t).cloned()) else {
            return error(
                "401 Unauthorized",
                401,
                "Request had invalid authentication credentials.",
            );
        };
        st.requests.push(format!("{method} {target}"));
        if method != "GET" {
            return error("405 Method Not Allowed", 405, "read only");
        }
        if st.throttle > 0 {
            st.throttle -= 1;
            return reply(
                "429 Too Many Requests",
                &json!({ "error": { "code": 429, "message": "Too many concurrent requests for user." } }).to_string(),
                "retry-after: 1\r\n",
            );
        }
        let Some(rest) = path.strip_prefix("/gmail/v1/users/me/") else {
            return error("404 Not Found", 404, "Not Found");
        };
        let p = params(query);
        let body = match rest {
            "profile" => {
                json!({ "emailAddress": ACCOUNT, "historyId": st.history_id.to_string(), "messagesTotal": st.messages.len() })
            }
            "labels" => json!({ "labels": [
                { "id": "INBOX", "name": "INBOX", "type": "system" },
                { "id": "SPAM", "name": "SPAM", "type": "system" },
                { "id": "UNREAD", "name": "UNREAD", "type": "system" },
                { "id": SUPPORT, "name": "Customer Support", "type": "user" },
                { "id": BILLING, "name": "Billing", "type": "user" },
            ] }),
            l if l.starts_with("labels/") => {
                let id = &l["labels/".len()..];
                let total = st
                    .messages
                    .values()
                    .filter(|m| m.labels.contains(id))
                    .count();
                json!({ "id": id, "messagesTotal": total, "messagesUnread": total })
            }
            "messages" => {
                assert!(!p.contains_key("q"), "gmail.metadata can't search");
                let label = p.get("labelIds").cloned().unwrap_or_default();
                let mut list: Vec<&Message> = st
                    .messages
                    .values()
                    .filter(|m| m.labels.contains(&label))
                    .collect();
                list.sort_by_key(|m| std::cmp::Reverse(m.received_ms));
                let start: usize = p.get("pageToken").and_then(|t| t.parse().ok()).unwrap_or(0);
                let page: Vec<Value> = list
                    .iter()
                    .skip(start)
                    .take(PAGE)
                    .map(|m| json!({ "id": m.id, "threadId": m.thread }))
                    .collect();
                let mut v = json!({ "messages": page, "resultSizeEstimate": list.len() });
                if start + PAGE < list.len() {
                    v["nextPageToken"] = json!((start + PAGE).to_string());
                }
                v
            }
            m if m.starts_with("messages/") => {
                let id = &m["messages/".len()..];
                let full = p.get("format").map(String::as_str) == Some("full");
                if full && !scope.split_whitespace().any(|s| s == READONLY) {
                    return error(
                        "403 Forbidden",
                        403,
                        "Metadata scope doesn't allow format FULL",
                    );
                }
                match st.messages.get(id) {
                    Some(m) => m.resource(full),
                    None => return error("404 Not Found", 404, "Requested entity was not found."),
                }
            }
            "history" => {
                let start: u64 = p
                    .get("startHistoryId")
                    .and_then(|t| t.parse().ok())
                    .unwrap_or(0);
                if start < st.oldest_history {
                    return error("404 Not Found", 404, "Requested entity was not found.");
                }
                let records: Vec<Value> = st
                    .history
                    .iter()
                    .filter(|(id, _)| *id > start)
                    .map(|(_, r)| r.clone())
                    .collect();
                let skip: usize = p.get("pageToken").and_then(|t| t.parse().ok()).unwrap_or(0);
                let page: Vec<Value> = records.iter().skip(skip).take(PAGE).cloned().collect();
                let mut v = json!({ "history": page, "historyId": st.history_id.to_string() });
                if skip + PAGE < records.len() {
                    v["nextPageToken"] = json!((skip + PAGE).to_string());
                }
                v
            }
            _ => return error("404 Not Found", 404, "Not Found"),
        };
        reply("200 OK", &body.to_string(), "")
    }

    fn record(st: &mut State, record: Value) {
        st.history_id += 1;
        let id = st.history_id;
        let mut record = record;
        record["id"] = json!(id.to_string());
        st.history.push((id, record));
    }

    /// Puts `m` in the mailbox with `labels`, without history (the mailbox
    /// as it was before any sync).
    pub fn seed(&self, mut m: Message, labels: &[&str], text: &str) {
        let mut st = self.state.lock().unwrap();
        m.labels.extend(labels.iter().map(|l| l.to_string()));
        m.text = text.into();
        st.messages.insert(m.id.clone(), m);
    }

    /// A message arrives with `labels`.
    pub fn deliver(&self, mut m: Message, labels: &[&str], text: &str) {
        let mut st = self.state.lock().unwrap();
        m.labels.extend(labels.iter().map(|l| l.to_string()));
        m.text = text.into();
        let summary = m.summary();
        st.messages.insert(m.id.clone(), m);
        Self::record(
            &mut st,
            json!({ "messagesAdded": [{ "message": summary }] }),
        );
    }

    /// The user takes `label` off a message.
    pub fn remove_label(&self, id: &str, label: &str) {
        let mut st = self.state.lock().unwrap();
        let m = st.messages.get_mut(id).unwrap();
        m.labels.remove(label);
        let summary = m.summary();
        Self::record(
            &mut st,
            json!({ "labelsRemoved": [{ "message": summary, "labelIds": [label] }] }),
        );
    }

    /// The user reads a message (its UNREAD label goes), which matters to
    /// no label sync.
    pub fn mark_read(&self, id: &str) {
        let mut st = self.state.lock().unwrap();
        let m = st.messages.get_mut(id).unwrap();
        m.labels.remove("UNREAD");
        let summary = m.summary();
        Self::record(
            &mut st,
            json!({ "labelsRemoved": [{ "message": summary, "labelIds": ["UNREAD"] }] }),
        );
    }

    /// The user deletes a message for good.
    pub fn delete(&self, id: &str) {
        let mut st = self.state.lock().unwrap();
        let m = st.messages.remove(id).unwrap();
        Self::record(
            &mut st,
            json!({ "messagesDeleted": [{ "message": { "id": m.id, "threadId": m.thread } }] }),
        );
    }

    /// Every history id handed out so far expires.
    pub fn expire_history(&self) {
        let mut st = self.state.lock().unwrap();
        st.oldest_history = st.history_id + 1;
    }

    /// The user removes MiniCoder's access in their Google account.
    pub fn revoke(&self) {
        let mut st = self.state.lock().unwrap();
        st.refresh.values_mut().for_each(|v| v.0 = false);
        st.access.clear();
    }
}

/// What a browser does with the sign-in URL: follows Google's redirect
/// back to the app's loopback port.
pub async fn browse(url: &str) -> String {
    reqwest::get(url).await.unwrap().text().await.unwrap()
}

/// Connects Gmail as [`ACCOUNT`]; the connection is named `gmail`. With
/// `read_text` it asks for `gmail.readonly`.
pub async fn connect_gmail(app: &AppServices, read_text: bool) {
    let sign_in = app
        .mail
        .start_gmail(
            Some("client-1.apps.googleusercontent.com".into()),
            Some("desktop-secret".into()),
            None,
            read_text,
        )
        .unwrap();
    browse(&sign_in.url).await;
    app.mail.wait(&sign_in.id).await.unwrap();
}
