//! **Read Notion database** (docs/NOTION-CONNECTOR-PLAN.md, Phase 1).
//!
//! Reads one Notion data source's recently edited pages with a connection
//! made by **Connect Notion**: an internal integration token, which
//! reaches only the pages the user shared with the integration. Each row
//! is a page's title, its properties flattened to plain values, when it
//! was last edited and a link to it in Notion. Page bodies aren't read.
//!
//! The connection, its workspace and the data source's id are fixed in the
//! config, never templates, so nothing a run receives can point the read
//! elsewhere. Pages after the first are asked for from the same data
//! source with Notion's `next_cursor`, and rows that name another data
//! source are dropped.
//!
//! An empty result and a failed read look different: a read that gets
//! nothing at all fails the step, while a page that fails after others
//! worked keeps what came before with `complete: false`. When Notion
//! refuses the token (`401`), or no longer finds the bound data source
//! (`404`, after it was unshared), the step reports a `reauthorize` fault
//! for Inbox. A `429` waits for `Retry-After`, up to a minute and at most
//! [`MAX_RETRIES`] times a run.
//!
//! A Notion token is sent only to Notion's API, by these steps:
//! [`crate::Secrets::resolve`] refuses it, so an HTTP node, a template, an
//! MCP server or a plugin can't send it anywhere.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use flow_core::{Connection, ConnectionKind};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::out;
use crate::secrets::{Redactor, Secrets};
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// The node kind.
pub const KIND: &str = "data.notion_query";

/// Notion's API.
pub const NOTION_API: &str = "https://api.notion.com/v1";

/// The API version every request pins.
pub const NOTION_VERSION: &str = "2025-09-03";

/// The default look-back window: a week.
pub const DEFAULT_HOURS: i64 = 24 * 7;
/// The longest window: 90 days.
pub const MAX_HOURS: i64 = 24 * 90;

/// `429`s waited out at most in one run.
pub const MAX_RETRIES: u32 = 5;
/// The longest a `Retry-After` is waited.
pub const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);

/// Rows asked for per page (Notion's most).
const PAGE_SIZE: usize = 100;
/// Pages read at most (2 000 rows); past that the read is incomplete.
const MAX_PAGES: usize = 20;
/// Search pages the data source picker reads at most.
const MAX_SEARCH_PAGES: usize = 10;
const TIMEOUT: Duration = Duration::from_secs(30);

/// The API this machine reads Notion from: `MINICODER_NOTION_API` if set
/// (a local stand-in for demos and tests), else [`NOTION_API`].
pub fn api_from_env() -> String {
    std::env::var("MINICODER_NOTION_API")
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| NOTION_API.into())
}

/// The host of an API base URL.
pub fn api_host(api: &str) -> String {
    crate::oauth::host_of(api)
}

/// What a Notion connection stores as its value: the integration token,
/// and who Notion said it is when it was saved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Token {
    pub token: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub bot_id: String,
    pub bot_name: String,
}

impl Token {
    /// A stored value: the JSON **Connect Notion** saves, or a bare token.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        match serde_json::from_str::<Self>(value) {
            Ok(t) if !t.token.is_empty() => Some(t),
            Ok(_) => None,
            Err(_) if !value.starts_with('{') => Some(Self {
                token: value.to_string(),
                ..Self::default()
            }),
            Err(_) => None,
        }
    }

    pub fn to_value(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The workspace as Settings shows it: `Acme · MiniCoder`.
    pub fn account(&self) -> Option<String> {
        match (self.workspace_name.trim(), self.bot_name.trim()) {
            ("", "") => None,
            (w, "") => Some(w.to_string()),
            ("", b) => Some(b.to_string()),
            (w, b) => Some(format!("{w} · {b}")),
        }
    }
}

/// The workspace and bot a stored value was saved for, for Settings.
pub fn account_of(value: &str) -> Option<String> {
    Token::parse(value).and_then(|t| t.account())
}

/// Why Notion couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotionError {
    /// The user has to set the token again, or share the data source
    /// again: nothing saved, Notion refused the token, or the bound data
    /// source is gone. Carries the connection's id.
    Reauthorize { connection: String, message: String },
    /// Anything else: no such connection, the network, Notion down.
    Failed(String),
}

impl NotionError {
    fn message(&self) -> &str {
        match self {
            Self::Reauthorize { message, .. } | Self::Failed(message) => message,
        }
    }
}

impl std::fmt::Display for NotionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

/// Notion's answer to a failed request, for a person.
fn notion_error(status: reqwest::StatusCode, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = v["message"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| body.chars().take(160).collect());
    let hint = match status.as_u16() {
        401 => " (the token was refused)",
        403 => " (the integration may not read content)",
        404 => " (not found, or no longer shared with the integration)",
        429 => " (rate limited; try again later)",
        _ => "",
    };
    format!(
        "Notion answered {status}{hint}{}",
        if message.trim().is_empty() {
            String::new()
        } else {
            format!(": {}", message.trim())
        }
    )
}

/// A response: its status and body.
struct Answer {
    status: reqwest::StatusCode,
    text: String,
}

/// A client holding one connection's token, for Notion's API on the
/// connection's own hosts, no redirects elsewhere. Counts the `429`s it
/// waited out.
pub(crate) struct Client {
    http: reqwest::Client,
    auth: HeaderValue,
    base: String,
    retries: AtomicU32,
    max_wait: Duration,
    cancel: CancellationToken,
}

/// The connection named `name`, checked: a Notion connection allowed to go
/// to `api`'s host, and its token. The token is added to `redactor`.
pub(crate) fn sign_in(
    secrets: &Secrets,
    name: &str,
    api: &str,
    redactor: &Redactor,
) -> Result<(Connection, Token), NotionError> {
    let connection = secrets
        .connection(name)
        .map_err(|e| NotionError::Failed(e.0))?;
    if connection.kind != ConnectionKind::Notion {
        return Err(NotionError::Failed(format!(
            "connection `{name}` isn't a Notion connection; use Connect Notion in Settings → Connections"
        )));
    }
    let host = api_host(api);
    if !connection.allows(&host) {
        return Err(NotionError::Failed(format!(
            "connection `{name}` may only be sent to {}, not `{host}`",
            connection.host_allowlist.join(", ")
        )));
    }
    let token = secrets
        .value(&connection.id)
        .map_err(|e| NotionError::Failed(format!("couldn't read connection `{name}`: {e}")))?
        .and_then(|v| Token::parse(&v));
    let Some(token) = token else {
        return Err(NotionError::Reauthorize {
            connection: connection.id.clone(),
            message: format!(
                "connection `{name}` has no Notion token saved; set it again in Settings → Connections"
            ),
        });
    };
    redactor.add(&token.token);
    Ok((connection, token))
}

impl Client {
    pub(crate) fn new(
        connection: &Connection,
        token: &str,
        api: &str,
        cancel: CancellationToken,
    ) -> Result<Self, NotionError> {
        let http = super::guarded_client(vec![connection.clone()])
            .map_err(|e| NotionError::Failed(e.0))?;
        let mut auth = HeaderValue::try_from(format!("Bearer {token}")).map_err(|_| {
            NotionError::Failed(format!(
                "connection `{}`'s token isn't a valid header value; set it again",
                connection.name
            ))
        })?;
        auth.set_sensitive(true);
        Ok(Self {
            http,
            auth,
            base: api.trim_end_matches('/').to_string(),
            retries: AtomicU32::new(0),
            max_wait: MAX_RETRY_WAIT,
            cancel,
        })
    }

    pub(crate) fn with_max_wait(mut self, max_wait: Duration) -> Self {
        self.max_wait = max_wait;
        self
    }

    /// How many `429`s were waited out.
    pub(crate) fn retries(&self) -> u32 {
        self.retries.load(Ordering::Relaxed)
    }

    /// One request to `path` under the API, with `429`s waited out while
    /// the run's budget lasts.
    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, String> {
        let url = format!("{}{path}", self.base);
        loop {
            let mut request = self
                .http
                .request(method.clone(), &url)
                .header(ACCEPT, "application/json")
                .header(AUTHORIZATION, self.auth.clone())
                .header("Notion-Version", NOTION_VERSION)
                .timeout(TIMEOUT);
            if let Some(body) = body {
                request = request
                    .header(CONTENT_TYPE, "application/json")
                    .body(body.to_string());
            }
            let response = request
                .send()
                .await
                .map_err(|e| format!("Notion couldn't be reached: {}", e.without_url()))?;
            let status = response.status();
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s >= 0.0);
            let text = response
                .text()
                .await
                .map_err(|e| format!("Notion's answer couldn't be read: {}", e.without_url()))?;
            if status.as_u16() == 429 && self.retries() < MAX_RETRIES {
                self.retries.fetch_add(1, Ordering::Relaxed);
                let wait = Duration::from_secs_f64(retry_after.unwrap_or(1.0)).min(self.max_wait);
                tokio::select! {
                    _ = tokio::time::sleep(wait) => continue,
                    _ = self.cancel.cancelled() => return Err("cancelled while Notion asked to wait".into()),
                }
            }
            return Ok(Answer { status, text });
        }
    }

    /// Who the token is: `GET /users/me`.
    pub(crate) async fn me(&self) -> Result<Value, (u16, String)> {
        let a = self
            .send(reqwest::Method::GET, "/users/me", None)
            .await
            .map_err(|e| (0, e))?;
        if !a.status.is_success() {
            return Err((a.status.as_u16(), notion_error(a.status, &a.text)));
        }
        serde_json::from_str(&a.text).map_err(|_| (0, "Notion's answer wasn't JSON".to_string()))
    }
}

/// Who an integration token belongs to, as `GET /users/me` says: for
/// **Connect Notion**, before the token is saved.
pub async fn check_token(api: &str, token: &str) -> Result<Token, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("paste the integration's token".into());
    }
    // Not saved yet: only Notion's own host may receive it.
    let probe = Connection {
        id: String::new(),
        name: "notion".into(),
        kind: ConnectionKind::Notion,
        header: None,
        host_allowlist: vec![api_host(api)],
    };
    let client =
        Client::new(&probe, token, api, CancellationToken::new()).map_err(|e| e.to_string())?;
    let me = client.me().await.map_err(|(status, e)| {
        if status == 401 {
            format!("Notion refused this token; copy it again from the integration's Configuration tab ({e})")
        } else {
            e
        }
    })?;
    let bot = &me["bot"];
    let text = |v: &Value| v.as_str().unwrap_or_default().trim().to_string();
    if me["type"].as_str() != Some("bot") {
        return Err(
            "this token isn't an integration's; create an internal integration and copy its token"
                .into(),
        );
    }
    Ok(Token {
        token: token.to_string(),
        workspace_id: text(&bot["workspace_id"]),
        workspace_name: text(&bot["workspace_name"]),
        bot_id: text(&me["id"]),
        bot_name: text(&me["name"]),
    })
}

/// Text from Notion's rich text array, plain.
fn plain_text(items: &Value) -> String {
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            t["plain_text"]
                .as_str()
                .or_else(|| t["text"]["content"].as_str())
        })
        .collect()
}

/// A property's value, plain: text for title, rich text, select, status,
/// date, URL, email and phone; a list for multi-select and people; a bool
/// or number for checkbox and number. `None` for types not read yet.
fn property_value(p: &Value) -> Option<Value> {
    let ty = p["type"].as_str()?;
    let v = &p[ty];
    Some(match ty {
        "title" | "rich_text" => json!(plain_text(v)),
        "select" | "status" => v["name"].as_str().map_or(Value::Null, |n| json!(n)),
        "multi_select" => json!(
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o["name"].as_str())
                .collect::<Vec<_>>()
        ),
        "people" => json!(
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|u| u["name"].as_str().or_else(|| u["id"].as_str()))
                .collect::<Vec<_>>()
        ),
        "date" => match (v["start"].as_str(), v["end"].as_str()) {
            (Some(s), Some(e)) => json!(format!("{s} → {e}")),
            (Some(s), None) => json!(s),
            _ => Value::Null,
        },
        "checkbox" => json!(v.as_bool().unwrap_or(false)),
        "number" => v.clone(),
        "url" | "email" | "phone_number" => v.as_str().map_or(Value::Null, |s| json!(s)),
        _ => return None,
    })
}

/// A page's title and its properties, flattened. An empty title is `""`.
pub fn flatten(properties: &Value) -> (String, Map<String, Value>) {
    let mut title = String::new();
    let mut out = Map::new();
    for (name, p) in properties.as_object().into_iter().flatten() {
        if p["type"] == "title" {
            title = plain_text(&p["title"]);
        }
        if let Some(v) = property_value(p) {
            out.insert(name.clone(), v);
        }
    }
    (title, out)
}

/// A link Notion gave, if it's an https URL.
fn safe_link(link: &str) -> Option<String> {
    let url = reqwest::Url::parse(link).ok()?;
    (url.scheme() == "https").then(|| url.to_string())
}

/// One page, as the node reports it.
pub fn row(page: &Value) -> Value {
    let (title, properties) = flatten(&page["properties"]);
    json!({
        "id": page["id"],
        "title": title,
        "url": page["url"].as_str().and_then(safe_link),
        "lastEdited": page["last_edited_time"],
        "properties": properties,
    })
}

/// A Notion id: a UUID, with or without dashes, so it can't carry a
/// template, a path or a query.
pub fn valid_id(id: &str) -> bool {
    let hex = id.bytes().filter(|b| b.is_ascii_hexdigit()).count();
    hex == 32 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') && id.len() <= 36
}

/// The same id written either way.
fn same_id(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.replace('-', "").to_ascii_lowercase();
    norm(a) == norm(b)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotionQueryConfig {
    /// The connection to read with, by name.
    pub connection: String,
    /// The workspace the data source was picked in (its id); a connection
    /// now in another workspace is refused.
    pub workspace: String,
    /// The workspace's name, for showing.
    pub workspace_name: String,
    /// The data source's id, as the picker chose it.
    pub data_source: String,
    /// The data source's name, for showing.
    pub data_source_name: String,
    /// How far back to look, in hours, by last edit.
    pub hours: i64,
}

impl Default for NotionQueryConfig {
    fn default() -> Self {
        Self {
            connection: String::new(),
            workspace: String::new(),
            workspace_name: String::new(),
            data_source: String::new(),
            data_source_name: String::new(),
            hours: DEFAULT_HOURS,
        }
    }
}

/// What a read is bound to, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub connection: String,
    pub workspace: String,
    pub workspace_name: String,
    pub data_source: String,
    pub data_source_name: String,
    pub hours: i64,
}

/// The config's binding, checked. Shared with publishing, which shows it.
pub fn binding(config: &Value) -> Result<Binding, String> {
    let c: NotionQueryConfig = serde_json::from_value(config.clone()).map_err(|e| e.to_string())?;
    let connection = c.connection.trim();
    if connection.is_empty() {
        return Err("choose the Notion connection to read with".into());
    }
    if [&c.connection, &c.workspace, &c.data_source]
        .iter()
        .any(|v| v.contains("{{") || v.contains("{%"))
    {
        return Err(
            "the connection and database are fixed when the routine is published; they can't be templates"
                .into(),
        );
    }
    let data_source = c.data_source.trim();
    if data_source.is_empty() {
        return Err("choose a database".into());
    }
    if !valid_id(data_source) {
        return Err(format!(
            "`{data_source}` isn't a Notion data source id; pick the database again"
        ));
    }
    if !(1..=MAX_HOURS).contains(&c.hours) {
        return Err(format!("look back between 1 and {MAX_HOURS} hours"));
    }
    Ok(Binding {
        connection: connection.to_string(),
        workspace: c.workspace.trim().to_string(),
        workspace_name: c.workspace_name.trim().to_string(),
        data_source: data_source.to_string(),
        data_source_name: Some(c.data_source_name.trim())
            .filter(|n| !n.is_empty())
            .unwrap_or(data_source)
            .to_string(),
        hours: c.hours,
    })
}

/// What a read returned.
pub struct Read {
    pub rows: Vec<Value>,
    pub pages: usize,
    /// Why the read stopped early, if it did.
    pub error: Option<String>,
    /// Notion refused the token (`401`) or no longer finds the data source
    /// (`404`).
    pub refused: bool,
}

impl Client {
    /// The data source's pages edited at or after `since`, latest first.
    pub(crate) async fn query(&self, data_source: &str, since: &str) -> Read {
        let mut read = Read {
            rows: Vec::new(),
            pages: 0,
            error: None,
            refused: false,
        };
        let path = format!("/data_sources/{data_source}/query");
        let mut cursor: Option<String> = None;
        for page in 1..=MAX_PAGES {
            let mut body = json!({
                "filter": {
                    "timestamp": "last_edited_time",
                    "last_edited_time": { "on_or_after": since },
                },
                "sorts": [{ "timestamp": "last_edited_time", "direction": "descending" }],
                "page_size": PAGE_SIZE,
            });
            if let Some(c) = &cursor {
                body["start_cursor"] = json!(c);
            }
            let a = match self.send(reqwest::Method::POST, &path, Some(&body)).await {
                Ok(a) => a,
                Err(e) => {
                    read.error = Some(format!("Page {page} failed: {e}"));
                    return read;
                }
            };
            if !a.status.is_success() {
                read.refused = matches!(a.status.as_u16(), 401 | 404);
                read.error = Some(format!(
                    "Page {page} failed: {}",
                    notion_error(a.status, &a.text)
                ));
                return read;
            }
            let Ok(v) = serde_json::from_str::<Value>(&a.text) else {
                read.error = Some(format!("Page {page} failed: Notion's answer wasn't JSON"));
                return read;
            };
            let Some(items) = v["results"].as_array() else {
                read.error = Some(format!(
                    "Page {page} failed: Notion's answer had no results list"
                ));
                return read;
            };
            read.pages = page;
            read.rows.extend(
                items
                    .iter()
                    .filter(|p| p["object"] == "page")
                    // Only this data source's pages.
                    .filter(|p| {
                        p["parent"]["data_source_id"]
                            .as_str()
                            .is_none_or(|id| same_id(id, data_source))
                    })
                    .map(row),
            );
            match (v["has_more"].as_bool(), v["next_cursor"].as_str()) {
                (Some(true), Some(next)) if !next.is_empty() && next.len() <= 1024 => {
                    cursor = Some(next.to_string());
                }
                _ => return read,
            }
        }
        read.error = Some(format!(
            "Stopped after {MAX_PAGES} pages ({} rows); shorten the time window",
            read.rows.len()
        ));
        read
    }
}

/// A data source the token can reach, as the picker shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSource {
    pub id: String,
    pub name: String,
    /// The database it belongs to, if Notion said.
    pub database: String,
    pub url: Option<String>,
}

/// The data sources a picker offers, and the workspace they're in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSources {
    pub workspace: String,
    pub workspace_name: String,
    pub data_sources: Vec<DataSource>,
}

/// Lists the data sources the connection's token can reach (`POST
/// /search` filtered to data sources), for the picker.
pub async fn data_sources(
    api: &str,
    secrets: &Secrets,
    connection: &str,
) -> Result<DataSources, NotionError> {
    let redactor = Redactor::default();
    let (c, token) = sign_in(secrets, connection, api, &redactor)?;
    let client = Client::new(&c, &token.token, api, CancellationToken::new())?;
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_SEARCH_PAGES {
        let mut body = json!({
            "filter": { "property": "object", "value": "data_source" },
            "page_size": PAGE_SIZE,
        });
        if let Some(cur) = &cursor {
            body["start_cursor"] = json!(cur);
        }
        let a = client
            .send(reqwest::Method::POST, "/search", Some(&body))
            .await
            .map_err(NotionError::Failed)?;
        if a.status.as_u16() == 401 {
            return Err(NotionError::Reauthorize {
                connection: c.id.clone(),
                message: notion_error(a.status, &a.text),
            });
        }
        if !a.status.is_success() {
            return Err(NotionError::Failed(notion_error(a.status, &a.text)));
        }
        let v: Value = serde_json::from_str(&a.text)
            .map_err(|_| NotionError::Failed("Notion's answer wasn't JSON".into()))?;
        for d in v["results"].as_array().into_iter().flatten() {
            let Some(id) = d["id"].as_str().filter(|id| valid_id(id)) else {
                continue;
            };
            if d["object"] != "data_source" || out.iter().any(|x: &DataSource| x.id == id) {
                continue;
            }
            let name = plain_text(&d["title"]);
            out.push(DataSource {
                id: id.to_string(),
                name: if name.trim().is_empty() {
                    "Untitled".into()
                } else {
                    name.trim().to_string()
                },
                database: plain_text(&d["database_parent"]["title"]),
                url: d["url"].as_str().and_then(safe_link),
            });
        }
        match (v["has_more"].as_bool(), v["next_cursor"].as_str()) {
            (Some(true), Some(next)) if !next.is_empty() => cursor = Some(next.to_string()),
            _ => break,
        }
    }
    out.sort_by_key(|d| d.name.to_lowercase());
    Ok(DataSources {
        workspace: token.workspace_id,
        workspace_name: token.workspace_name,
        data_sources: out,
    })
}

/// Text from Notion, safe in a Markdown line: one line, no link brackets.
fn plain(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['[', ']', '*', '_', '`', '<', '>'], "")
}

fn when(t: &str) -> String {
    DateTime::parse_from_rfc3339(t)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%b %-d, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| t.to_string())
}

/// The rows as Markdown, for a Display node.
pub fn markdown(
    name: &str,
    hours: i64,
    since: &str,
    rows: &[Value],
    complete: bool,
    error: Option<&str>,
) -> String {
    let mut text = String::new();
    if !complete {
        text.push_str(&format!(
            "> **Incomplete read.** {}\n\n",
            error.unwrap_or("The read stopped early.")
        ));
    }
    let window = if hours % 24 == 0 {
        let days = hours / 24;
        format!("{days} day{}", if days == 1 { "" } else { "s" })
    } else {
        format!("{hours} hour{}", if hours == 1 { "" } else { "s" })
    };
    let name = plain(name);
    if rows.is_empty() && complete {
        text.push_str(&format!(
            "**No entries** in **{name}** were edited in the last {window} (since {}).\n",
            when(since)
        ));
        return text;
    }
    let n = rows.len();
    text.push_str(&format!(
        "**{n} entr{}** in **{name}** · edited in the last {window} (since {}){}\n\n",
        if n == 1 { "y" } else { "ies" },
        when(since),
        if complete { "" } else { " (so far)" },
    ));
    for r in rows {
        let title = plain(r["title"].as_str().unwrap_or_default());
        let title = if title.is_empty() {
            "(untitled)".to_string()
        } else {
            title
        };
        let title = match r["url"].as_str() {
            Some(link) => format!("[{title}]({link})"),
            None => title,
        };
        // A few short labels: status, select and multi-select values.
        let labels: Vec<String> = r["properties"]
            .as_object()
            .into_iter()
            .flat_map(|p| p.values())
            .filter_map(|v| v.as_str())
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 24
                    && !s.contains("://")
                    && Some(*s) != r["title"].as_str()
                    && !looks_like_time(s)
            })
            .take(3)
            .map(plain)
            .collect();
        text.push_str(&format!(
            "- {title}{} · edited {}\n",
            if labels.is_empty() {
                String::new()
            } else {
                format!(" · {}", labels.join(" · "))
            },
            when(r["lastEdited"].as_str().unwrap_or_default())
        ));
    }
    text
}

fn looks_like_time(s: &str) -> bool {
    s.len() >= 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-'
}

/// Reads one data source's recently edited pages.
pub struct NotionQuery {
    secrets: Secrets,
    api: String,
    max_wait: Duration,
}

impl NotionQuery {
    pub fn new(secrets: Secrets, api: impl Into<String>) -> Self {
        Self {
            secrets,
            api: api.into(),
            max_wait: MAX_RETRY_WAIT,
        }
    }

    /// Caps each `Retry-After` wait (tests).
    pub fn with_max_wait(mut self, max_wait: Duration) -> Self {
        self.max_wait = max_wait;
        self
    }
}

fn reauthorize(ctx: &NodeContext, e: NotionError) -> NodeError {
    match e {
        NotionError::Reauthorize {
            connection,
            message,
        } => {
            ctx.fault(flow_core::Fault::reauthorize(connection));
            NodeError(message)
        }
        NotionError::Failed(message) => NodeError(message),
    }
}

#[async_trait]
impl NodeExecutor for NotionQuery {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        // The input is never read: the request comes from the config alone.
        let b = binding(config).map_err(NodeError)?;
        let (connection, token) = sign_in(&self.secrets, &b.connection, &self.api, &ctx.redactor)
            .map_err(|e| reauthorize(ctx, e))?;
        if !b.workspace.is_empty()
            && !token.workspace_id.is_empty()
            && !same_id(&b.workspace, &token.workspace_id)
        {
            return Err(NodeError(format!(
                "connection `{}` is now for workspace {}, but this step reads {} in {}; pick the database again",
                b.connection,
                Some(token.workspace_name.as_str())
                    .filter(|n| !n.is_empty())
                    .unwrap_or(&token.workspace_id),
                b.data_source_name,
                Some(b.workspace_name.as_str())
                    .filter(|n| !n.is_empty())
                    .unwrap_or(&b.workspace),
            )));
        }
        let client = Client::new(&connection, &token.token, &self.api, ctx.cancel.clone())
            .map_err(|e| reauthorize(ctx, e))?
            .with_max_wait(self.max_wait);
        let until = Utc::now();
        let since = (until - chrono::Duration::hours(b.hours))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let read = client.query(&b.data_source, &since).await;
        if client.retries() > 0 {
            ctx.log(format!("Notion asked to wait {} time(s)", client.retries()));
        }
        if read.refused {
            ctx.fault(flow_core::Fault::reauthorize(connection.id.clone()));
            return Err(NodeError(format!(
                "Notion refused connection `{}` or no longer shares {} with it; set the token again or share the database with the integration ({})",
                b.connection,
                b.data_source_name,
                read.error.as_deref().unwrap_or("401")
            )));
        }
        if read.pages == 0 {
            // Nothing was read: a failure, never an empty database.
            return Err(NodeError(format!(
                "Couldn't read {}: {}",
                b.data_source_name,
                read.error.as_deref().unwrap_or("no answer")
            )));
        }
        let complete = read.error.is_none();
        let text = markdown(
            &b.data_source_name,
            b.hours,
            &since,
            &read.rows,
            complete,
            read.error.as_deref(),
        );
        Ok(out(
            "out",
            json!({
                "workspace": Some(token.workspace_name.as_str()).filter(|n| !n.is_empty()).unwrap_or(&b.workspace_name),
                "dataSource": b.data_source,
                "dataSourceName": b.data_source_name,
                "window": {
                    "hours": b.hours,
                    "since": since,
                    "until": until.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                },
                "complete": complete,
                "error": read.error,
                "pages": read.pages,
                "retries": client.retries(),
                "count": read.rows.len(),
                "rows": read.rows,
                "markdown": text,
            }),
        ))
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
                    "Read Notion database",
                    Data,
                    "Recently edited pages in one Notion database",
                    "database",
                ),
                vec![port("in", "Start", Any)],
                vec![port("out", "Rows", Object)],
            ),
            vec![
                (
                    "connection",
                    about(
                        placeholder(text("Connection", "", Some("connection")), "Choose"),
                        "A Notion connection (Settings → Connections → Connect Notion). It reaches only the pages shared with the integration; this step reads only the database below, and never page bodies.",
                    ),
                ),
                (
                    "dataSource",
                    about(
                        placeholder(text("Database", "", Some("notion_data_source")), "Pick a database"),
                        "Fixed when the routine is published: nothing a run receives can change which database is read.",
                    ),
                ),
                ("dataSourceName", hidden(text("Database name", "", None))),
                ("workspace", hidden(text("Workspace", "", None))),
                ("workspaceName", hidden(text("Workspace name", "", None))),
                (
                    "hours",
                    about(
                        integer("Look back (hours)", 1, MAX_HOURS, DEFAULT_HOURS),
                        "Pages edited in this window, latest first.",
                    ),
                ),
            ],
        )
        .summary("dataSourceName"),
        |deps| Arc::new(NotionQuery::new(deps.secrets.clone(), deps.notion_api.clone())),
    )]
}

#[cfg(test)]
mod tests;
