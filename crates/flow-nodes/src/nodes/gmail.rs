//! **Read Gmail label** (docs/EMAIL-CONNECTOR-PLAN.md, Phase 6).
//!
//! Reads one Gmail label's recent messages with a connection made by
//! **Connect Gmail**, and groups them by thread, latest activity first,
//! each row linked to its thread in Gmail. By default the connection has
//! Google's `gmail.metadata` scope only: labels, sender, subject, time and
//! thread, never bodies.
//!
//! Google grants the connection the whole mailbox; this node is what keeps
//! a routine to one label. The connection, the account and the label's id
//! are fixed in the config, never templates, so nothing a run receives can
//! point the read elsewhere, and every message is checked to carry the
//! label before it counts.
//!
//! An empty label and a failed read look different, as for Outlook: a read
//! that gets nothing at all fails the step (and a refused sign-in also
//! reports a `reauthorize` fault for Inbox), while one that fails part way
//! keeps what came before with `complete: false`.
//!
//! With **Catch up since the last run** the node follows the label with
//! Gmail's history cursors (`history.list` from the last committed
//! `historyId`), with the same guarantees as Outlook's delta queries: the
//! first sync is a baseline, every page is followed before anything
//! counts, the state is committed with the run only on success (through
//! [`crate::checkpoints`]), overlapping runs take turns, throttling honors
//! `Retry-After`, an expired cursor (`404`) rebuilds from a full listing
//! that keeps when each message was first seen, and a message whose label
//! is removed, or that is deleted, leaves. See [`crate::nodes::mail::sync`].
//!
//! With **What needs a reply?** the node reads the shown messages' text
//! (with the `gmail.readonly` scope) and runs the same check as Outlook;
//! see [`crate::nodes::mail::triage`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use flow_ai::Ai;
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::mail::sync::{Kind, MAX_WAIT, MAX_WAITS};
use super::mail::{self, conversations, enc, plain, triage, when};
use super::out;
use crate::checkpoints::{Checkpoints, NoCheckpoints};
use crate::oauth::{Google, Provider, SignInError};
use crate::secrets::{Redactor, Secrets};
use crate::{NodeContext, NodeError, NodeExecutor, Ports, RunPolicy};

/// The node kind.
pub const KIND: &str = "data.gmail_mail";

/// The default time window.
pub const DEFAULT_HOURS: i64 = 24;
/// The longest window: 30 days.
pub const MAX_HOURS: i64 = 24 * 30;

/// Message ids asked for per list page.
const PAGE_SIZE: usize = 100;
/// List pages read at most (1 000 messages); past that the read is
/// incomplete.
const MAX_PAGES: usize = 10;
/// History records asked for per page.
const HISTORY_PAGE_SIZE: usize = 500;
/// History pages followed at most in one run; past that nothing is
/// committed.
const MAX_HISTORY_PAGES: usize = 100;
/// Messages a catch-up looks up at most in one run.
const MAX_TOUCHED: usize = 2000;
const TIMEOUT: Duration = Duration::from_secs(30);
/// How long a run waits for another run of its routine to finish its sync
/// of the same label.
const HOLD_WAIT: Duration = Duration::from_secs(120);

/// The headers asked for: metadata only.
const HEADERS: &str = "metadataHeaders=From&metadataHeaders=Subject";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GmailMailConfig {
    /// The connection to read with, by name.
    pub connection: String,
    /// The account the label was picked in; a connection now signed in as
    /// someone else is refused.
    pub account: String,
    /// The label's id, as the label picker chose it (`INBOX`, `Label_12`).
    pub label: String,
    /// The label's name, for showing.
    pub label_name: String,
    /// How far back to look, in hours. With `catch_up`, the first sync's
    /// window and how long the label's state remembers a message.
    pub hours: i64,
    /// Show only what's new since the routine's last successful run,
    /// following the label with Gmail's history.
    pub catch_up: bool,
    /// **What needs a reply?**: read the shown messages' text and mark the
    /// threads that may need a reply.
    pub replies: bool,
}

impl Default for GmailMailConfig {
    fn default() -> Self {
        Self {
            connection: String::new(),
            account: String::new(),
            label: String::new(),
            label_name: String::new(),
            hours: DEFAULT_HOURS,
            catch_up: false,
            replies: false,
        }
    }
}

/// What a read is bound to, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub connection: String,
    pub account: String,
    pub label: String,
    pub label_name: String,
    pub hours: i64,
    pub catch_up: bool,
}

/// The config's binding, checked. Shared with publishing, which shows it.
pub fn binding(config: &Value) -> Result<Binding, String> {
    let c: GmailMailConfig = serde_json::from_value(config.clone()).map_err(|e| e.to_string())?;
    let connection = c.connection.trim();
    if connection.is_empty() {
        return Err("choose the Gmail connection to read with".into());
    }
    if connection.contains("{{") || c.label.contains("{{") || c.account.contains("{{") {
        return Err(
            "the connection and label are fixed when the routine is published; they can't be templates"
                .into(),
        );
    }
    let label = c.label.trim();
    if label.is_empty() {
        return Err("choose a label".into());
    }
    if !mail::valid_id(label) {
        return Err(format!(
            "`{label}` isn't a Gmail label id; pick the label again"
        ));
    }
    if !(1..=MAX_HOURS).contains(&c.hours) {
        return Err(format!("look back between 1 and {MAX_HOURS} hours"));
    }
    Ok(Binding {
        connection: connection.to_string(),
        account: c.account.trim().to_string(),
        label: label.to_string(),
        label_name: Some(c.label_name.trim())
            .filter(|n| !n.is_empty())
            .unwrap_or(label)
            .to_string(),
        hours: c.hours,
        catch_up: c.catch_up,
    })
}

/// The link to a thread in Gmail's web app, for `account`.
pub fn thread_link(account: &str, thread: &str) -> Option<String> {
    if !mail::valid_id(thread) {
        return None;
    }
    Some(if account.is_empty() {
        format!("https://mail.google.com/mail/#all/{thread}")
    } else {
        format!(
            "https://mail.google.com/mail/?authuser={}#all/{thread}",
            enc(account)
        )
    })
}

/// `Name <address>` (or a bare address) as `{ name, address }`.
fn mailbox(header: &str) -> Value {
    let header = header.trim();
    let (name, address) = match (header.rfind('<'), header.rfind('>')) {
        (Some(a), Some(b)) if a < b => (header[..a].trim(), header[a + 1..b].trim()),
        _ => ("", header),
    };
    json!({ "name": name.trim_matches('"').trim(), "address": address })
}

fn header<'a>(m: &'a Value, name: &str) -> &'a str {
    m["payload"]["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|h| {
            h["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .and_then(|h| h["value"].as_str())
        .unwrap_or_default()
}

fn labels_of(m: &Value) -> impl Iterator<Item = &str> {
    m["labelIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn has_label(m: &Value, label: &str) -> bool {
    labels_of(m).any(|l| l == label)
}

/// When Gmail received a message (`internalDate`, ms since the epoch).
fn received(m: &Value) -> Option<DateTime<Utc>> {
    let ms = match &m["internalDate"] {
        Value::String(s) => s.parse::<i64>().ok()?,
        v => v.as_i64()?,
    };
    Utc.timestamp_millis_opt(ms).single()
}

/// One message (`format=metadata`), as the mail steps report it.
pub fn message(m: &Value, account: &str) -> Value {
    let thread = m["threadId"].as_str().unwrap_or_default();
    json!({
        "id": m["id"],
        "conversationId": thread,
        "subject": header(m, "Subject"),
        "from": mailbox(header(m, "From")),
        "received": received(m).map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        "isRead": !labels_of(m).any(|l| l == "UNREAD"),
        "link": thread_link(account, thread),
    })
}

/// Gmail's answer to a failed request, for a person.
fn gmail_error(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = v["error"]["message"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| body.chars().take(160).collect());
    let hint = match status {
        401 => " (the sign-in was refused)",
        403 => " (the connection may not do this)",
        404 => " (the label was deleted, or this account can't see it)",
        429 => " (throttled; try again later)",
        _ => "",
    };
    format!(
        "Gmail answered {status}{hint}{}",
        if message.trim().is_empty() {
            String::new()
        } else {
            format!(": {}", message.trim())
        }
    )
}

/// Why a request didn't give an answer to use.
#[derive(Debug, Clone)]
struct Fail {
    status: u16,
    message: String,
}

impl Fail {
    fn refused(&self) -> bool {
        self.status == 401
    }
}

/// A signed-in Gmail client: the connection's token on the connection's
/// own hosts, no redirects elsewhere.
pub(crate) struct Gmail {
    client: reqwest::Client,
    token: String,
    base: String,
    /// Throttled answers waited out so far, and the seconds spent.
    waits: std::sync::Mutex<(usize, u64)>,
}

impl Gmail {
    fn new(google: &Google, session: &crate::oauth::Session) -> Result<Self, SignInError> {
        let client = super::guarded_client(vec![session.connection.clone()])
            .map_err(|e| SignInError::Failed(e.0))?;
        Ok(Self {
            client,
            token: session.token.clone(),
            base: google.gmail.trim_end_matches('/').to_string(),
            waits: Default::default(),
        })
    }

    pub(crate) async fn sign_in(
        google: &Google,
        secrets: &Secrets,
        connection: &str,
        redactor: &Redactor,
    ) -> Result<(Self, crate::oauth::Session), SignInError> {
        let session = google.access_token(secrets, connection, redactor).await?;
        Ok((Self::new(google, &session)?, session))
    }

    fn waited(&self) -> u64 {
        self.waits.lock().map(|w| w.1).unwrap_or_default()
    }

    /// A GET on this account's API, as JSON. Throttling (`429`, `503`, or
    /// a `403` saying a rate limit was hit) waits for `Retry-After` a few
    /// times a run, then fails.
    async fn get(&self, path: &str, cancel: &CancellationToken) -> Result<Value, Fail> {
        let url = format!("{}/users/me/{path}", self.base);
        loop {
            let response = self
                .client
                .get(&url)
                .header(ACCEPT, "application/json")
                .header(AUTHORIZATION, format!("Bearer {}", self.token))
                .timeout(TIMEOUT)
                .send()
                .await
                .map_err(|e| Fail {
                    status: 0,
                    message: format!("Gmail couldn't be reached: {}", e.without_url()),
                })?;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok());
            let text = response.text().await.map_err(|e| Fail {
                status: 0,
                message: format!("Gmail's answer couldn't be read: {}", e.without_url()),
            })?;
            let throttled = status == 429
                || status == 503
                || (status == 403 && text.contains("ateLimitExceeded"));
            if throttled {
                let wait = Duration::from_secs(retry_after.unwrap_or(5));
                let waits = {
                    let mut w = self.waits.lock().unwrap_or_else(|e| e.into_inner());
                    if w.0 >= MAX_WAITS || wait > MAX_WAIT {
                        Err(w.0)
                    } else {
                        w.0 += 1;
                        w.1 += wait.as_secs();
                        Ok(())
                    }
                };
                if let Err(n) = waits {
                    return Err(Fail {
                        status,
                        message: format!(
                            "Gmail asked to wait {}s{}; the next run catches up",
                            wait.as_secs(),
                            if n >= MAX_WAITS {
                                format!(" again after {n} waits")
                            } else {
                                String::new()
                            }
                        ),
                    });
                }
                tokio::select! {
                    _ = cancel.cancelled() => return Err(Fail { status: 0, message: "Cancelled while Gmail asked to wait".into() }),
                    _ = tokio::time::sleep(wait) => {}
                }
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(Fail {
                    status,
                    message: gmail_error(status, &text),
                });
            }
            return serde_json::from_str(&text).map_err(|_| Fail {
                status: 0,
                message: "Gmail's answer wasn't JSON".into(),
            });
        }
    }

    /// One message's metadata, or `None` if it no longer exists.
    async fn metadata(&self, id: &str, cancel: &CancellationToken) -> Result<Option<Value>, Fail> {
        if !mail::valid_id(id) {
            return Ok(None);
        }
        match self
            .get(&format!("messages/{id}?format=metadata&{HEADERS}"), cancel)
            .await
        {
            Ok(v) => Ok(Some(v)),
            Err(f) if f.status == 404 => Ok(None),
            Err(f) => Err(f),
        }
    }

    /// The account's current history id.
    async fn history_id(&self, cancel: &CancellationToken) -> Result<String, Fail> {
        let v = self.get("profile", cancel).await?;
        match &v["historyId"] {
            Value::String(s) if !s.is_empty() => Ok(s.clone()),
            Value::Number(n) => Ok(n.to_string()),
            _ => Err(Fail {
                status: 0,
                message: "Gmail's profile had no history id".into(),
            }),
        }
    }

    /// The label's messages received at or after `cutoff`, newest first,
    /// in the shared shape.
    async fn messages(
        &self,
        label: &str,
        account: &str,
        cutoff: DateTime<Utc>,
        cancel: &CancellationToken,
    ) -> Read {
        let mut read = Read::default();
        let mut token: Option<String> = None;
        for page in 1..=MAX_PAGES {
            let path = format!(
                "messages?labelIds={}&maxResults={PAGE_SIZE}{}",
                enc(label),
                token
                    .as_deref()
                    .map(|t| format!("&pageToken={}", enc(t)))
                    .unwrap_or_default()
            );
            let v = match self.get(&path, cancel).await {
                Ok(v) => v,
                Err(f) => {
                    read.refused = f.refused();
                    read.error = Some(format!("Page {page} failed: {}", f.message));
                    return read;
                }
            };
            let mut older = false;
            let mut found = Vec::new();
            for m in v["messages"].as_array().into_iter().flatten() {
                let Some(id) = m["id"].as_str() else { continue };
                let full = match self.metadata(id, cancel).await {
                    Ok(Some(full)) => full,
                    // Deleted since it was listed.
                    Ok(None) => continue,
                    Err(f) => {
                        read.refused = f.refused();
                        read.error = Some(format!("Page {page} failed: {}", f.message));
                        return read;
                    }
                };
                match received(&full) {
                    Some(t) if t >= cutoff => {}
                    _ => {
                        older = true;
                        continue;
                    }
                }
                if has_label(&full, label) {
                    found.push(message(&full, account));
                }
            }
            read.pages = page;
            read.messages.extend(found);
            token = v["nextPageToken"]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(String::from);
            // Gmail lists newest first: past the window, nothing later
            // counts.
            if older || token.is_none() {
                return read;
            }
        }
        read.error = Some(format!(
            "Stopped after {MAX_PAGES} pages ({} messages); shorten the time window",
            read.messages.len()
        ));
        read
    }

    /// Follows the account's history from `start` to the end: the changed
    /// messages that matter to `label` (as shaped messages, or
    /// `{ id, @removed }`), and the history id to start from next time.
    async fn history(
        &self,
        start: &str,
        label: &str,
        account: &str,
        known: &BTreeMap<String, Value>,
        cancel: &CancellationToken,
    ) -> History {
        let mut h = History::default();
        let mut token: Option<String> = None;
        // Ids whose membership in the label may have changed, in order.
        let mut touched: Vec<String> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut touch = |id: &str| {
            if mail::valid_id(id) && seen.insert(id.to_string()) {
                touched.push(id.to_string());
            }
        };
        let mut last_id = None;
        let mut page = 1;
        loop {
            if page > MAX_HISTORY_PAGES {
                h.error = Some(format!(
                    "Stopped after {MAX_HISTORY_PAGES} pages of history; the next run starts again from the last sync"
                ));
                return h;
            }
            let path = format!(
                "history?startHistoryId={}&maxResults={HISTORY_PAGE_SIZE}&historyTypes=messageAdded&historyTypes=messageDeleted&historyTypes=labelAdded&historyTypes=labelRemoved{}",
                enc(start),
                token
                    .as_deref()
                    .map(|t| format!("&pageToken={}", enc(t)))
                    .unwrap_or_default()
            );
            let v = match self.get(&path, cancel).await {
                Ok(v) => v,
                Err(f) => {
                    h.refused = f.refused();
                    // An expired or unknown start: rebuild.
                    h.expired = f.status == 404;
                    h.error = Some(format!("Page {page} failed: {}", f.message));
                    return h;
                }
            };
            h.pages = page;
            for record in v["history"].as_array().into_iter().flatten() {
                for a in record["messagesAdded"].as_array().into_iter().flatten() {
                    if has_label(&a["message"], label) {
                        touch(a["message"]["id"].as_str().unwrap_or_default());
                    }
                }
                for key in ["labelsAdded", "labelsRemoved"] {
                    for a in record[key].as_array().into_iter().flatten() {
                        if labels_of(a).any(|l| l == label) {
                            touch(a["message"]["id"].as_str().unwrap_or_default());
                        }
                    }
                }
                for a in record["messagesDeleted"].as_array().into_iter().flatten() {
                    let id = a["message"]["id"].as_str().unwrap_or_default();
                    if known.contains_key(id) || has_label(&a["message"], label) {
                        touch(id);
                    }
                }
            }
            last_id = match &v["historyId"] {
                Value::String(s) if !s.is_empty() => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => last_id,
            };
            token = v["nextPageToken"]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(String::from);
            if token.is_none() {
                break;
            }
            page += 1;
        }
        let Some(next) = last_id else {
            h.error = Some("Gmail's history had no history id".into());
            return h;
        };
        if touched.len() > MAX_TOUCHED {
            h.error = Some(format!(
                "{} messages changed; more than {MAX_TOUCHED} in one run. The next run starts again from the last sync",
                touched.len()
            ));
            return h;
        }
        // Each changed message as it is now: in the label, or gone from it.
        for id in touched {
            match self.metadata(&id, cancel).await {
                Ok(Some(m)) if has_label(&m, label) => h.items.push(message(&m, account)),
                Ok(_) => h
                    .items
                    .push(json!({ "id": id, "@removed": { "reason": "left the label" } })),
                Err(f) => {
                    h.refused = f.refused();
                    h.error = Some(format!("A changed message couldn't be read: {}", f.message));
                    return h;
                }
            }
        }
        h.history_id = Some(next);
        h
    }
}

/// What a listing returned.
#[derive(Debug, Default)]
pub struct Read {
    pub messages: Vec<Value>,
    pub pages: usize,
    /// Why the read stopped early, if it did.
    pub error: Option<String>,
    /// Gmail refused the token (401).
    pub refused: bool,
}

/// What a history read returned.
#[derive(Debug, Default)]
struct History {
    items: Vec<Value>,
    /// Where the next sync starts; none if the read stopped early.
    history_id: Option<String>,
    pages: usize,
    error: Option<String>,
    refused: bool,
    /// Gmail no longer has the start (404): rebuild.
    expired: bool,
}

/// A label's sync state, as the last successful run committed it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncState {
    pub account: String,
    pub label: String,
    /// Gmail's history id: where the next sync asks for changes.
    pub history_id: String,
    /// Messages received before this don't count as new.
    pub since: String,
    /// When the state was committed.
    pub synced_at: String,
    /// The label's messages in the window, by id, each with `firstSeen`.
    pub messages: BTreeMap<String, Value>,
}

/// Reads message text from the bound label, for **What needs a reply?**.
struct LabelText<'a> {
    gmail: &'a Gmail,
    label: &'a str,
    may_read: bool,
    cancel: &'a CancellationToken,
}

#[async_trait]
impl triage::MailText for LabelText<'_> {
    fn service(&self) -> &'static str {
        "Gmail"
    }

    fn may_read_text(&self) -> bool {
        self.may_read
    }

    /// The message's plain text, without quoted history. Only a message
    /// that carries the bound label: any other is a 404.
    async fn text(&self, id: &str) -> Result<String, (u16, String)> {
        if !mail::valid_id(id) {
            return Err((0, "an unusual message id".into()));
        }
        let m = self
            .gmail
            .get(&format!("messages/{id}?format=full"), self.cancel)
            .await
            .map_err(|f| (f.status, f.message))?;
        if !has_label(&m, self.label) {
            return Err((404, "the message isn't in this label any more".into()));
        }
        Ok(triage::squash(&new_text(&body_text(&m["payload"]))))
    }
}

/// Decodes base64url (with or without padding).
fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// A message part's text: the first `text/plain` part, else the first
/// `text/html` part as text. Attachments are never read.
fn body_text(part: &Value) -> String {
    fn find(part: &Value, mime: &str) -> Option<String> {
        if part["filename"].as_str().is_some_and(|f| !f.is_empty()) {
            return None;
        }
        if part["mimeType"].as_str() == Some(mime)
            && let Some(data) = part["body"]["data"].as_str()
        {
            return base64url_decode(data).map(|b| String::from_utf8_lossy(&b).into_owned());
        }
        part["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|p| find(p, mime))
    }
    if let Some(text) = find(part, "text/plain") {
        return text;
    }
    find(part, "text/html")
        .and_then(|html| {
            html2text::config::plain()
                .string_from_read(html.as_bytes(), 10_000)
                .ok()
        })
        .unwrap_or_default()
}

/// What a message adds to its thread: its text up to the quoted history
/// (`On … wrote:`, or `>` lines).
pub fn new_text(text: &str) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('>') {
            continue;
        }
        if t.starts_with("On ") && t.ends_with("wrote:") {
            break;
        }
        if t.starts_with("-----Original Message-----") {
            break;
        }
        out.push(line);
    }
    out.join("\n")
}

/// Lists the account's labels for the label picker: Inbox, Starred,
/// Important and the user's own labels.
pub async fn labels(
    google: &Google,
    secrets: &Secrets,
    connection: &str,
) -> Result<super::outlook::Folders, SignInError> {
    let redactor = Redactor::default();
    let (gmail, session) = Gmail::sign_in(google, secrets, connection, &redactor).await?;
    let cancel = CancellationToken::new();
    let fail = |f: Fail| {
        if f.refused() {
            SignInError::Reauthorize {
                connection: session.connection.id.clone(),
                message: f.message,
            }
        } else {
            SignInError::Failed(f.message)
        }
    };
    let v = gmail.get("labels", &cancel).await.map_err(fail)?;
    let mut out = Vec::new();
    for l in v["labels"].as_array().into_iter().flatten().take(200) {
        let (Some(id), Some(name)) = (l["id"].as_str(), l["name"].as_str()) else {
            continue;
        };
        let system = matches!(id, "INBOX" | "STARRED" | "IMPORTANT");
        if !mail::valid_id(id) || !(system || l["type"].as_str() == Some("user")) {
            continue;
        }
        let details = gmail
            .get(&format!("labels/{id}"), &cancel)
            .await
            .unwrap_or(Value::Null);
        let name = match id {
            "INBOX" => "Inbox".to_string(),
            "STARRED" => "Starred".to_string(),
            "IMPORTANT" => "Important".to_string(),
            _ => name.to_string(),
        };
        out.push(super::outlook::Folder {
            id: id.to_string(),
            path: name.clone(),
            name,
            total: details["messagesTotal"].as_i64().unwrap_or(0),
            unread: details["messagesUnread"].as_i64().unwrap_or(0),
        });
    }
    out.sort_by_key(|f| (f.id != "INBOX", f.path.to_lowercase()));
    let account = if session.grant.account.is_empty() {
        gmail
            .get("profile", &cancel)
            .await
            .ok()
            .and_then(|p| p["emailAddress"].as_str().map(String::from))
            .unwrap_or_default()
    } else {
        session.grant.account.clone()
    };
    Ok(super::outlook::Folders {
        account,
        folders: out,
    })
}

/// Reads one label's recent threads.
pub struct GmailMail {
    secrets: Secrets,
    google: Google,
    checkpoints: Arc<dyn Checkpoints>,
    /// The models **What needs a reply?** asks; none by default.
    ai: Option<Arc<Ai>>,
}

impl GmailMail {
    pub fn new(secrets: Secrets, google: Google) -> Self {
        Self {
            secrets,
            google,
            checkpoints: Arc::new(NoCheckpoints),
            ai: None,
        }
    }

    pub fn with_ai(mut self, ai: Arc<Ai>) -> Self {
        self.ai = Some(ai);
        self
    }

    pub fn with_checkpoints(mut self, checkpoints: Arc<dyn Checkpoints>) -> Self {
        self.checkpoints = checkpoints;
        self
    }

    /// Signs in; a refused sign-in reports a `reauthorize` fault.
    async fn sign_in(
        &self,
        b: &Binding,
        ctx: &NodeContext,
        refused: Option<&str>,
    ) -> Result<(Gmail, crate::oauth::Session), NodeError> {
        let session = match refused {
            None => {
                self.google
                    .access_token(&self.secrets, &b.connection, &ctx.redactor)
                    .await
            }
            Some(t) => {
                self.google
                    .renew(&self.secrets, &b.connection, &ctx.redactor, t)
                    .await
            }
        };
        let session = match session {
            Ok(s) => s,
            Err(SignInError::Reauthorize {
                connection,
                message,
            }) => {
                ctx.fault(flow_core::Fault::reauthorize(connection));
                return Err(NodeError(message));
            }
            Err(SignInError::Failed(message)) => return Err(NodeError(message)),
        };
        let gmail = Gmail::new(&self.google, &session).map_err(|e| NodeError(e.to_string()))?;
        Ok((gmail, session))
    }

    fn refused(
        &self,
        b: &Binding,
        ctx: &NodeContext,
        session: &crate::oauth::Session,
        why: Option<&str>,
    ) -> NodeError {
        ctx.fault(flow_core::Fault::reauthorize(session.connection.id.clone()));
        NodeError(format!(
            "Gmail refused connection `{}`; connect Gmail again in Settings → Connections ({})",
            b.connection,
            why.unwrap_or("401")
        ))
    }

    /// **What needs a reply?** on the messages a run shows, if it's on.
    #[allow(clippy::too_many_arguments)]
    async fn replies(
        &self,
        config: &Value,
        ctx: &NodeContext,
        b: &Binding,
        gmail: &Gmail,
        grant: &crate::oauth::Grant,
        messages: &[Value],
        o: &mut Value,
    ) {
        if config["replies"].as_bool() != Some(true) {
            return;
        }
        let outcome = match &self.ai {
            Some(ai) => {
                let reader = LabelText {
                    gmail,
                    label: &b.label,
                    may_read: grant.has_scope("gmail.readonly"),
                    cancel: &ctx.cancel,
                };
                triage::check(
                    ai,
                    ctx,
                    config,
                    &reader,
                    &grant.account,
                    &b.connection,
                    triage::Place {
                        name: &b.label_name,
                        noun: "label",
                    },
                    messages,
                )
                .await
            }
            None => triage::Outcome::skipped(
                "no models are set up here",
                config["maxCost"]
                    .as_f64()
                    .unwrap_or(triage::DEFAULT_MAX_COST),
            ),
        };
        let digest = o["markdown"].as_str().unwrap_or_default().to_string();
        o["markdown"] = json!(format!("{}{digest}", triage::markdown(&outcome, "label")));
        o["replies"] = outcome.to_value();
    }

    /// **Catch up since the last run** with Gmail's history.
    async fn catch_up(
        &self,
        config: &Value,
        b: &Binding,
        ctx: &NodeContext,
        gmail: Gmail,
        session: crate::oauth::Session,
    ) -> Result<Ports, NodeError> {
        if !crate::checkpoints::hold(&self.checkpoints, ctx, HOLD_WAIT).await {
            ctx.log("another run of this routine is still catching up on this label; going on without waiting");
        }
        let loaded = crate::checkpoints::load(&self.checkpoints, ctx)
            .await
            .map_err(|e| NodeError(format!("Couldn't read the label's last sync: {e}")))?;
        let account = session.grant.account.clone();
        let mut based_on = 0;
        let mut previous: Option<SyncState> = None;
        let mut fresh_because: Option<String> = None;
        if let Some((version, v)) = loaded {
            based_on = version;
            match serde_json::from_value::<SyncState>(v) {
                Ok(st) if st.label != b.label => {
                    fresh_because = Some(format!("the label changed from {}", st.label));
                }
                Ok(st) if !st.account.eq_ignore_ascii_case(&account) => {
                    fresh_because = Some(format!("the account changed from {}", st.account));
                }
                Ok(st) if st.history_id.is_empty() => {
                    fresh_because = Some("the last sync had no history id".into());
                }
                Ok(st) => previous = Some(st),
                Err(e) => fresh_because = Some(format!("the last sync couldn't be read ({e})")),
            }
        }
        let until = Utc::now();
        let cutoff = until - chrono::Duration::hours(b.hours);
        let cutoff_text = cutoff.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let empty = BTreeMap::new();
        let known = previous.as_ref().map_or(&empty, |p| &p.messages);

        let (mut gmail, mut session) = (gmail, session);
        let mut renewed = false;
        let mut kind;
        let mut rebuilt_because = None;
        // (items, next history id, pages, error)
        let outcome = loop {
            kind = if previous.is_some() {
                Kind::Changes
            } else {
                Kind::Baseline
            };
            let mut result = match &previous {
                Some(p) => {
                    let h = gmail
                        .history(&p.history_id, &b.label, &account, known, &ctx.cancel)
                        .await;
                    if h.expired {
                        ctx.log(format!(
                            "the last sync point expired ({}); rebuilding the label's state",
                            h.error.as_deref().unwrap_or("404")
                        ));
                        kind = Kind::Rebuilt;
                        rebuilt_because =
                            Some("Gmail no longer had the last sync point".to_string());
                        None
                    } else {
                        Some((h.items, h.history_id, h.pages, h.error, h.refused))
                    }
                }
                None => None,
            };
            if result.is_none() {
                // A baseline, or a rebuild: the cursor first, so nothing
                // that changes while listing is missed next time.
                result = Some(match gmail.history_id(&ctx.cancel).await {
                    Err(f) => (Vec::new(), None, 0, Some(f.message.clone()), f.refused()),
                    Ok(start) => {
                        let read = gmail
                            .messages(&b.label, &account, cutoff, &ctx.cancel)
                            .await;
                        let next = read.error.is_none().then_some(start);
                        (read.messages, next, read.pages, read.error, read.refused)
                    }
                });
            }
            let (items, next, pages, error, refused) = result.unwrap_or_default();
            if refused && pages == 0 && !renewed {
                // Refused before anything was read: renew once, and redo
                // the sync from the same point.
                renewed = true;
                (gmail, session) = self.sign_in(b, ctx, Some(&session.token.clone())).await?;
                continue;
            }
            if refused {
                return Err(self.refused(b, ctx, &session, error.as_deref()));
            }
            break (items, next, pages, error);
        };
        let (items, next, pages, error) = outcome;
        if pages == 0 {
            return Err(NodeError(format!(
                "Couldn't catch up on {}: {}",
                b.label_name,
                error.as_deref().unwrap_or("no answer")
            )));
        }
        let since = match (&previous, kind) {
            (Some(p), Kind::Changes | Kind::Rebuilt) => p.synced_at.clone(),
            _ => cutoff_text.clone(),
        };
        let until_text = until.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let common = json!({
            "account": account,
            "label": b.label,
            "labelName": b.label_name,
            "mode": "catchUp",
            "window": { "hours": b.hours, "since": since, "until": until_text },
            "pages": pages,
        });
        let (Some(history_id), None) = (next, error.clone()) else {
            // Stopped early: nothing counts, nothing is committed.
            let error = error.unwrap_or_default();
            let mut o = common;
            o["complete"] = json!(false);
            o["error"] = json!(error);
            o["sync"] = json!({ "status": "kept", "reason": error, "new": 0, "removed": 0, "updated": 0, "waited": gmail.waited() });
            o["count"] = json!(0);
            o["conversations"] = json!([]);
            o["removed"] = json!([]);
            o["checkpoint"] = Value::Null;
            o["markdown"] = json!(format!(
                "> **Couldn't catch up** on **{}**: {}. Nothing was marked as seen; the next run starts again from {}.\n",
                plain(&b.label_name),
                plain(&error),
                when(&since)
            ));
            return Ok(out("out", o));
        };
        let prev_since = previous
            .as_ref()
            .map(|p| p.since.clone())
            .unwrap_or_default();
        let applied = mail::sync::apply(kind, &prev_since, known, &items, cutoff, until);
        let next = SyncState {
            account: account.clone(),
            label: b.label.clone(),
            history_id,
            since: applied.since.clone(),
            synced_at: applied.synced_at.clone(),
            messages: applied.messages.clone(),
        };
        let rows = conversations(&applied.new);
        let text = mail::sync::markdown(
            mail::sync::Place {
                name: &b.label_name,
                noun: "label",
                leaving: "label removed, or deleted",
                expired: "Gmail no longer had the last sync point",
            },
            kind,
            rebuilt_because.as_deref(),
            &since,
            &rows,
            applied.new.len(),
            &applied.removed,
        );
        let removed = mail::sync::removed_rows(&applied.removed);
        let mut o = common;
        o["complete"] = json!(true);
        o["error"] = Value::Null;
        o["sync"] = json!({
            "status": kind.as_str(),
            "reason": rebuilt_because.or(fresh_because),
            "new": applied.new.len(),
            "removed": removed.len(),
            "updated": applied.updated,
            "waited": gmail.waited(),
            "tracked": next.messages.len(),
        });
        o["count"] = json!(applied.new.len());
        o["conversations"] = json!(rows);
        o["removed"] = json!(removed);
        o["markdown"] = json!(text);
        o["checkpoint"] = json!({ "basedOn": based_on, "baseline": next });
        self.replies(config, ctx, b, &gmail, &session.grant, &applied.new, &mut o)
            .await;
        Ok(out("out", o))
    }
}

#[async_trait]
impl NodeExecutor for GmailMail {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        // The input is never read: the request comes from the config alone.
        let b = binding(config).map_err(NodeError)?;
        let (gmail, session) = self.sign_in(&b, ctx, None).await?;
        if !b.account.is_empty()
            && !session.grant.account.is_empty()
            && !session.grant.account.eq_ignore_ascii_case(&b.account)
        {
            return Err(NodeError(format!(
                "connection `{}` is now signed in as {}, but this step reads {}'s label; pick the label again",
                b.connection, session.grant.account, b.account
            )));
        }
        if b.catch_up {
            return self.catch_up(config, &b, ctx, gmail, session).await;
        }
        let until = Utc::now();
        let cutoff = until - chrono::Duration::hours(b.hours);
        let since = cutoff.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let account = session.grant.account.clone();
        let mut read = gmail
            .messages(&b.label, &account, cutoff, &ctx.cancel)
            .await;
        let (mut gmail, mut session) = (gmail, session);
        if read.refused && read.pages == 0 {
            // Gmail turned the token down before it was due to expire:
            // renew it once, and read again.
            (gmail, session) = self.sign_in(&b, ctx, Some(&session.token.clone())).await?;
            read = gmail
                .messages(&b.label, &account, cutoff, &ctx.cancel)
                .await;
        }
        if read.refused {
            return Err(self.refused(&b, ctx, &session, read.error.as_deref()));
        }
        if read.pages == 0 {
            // Nothing was read: a failure, never an empty label.
            return Err(NodeError(format!(
                "Couldn't read {}: {}",
                b.label_name,
                read.error.as_deref().unwrap_or("no answer")
            )));
        }
        let complete = read.error.is_none();
        let rows = conversations(&read.messages);
        let text = mail::markdown(
            &b.label_name,
            b.hours,
            &since,
            &rows,
            complete,
            read.error.as_deref(),
        );
        let mut o = json!({
            "account": account,
            "label": b.label,
            "labelName": b.label_name,
            "window": {
                "hours": b.hours,
                "since": since,
                "until": until.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            },
            "complete": complete,
            "error": read.error,
            "pages": read.pages,
            "count": read.messages.len(),
            "conversations": rows,
            "markdown": text,
        });
        self.replies(
            config,
            ctx,
            &b,
            &gmail,
            &session.grant,
            &read.messages,
            &mut o,
        )
        .await;
        Ok(out("out", o))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        if config["replies"].as_bool() == Some(true) {
            super::ai::ai_policy(config)
        } else {
            RunPolicy::from_config(config)
        }
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![Builtin::runs(
        cfg(
            io(
                def(
                    KIND,
                    "Read Gmail label",
                    Data,
                    "Recent threads in one Gmail label",
                    "mail",
                ),
                vec![port("in", "Start", Any)],
                vec![port("out", "Conversations", Object)],
            ),
            vec![
                (
                    "connection",
                    about(
                        placeholder(text("Connection", "", Some("connection")), "Choose"),
                        "A Gmail connection (Settings → Connections → Connect Gmail). Google grants it the mailbox; this step reads only the label below, and only sender, subject, time and threads.",
                    ),
                ),
                (
                    "label",
                    about(
                        placeholder(text("Label", "", Some("mail_label")), "Pick a label"),
                        "Fixed when the routine is published: nothing a run receives can change which label is read.",
                    ),
                ),
                ("labelName", hidden(text("Label name", "", None))),
                ("account", hidden(text("Account", "", None))),
                (
                    "hours",
                    about(
                        integer("Look back (hours)", 1, MAX_HOURS, DEFAULT_HOURS),
                        "Messages received in this window, grouped by thread, latest first. With Catch up, the first sync's window.",
                    ),
                ),
                (
                    "catchUp",
                    about(
                        boolean("Catch up since the last run", false),
                        "Show only messages that arrived in the label since the published routine's last successful run, and those that left it, however long the runner was asleep. Preview shows what's new without marking it seen.",
                    ),
                ),
                (
                    "replies",
                    about(
                        boolean("What needs a reply?", false),
                        "Also read the text of the messages shown (not attachments) and send it to the model below, which marks threads that may need a reply, each with a quote from the message that asks. Needs a connection allowed to read message text. Only the marks and quotes are kept in History.",
                    ),
                ),
                (
                    "provider",
                    about(provider(), "For What needs a reply?"),
                ),
                ("model", about(model(), "For What needs a reply?")),
                (
                    "maxCost",
                    about(
                        number("Max cost per run (USD)", 0.0, 10.0, triage::DEFAULT_MAX_COST),
                        "For What needs a reply?: each model request is checked against this first, by list prices. If it could go over, the check is skipped and the digest still goes out.",
                    ),
                ),
            ],
        )
        .summary("labelName"),
        |deps| {
            Arc::new(
                GmailMail::new(deps.secrets.clone(), deps.google.clone())
                    .with_checkpoints(deps.baselines.clone())
                    .with_ai(deps.ai.clone()),
            )
        },
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_refuse_templates_and_odd_labels() {
        let ok =
            binding(&json!({ "connection": "gmail", "label": "Label_7", "labelName": "Support" }))
                .unwrap();
        assert_eq!(ok.label, "Label_7");
        assert_eq!(ok.label_name, "Support");
        assert!(binding(&json!({ "connection": "gmail", "label": "{{ input.label }}" })).is_err());
        assert!(binding(&json!({ "connection": "{{ x }}", "label": "INBOX" })).is_err());
        assert!(binding(&json!({ "connection": "gmail", "label": "INBOX/../x" })).is_err());
        assert!(binding(&json!({ "connection": "gmail", "label": "" })).is_err());
    }

    #[test]
    fn messages_take_the_shared_shape_with_a_thread_link() {
        let m = message(
            &json!({
                "id": "18c1",
                "threadId": "18c0",
                "labelIds": ["Label_7", "UNREAD"],
                "internalDate": "1764925200000",
                "payload": { "headers": [
                    { "name": "From", "value": "\"Acme Support\" <help@acme.test>" },
                    { "name": "subject", "value": "Export fix?" },
                ] },
            }),
            "sam@example.com",
        );
        assert_eq!(m["conversationId"], "18c0");
        assert_eq!(m["from"]["name"], "Acme Support");
        assert_eq!(m["from"]["address"], "help@acme.test");
        assert_eq!(m["subject"], "Export fix?");
        assert_eq!(m["isRead"], false);
        assert_eq!(m["received"], "2025-12-05T09:00:00Z");
        assert_eq!(
            m["link"],
            "https://mail.google.com/mail/?authuser=sam%40example.com#all/18c0"
        );
    }

    #[test]
    fn bodies_decode_and_drop_quoted_history() {
        let data =
            "SGkgU2FtLAoKV2lsbCB0aGUgZXhwb3J0IGZpeCBzaGlwPwoKT24gTW9uIFNhbSB3cm90ZToKPiBvbGQ";
        let text = body_text(&json!({
            "mimeType": "multipart/alternative",
            "parts": [
                { "mimeType": "text/plain", "body": { "data": data } },
                { "mimeType": "application/pdf", "filename": "a.pdf", "body": { "attachmentId": "x" } },
            ],
        }));
        assert!(text.starts_with("Hi Sam,"), "{text}");
        assert_eq!(
            triage::squash(&new_text(&text)),
            "Hi Sam, Will the export fix ship?"
        );
    }
}
