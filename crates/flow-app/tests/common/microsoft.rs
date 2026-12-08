//! A stand-in for Microsoft sign-in and Graph, for the Outlook tests: a
//! mailbox whose folders can receive and lose mail, message lists, delta
//! queries (paged two at a time, with sync points that can expire), and
//! the ways Graph misbehaves (refused tokens, throttling, a page that never
//! answers).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use flow_app::AppServices;
use flow_app::routines::{self, Runner, RunnerOptions};
use flow_nodes::oauth::Microsoft;
use flow_store::routines::QueueState;
use flow_trigger::testing::PausedClock;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const ACCOUNT: &str = "sam@contoso.com";
pub const INBOX: &str = "AAMkInbox";
pub const SUPPORT: &str = "AAMkSupport";
pub const BILLING: &str = "AAMkBilling";

/// Messages a delta page holds.
const DELTA_PAGE: usize = 2;

#[derive(Default)]
pub struct State {
    /// Code → the permissions the sign-in asked for.
    codes: BTreeMap<String, String>,
    /// Refresh token → still good.
    refresh: BTreeMap<String, bool>,
    /// Refresh token → the permissions it carries.
    refresh_scope: BTreeMap<String, String>,
    access: BTreeSet<String>,
    /// Access token → the permissions it carries.
    access_scope: BTreeMap<String, String>,
    /// Message id → its text, for Mail.Read.
    pub texts: BTreeMap<String, String>,
    issued: usize,
    pub refreshes: usize,
    pub graph_paths: Vec<String>,
    /// Each Graph request as `METHOD target`, to check nothing writes.
    pub graph_requests: Vec<String>,
    /// Folder → its messages.
    pub mailbox: BTreeMap<String, Vec<Value>>,
    /// Each change: (sequence, folder, message id).
    changes: Vec<(u64, String, String)>,
    seq: u64,
    /// Delta tokens below this have expired.
    oldest_token: u64,
    /// Paged delta reads in progress: skip token → (items left, token).
    pending: BTreeMap<String, (Vec<Value>, u64)>,
    /// Delta pages after the first never answer while set.
    pub hang_later_pages: bool,
    /// Delta requests waiting on a page that never answers.
    pub hung: usize,
    /// The next this-many delta requests are throttled.
    pub throttle: usize,
    /// Every message Graph accepted to send (`/reply` or `/sendMail`), as
    /// `(path, request body)`.
    pub sent: Vec<(String, Value)>,
    /// Sent Items: what accepted sends put there.
    pub sent_items: Vec<Value>,
    /// The next this-many sends are throttled (`429`, `Retry-After: 1`).
    pub throttle_sends: usize,
}

/// A stand-in for Microsoft sign-in and Graph.
#[derive(Clone)]
pub struct FakeMicrosoft {
    pub base: String,
    pub state: Arc<Mutex<State>>,
}

pub fn message(id: &str, conversation: &str, subject: &str, from: &str, minutes_ago: i64) -> Value {
    json!({
        "id": id,
        "conversationId": conversation,
        "subject": subject,
        "from": { "emailAddress": { "name": from, "address": format!("{}@acme.test", from.to_lowercase()) } },
        "receivedDateTime": (Utc::now() - chrono::Duration::minutes(minutes_ago)).format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "isRead": false,
        "webLink": format!("https://outlook.office365.com/owa/?ItemID={id}&exvsurl=1"),
    })
}

fn starting_mailbox() -> BTreeMap<String, Vec<Value>> {
    BTreeMap::from([
        (
            SUPPORT.to_string(),
            vec![
                message(
                    "m-acme-2",
                    "conv-acme",
                    "Re: Will the export fix ship before Friday?",
                    "Acme",
                    30,
                ),
                message(
                    "m-globex",
                    "conv-globex",
                    "Login loop on Safari",
                    "Globex",
                    90,
                ),
                message(
                    "m-acme-1",
                    "conv-acme",
                    "Will the export fix ship before Friday?",
                    "Acme",
                    300,
                ),
            ],
        ),
        (
            BILLING.to_string(),
            vec![message(
                "m-bill",
                "conv-bill",
                "Invoice 4411",
                "Initech",
                60,
            )],
        ),
    ])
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

impl FakeMicrosoft {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = FakeMicrosoft {
            base: format!("http://{}", listener.local_addr().unwrap()),
            state: Arc::new(Mutex::new(State {
                mailbox: starting_mailbox(),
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
                    if served.hangs(&text) {
                        std::future::pending::<()>().await;
                    }
                    let response = served.answer(&text);
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        fake
    }

    pub fn microsoft(&self) -> Microsoft {
        Microsoft {
            login: format!("{}/common", self.base),
            graph: format!("{}/v1.0", self.base),
        }
    }

    /// Whether this request is a later delta page that never answers.
    fn hangs(&self, request: &str) -> bool {
        let mut st = self.state.lock().unwrap();
        let line = request.lines().next().unwrap_or_default();
        if st.hang_later_pages && line.contains("/messages/delta") && line.contains("skiptoken=") {
            st.hung += 1;
            return true;
        }
        false
    }

    fn answer(&self, request: &str) -> String {
        let (head, body) = request.split_once("\r\n\r\n").unwrap_or((request, ""));
        let target = head.split(' ').nth(1).unwrap_or("/").to_string();
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let mut st = self.state.lock().unwrap();
        if path == "/common/oauth2/v2.0/authorize" {
            // The user signs in and consents: back to the app with a code.
            let p = params(query);
            assert_eq!(p["code_challenge_method"], "S256");
            assert!(p["scope"].contains("Mail.ReadBasic"));
            assert!(p["redirect_uri"].starts_with("http://localhost:"));
            let code = format!("code-{}", st.codes.len());
            st.codes.insert(code.clone(), p["scope"].clone());
            let location = format!("{}?code={code}&state={}", p["redirect_uri"], p["state"]);
            return reply("302 Found", "", &format!("location: {location}\r\n"));
        }
        if path == "/common/oauth2/v2.0/token" {
            let p = params(body);
            let grant = p["grant_type"].as_str();
            // Microsoft grants what was asked for at sign-in, by its own
            // names (no offline_access), and refreshes keep it.
            let granted = |asked: &str| {
                asked
                    .split_whitespace()
                    .filter(|s| *s != "offline_access")
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let scope = match grant {
                "authorization_code" => {
                    assert!(p["code_verifier"].len() >= 43);
                    st.codes.remove(&p["code"]).map(|s| granted(&s))
                }
                "refresh_token" => {
                    st.refreshes += 1;
                    st.refresh
                        .get(&p["refresh_token"])
                        .copied()
                        .unwrap_or(false)
                        .then(|| st.refresh_scope.get(&p["refresh_token"]).cloned())
                        .flatten()
                }
                _ => None,
            };
            let ok = scope.is_some();
            let scope = scope.unwrap_or_default();
            if !ok {
                return reply(
                    "400 Bad Request",
                    &json!({ "error": "invalid_grant", "error_description": "AADSTS50173: The provided grant has expired due to it being revoked." }).to_string(),
                    "",
                );
            }
            st.issued += 1;
            let (rt, at) = (format!("rt-{}", st.issued), format!("at-{}", st.issued));
            st.refresh.insert(rt.clone(), true);
            st.refresh_scope.insert(rt.clone(), scope.clone());
            st.access.insert(at.clone());
            st.access_scope.insert(at.clone(), scope.clone());
            return reply(
                "200 OK",
                &json!({ "access_token": at, "refresh_token": rt, "expires_in": 3600, "scope": scope }).to_string(),
                "",
            );
        }
        let token = head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("authorization")
                .then(|| v.trim().trim_start_matches("Bearer ").to_string())
        });
        let Some(token) = token.filter(|t| st.access.contains(t)) else {
            return reply(
                "401 Unauthorized",
                &json!({ "error": { "code": "InvalidAuthenticationToken", "message": "Access token is empty." } }).to_string(),
                "",
            );
        };
        st.graph_paths.push(target.clone());
        let method = head.split(' ').next().unwrap_or_default();
        st.graph_requests.push(format!("{method} {target}"));
        let count = |st: &State, id: &str| st.mailbox.get(id).map_or(0, Vec::len);
        let folder = |st: &State, id: &str, name: &str, children: i64| json!({ "id": id, "displayName": name, "totalItemCount": count(st, id), "unreadItemCount": 1, "childFolderCount": children });
        if method == "POST" {
            return Self::send(&mut st, &token, path, body);
        }
        let body = match path {
            "/v1.0/me" => json!({ "mail": ACCOUNT, "userPrincipalName": ACCOUNT }),
            "/v1.0/me/mailFolders/sentitems/messages" => {
                let since = params(query)
                    .get("$filter")
                    .and_then(|f| f.strip_prefix("sentDateTime ge ").map(String::from))
                    .unwrap_or_default();
                let items: Vec<Value> = st
                    .sent_items
                    .iter()
                    .rev()
                    .filter(|m| m["sentDateTime"].as_str().unwrap_or_default() >= since.as_str())
                    .cloned()
                    .collect();
                json!({ "value": items })
            }
            "/v1.0/me/mailFolders/inbox" => folder(&st, INBOX, "Posteingang", 2),
            "/v1.0/me/mailFolders" => {
                json!({ "value": [folder(&st, INBOX, "Inbox", 2), folder(&st, "AAMkSent", "Sent Items", 0)] })
            }
            p if p == format!("/v1.0/me/mailFolders/{INBOX}/childFolders") => {
                json!({ "value": [folder(&st, SUPPORT, "Customer Support", 0), folder(&st, BILLING, "Billing", 0)] })
            }
            p if p.ends_with("/messages/delta") => return self.delta(&mut st, p, query),
            // One message's text, from the folder it's in, with Mail.Read.
            p if p.starts_with("/v1.0/me/mailFolders/") && p.contains("/messages/") => {
                let parts: Vec<&str> = p.split('/').collect();
                let (folder, id) = (parts[4], parts[6]);
                let reads_text = st
                    .access_scope
                    .get(&token)
                    .is_some_and(|s| s.split_whitespace().any(|s| s == "Mail.Read"));
                if !reads_text {
                    return reply(
                        "403 Forbidden",
                        &json!({ "error": { "code": "ErrorAccessDenied", "message": "Access is denied. Check credentials and try again." } }).to_string(),
                        "",
                    );
                }
                let here = st
                    .mailbox
                    .get(folder)
                    .is_some_and(|ms| ms.iter().any(|m| m["id"] == id));
                match (here, st.texts.get(id)) {
                    (true, Some(text)) => json!({ "id": id, "uniqueBody": { "contentType": "text", "content": text } }),
                    _ => return reply("404 Not Found", &json!({ "error": { "code": "ErrorItemNotFound", "message": "The specified object was not found in the store." } }).to_string(), ""),
                }
            }
            p if p.starts_with("/v1.0/me/mailFolders/") && p.ends_with("/messages") => {
                let id = p.split('/').nth(4).unwrap_or_default();
                json!({ "value": st.mailbox.get(id).cloned().unwrap_or_default() })
            }
            _ => return reply("404 Not Found", "{}", ""),
        };
        reply("200 OK", &body.to_string(), "")
    }

    /// A send: `POST /me/messages/{id}/reply` or `POST /me/sendMail`, with
    /// Mail.Send only. Accepted sends are recorded and land in Sent Items.
    fn send(st: &mut State, token: &str, path: &str, body: &str) -> String {
        let may_send = st
            .access_scope
            .get(token)
            .is_some_and(|s| s.split_whitespace().any(|s| s == "Mail.Send"));
        if !may_send {
            return reply(
                "403 Forbidden",
                &json!({ "error": { "code": "ErrorAccessDenied", "message": "Access is denied. Check credentials and try again." } }).to_string(),
                "",
            );
        }
        let replying = path
            .strip_prefix("/v1.0/me/messages/")
            .and_then(|p| p.strip_suffix("/reply"));
        let known = |id: &str| st.mailbox.values().flatten().any(|m| m["id"] == id);
        match (path, replying) {
            ("/v1.0/me/sendMail", _) => {}
            (_, Some(id)) if known(id) => {}
            (_, Some(_)) => {
                return reply(
                    "404 Not Found",
                    &json!({ "error": { "code": "ErrorItemNotFound", "message": "The specified object was not found in the store." } }).to_string(),
                    "",
                );
            }
            _ => return reply("404 Not Found", "{}", ""),
        }
        if st.throttle_sends > 0 {
            st.throttle_sends -= 1;
            return reply(
                "429 Too Many Requests",
                &json!({ "error": { "code": "ApplicationThrottled", "message": "Application is over its MailboxConcurrency limit." } }).to_string(),
                "retry-after: 1\r\n",
            );
        }
        let request: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let message = &request["message"];
        let n = st.sent.len() + 1;
        st.sent_items.push(json!({
            "id": format!("sent-{n}"),
            "subject": message["subject"],
            "toRecipients": message["toRecipients"],
            "sentDateTime": Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            "webLink": format!("https://outlook.office365.com/owa/?ItemID=sent-{n}&exvsurl=1"),
        }));
        st.sent.push((path.to_string(), request));
        format!(
            "HTTP/1.1 202 Accepted\r\nrequest-id: req-{n}\r\ndate: Tue, 08 Dec 2026 09:00:00 GMT\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        )
    }

    /// A delta query: a baseline (all messages since `$filter`'s time),
    /// the changes since a `$deltatoken`, or a later page by `$skiptoken`.
    /// Links use Graph's `mailFolders('id')` form.
    fn delta(&self, st: &mut State, path: &str, query: &str) -> String {
        let folder = path
            .trim_start_matches("/v1.0/me/mailFolders")
            .trim_start_matches('/')
            .trim_start_matches("('")
            .split(['/', '\''])
            .next()
            .unwrap_or_default()
            .to_string();
        if st.throttle > 0 {
            st.throttle -= 1;
            return reply(
                "429 Too Many Requests",
                &json!({ "error": { "code": "ApplicationThrottled", "message": "Too many requests" } }).to_string(),
                "retry-after: 1\r\n",
            );
        }
        let p = params(query);
        let (items, token) = if let Some(skip) = p.get("$skiptoken") {
            match st.pending.remove(skip) {
                Some(found) => found,
                None => return reply("400 Bad Request", "{}", ""),
            }
        } else if let Some(t) = p.get("$deltatoken") {
            let t: u64 = t.parse().unwrap_or(0);
            if t < st.oldest_token {
                return reply(
                    "410 Gone",
                    &json!({ "error": { "code": "SyncStateNotFound", "message": "The sync state generation is not found." } }).to_string(),
                    "",
                );
            }
            let mut ids = Vec::new();
            for (seq, f, id) in &st.changes {
                if *seq > t && *f == folder && !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            let present = st.mailbox.get(&folder).cloned().unwrap_or_default();
            let items = ids
                .iter()
                .map(|id| {
                    present
                        .iter()
                        .find(|m| m["id"] == json!(id))
                        .cloned()
                        .unwrap_or_else(|| json!({ "id": id, "@removed": { "reason": "deleted" } }))
                })
                .collect();
            (items, st.seq)
        } else {
            let since = p
                .get("$filter")
                .and_then(|f| f.strip_prefix("receivedDateTime ge "))
                .unwrap_or("")
                .to_string();
            let items = st
                .mailbox
                .get(&folder)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| m["receivedDateTime"].as_str().unwrap_or("") >= since.as_str())
                .collect();
            (items, st.seq)
        };
        let link = format!(
            "{}/v1.0/me/mailFolders('{folder}')/messages/delta",
            self.base
        );
        let (page, rest) = items.split_at(items.len().min(DELTA_PAGE));
        let mut body = json!({ "value": page });
        if rest.is_empty() {
            body["@odata.deltaLink"] = json!(format!("{link}?$deltatoken={token}"));
        } else {
            let skip = format!("s{}", st.pending.len() + st.graph_paths.len());
            st.pending.insert(skip.clone(), (rest.to_vec(), token));
            body["@odata.nextLink"] = json!(format!("{link}?$skiptoken={skip}"));
        }
        reply("200 OK", &body.to_string(), "")
    }

    fn change(st: &mut State, folder: &str, id: &str) {
        st.seq += 1;
        let seq = st.seq;
        st.changes.push((seq, folder.to_string(), id.to_string()));
    }

    /// A message arrives in a folder.
    pub fn deliver(&self, folder: &str, m: Value) {
        let mut st = self.state.lock().unwrap();
        let id = m["id"].as_str().unwrap().to_string();
        st.mailbox
            .entry(folder.to_string())
            .or_default()
            .insert(0, m);
        Self::change(&mut st, folder, &id);
    }

    /// The user moves a message to another folder.
    pub fn move_message(&self, id: &str, from: &str, to: &str) {
        let mut st = self.state.lock().unwrap();
        let list = st.mailbox.entry(from.to_string()).or_default();
        let at = list.iter().position(|m| m["id"] == json!(id)).unwrap();
        let m = list.remove(at);
        st.mailbox.entry(to.to_string()).or_default().insert(0, m);
        Self::change(&mut st, from, id);
        Self::change(&mut st, to, id);
    }

    /// Every sync point handed out so far expires.
    pub fn expire_sync_points(&self) {
        let mut st = self.state.lock().unwrap();
        st.oldest_token = st.seq + 1;
    }

    /// The user removes MiniCoder's access in their Microsoft account.
    pub fn revoke(&self) {
        let mut st = self.state.lock().unwrap();
        st.refresh.values_mut().for_each(|v| *v = false);
        st.access.clear();
    }

    /// Access tokens run out (as they do after an hour).
    pub fn expire_access(&self) {
        self.state.lock().unwrap().access.clear();
    }
}

/// What a browser does with the sign-in URL: follows Microsoft's redirect
/// back to the app's loopback port.
pub async fn browse(url: &str) -> String {
    reqwest::get(url).await.unwrap().text().await.unwrap()
}

/// Connects Outlook as [`ACCOUNT`]; the connection is named `outlook`.
pub async fn connect(app: &AppServices) {
    let sign_in = app
        .mail
        .start(Some("client-1".into()), None, false, false)
        .unwrap();
    browse(&sign_in.url).await;
    app.mail.wait(&sign_in.id).await.unwrap();
}

/// Signs in again for the connection, allowing message text or not.
#[allow(dead_code)]
pub async fn reconnect(app: &AppServices, read_text: bool) {
    let c = app
        .db
        .with(|s| s.list_connections())
        .unwrap()
        .into_iter()
        .find(|c| c.name == "outlook")
        .unwrap();
    let sign_in = app.mail.start(None, Some(c.id), read_text, false).unwrap();
    browse(&sign_in.url).await;
    app.mail.wait(&sign_in.id).await.unwrap();
}

/// Signs in again for the connection with message text and, with `send`,
/// **Also send mail**.
#[allow(dead_code)]
pub async fn reconnect_to_send(app: &AppServices, send: bool) {
    let c = app
        .db
        .with(|s| s.list_connections())
        .unwrap()
        .into_iter()
        .find(|c| c.name == "outlook")
        .unwrap();
    let sign_in = app.mail.start(None, Some(c.id), true, send).unwrap();
    browse(&sign_in.url).await;
    app.mail.wait(&sign_in.id).await.unwrap();
}

pub fn runner(app: &AppServices, clock: &Arc<PausedClock>) -> Runner {
    Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            clock: clock.clone(),
            ..RunnerOptions::default()
        },
    )
}

/// One scheduled run of `routine`, by the runner alone; returns its
/// record's id.
pub async fn run_once(app: &AppServices, clock: &Arc<PausedClock>, routine: &str) -> String {
    clock.jump(chrono::Duration::minutes(1));
    let runner = runner(app, clock);
    runner.recover().await.unwrap();
    let before = app.db.with(|s| s.list_runs(routine)).unwrap().len();
    runner.admit_due().await.unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        runner.dispatch().await.unwrap();
        let q = app.db.with(|s| s.queue(Some(routine))).unwrap();
        if !q.is_empty()
            && q.iter()
                .all(|i| matches!(i.state, QueueState::Done | QueueState::Interrupted))
        {
            let runs = app.db.with(|s| s.list_runs(routine)).unwrap();
            if runs.len() > before {
                return runs[0].id.clone();
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the routine didn't finish"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Starts a scheduled run of `routine` and returns once the fake is
/// holding one of its delta pages: the caller then ends the session, as if
/// the runner stopped between pages.
pub async fn run_until_hung(app: &AppServices, clock: &Arc<PausedClock>, ms: &FakeMicrosoft) {
    clock.jump(chrono::Duration::minutes(1));
    let runner = runner(app, clock);
    runner.recover().await.unwrap();
    runner.admit_due().await.unwrap();
    runner.dispatch().await.unwrap();
    crate::common::until(|| (ms.state.lock().unwrap().hung > 0).then_some(())).await;
}
