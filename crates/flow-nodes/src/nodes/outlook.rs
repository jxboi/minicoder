//! **Read Outlook folder** (docs/EMAIL-CONNECTOR-PLAN.md, Phase 1).
//!
//! Reads one Outlook folder's recent messages with a connection made by
//! **Connect Outlook**, and groups them by conversation, latest activity
//! first. Only metadata is asked for (sender, subject, time, conversation
//! and a link to Outlook), with the Mail.ReadBasic permission: never
//! bodies.
//!
//! Microsoft grants the connection the whole mailbox; this node is what
//! keeps a routine to one folder. The connection, the account and the
//! folder's id are fixed in the config, never templates, so nothing a run
//! receives can point the read elsewhere. Pages after the first are
//! followed only when Graph's `@odata.nextLink` names the same folder's
//! messages on the same Graph host.
//!
//! An empty folder and a failed read look different: a read that gets
//! nothing at all fails the step (and a refused sign-in also reports a
//! `reauthorize` fault for Inbox), while a page that fails after others
//! worked keeps what came before with `complete: false`.
//!
//! With **Catch up since the last run** (Phase 2) the node follows the
//! folder with a delta query instead and shows only what changed since the
//! published routine's last successful run; see [`sync`].
//!
//! With **What needs a reply?** (Phase 3a) the node also reads the text of
//! the messages it shows and asks the configured model which conversations
//! may need a reply; see [`triage`]. That needs a connection allowed to
//! read message text (Mail.Read), and only the picks and short quotes go
//! into the output.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use flow_ai::Ai;
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde::Deserialize;
use serde_json::{Value, json};

use super::mail::{self, enc, plain, safe_link, triage, when};
pub use super::mail::{conversations, markdown};
use super::out;
use crate::checkpoints::{Checkpoints, NoCheckpoints};
use crate::oauth::{Microsoft, Provider, SignInError};
use crate::secrets::{Redactor, Secrets};
use crate::{NodeContext, NodeError, NodeExecutor, Ports, RunPolicy};

/// The node kind.
pub const KIND: &str = "data.outlook_mail";

/// The default time window.
pub const DEFAULT_HOURS: i64 = 24;
/// The longest window: 30 days.
pub const MAX_HOURS: i64 = 24 * 30;

/// Messages asked for per page.
const PAGE_SIZE: usize = 50;
/// Pages read at most (1 000 messages); past that the read is incomplete.
const MAX_PAGES: usize = 20;
const TIMEOUT: Duration = Duration::from_secs(30);

/// What Graph returns of each message: metadata only.
const SELECT: &str = "id,subject,from,receivedDateTime,conversationId,webLink,isRead";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutlookMailConfig {
    /// The connection to read with, by name.
    pub connection: String,
    /// The account the folder was picked in; a connection now signed in as
    /// someone else is refused.
    pub account: String,
    /// The folder's id, as the folder picker chose it.
    pub folder: String,
    /// The folder's name, for showing.
    pub folder_name: String,
    /// How far back to look, in hours. With `catch_up`, the first sync's
    /// window and how long the folder's state remembers a message.
    pub hours: i64,
    /// Show only what's new since the routine's last successful run
    /// (Phase 2), following the folder with a delta query.
    pub catch_up: bool,
    /// **What needs a reply?** (Phase 3a): read the shown messages' text
    /// and mark the conversations that may need a reply.
    pub replies: bool,
}

impl Default for OutlookMailConfig {
    fn default() -> Self {
        Self {
            connection: String::new(),
            account: String::new(),
            folder: String::new(),
            folder_name: String::new(),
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
    pub folder: String,
    pub folder_name: String,
    pub hours: i64,
    pub catch_up: bool,
}

/// A folder id: letters, digits, `-`, `_` and `=` (Graph's URL-safe ids,
/// or a well-known name such as `inbox`), so it can't carry a template, a
/// path or a query.
pub fn valid_folder(id: &str) -> bool {
    mail::valid_id(id)
}

/// The config's binding, checked. Shared with publishing, which shows it.
pub fn binding(config: &Value) -> Result<Binding, String> {
    let c: OutlookMailConfig = serde_json::from_value(config.clone()).map_err(|e| e.to_string())?;
    let connection = c.connection.trim();
    if connection.is_empty() {
        return Err("choose the Outlook connection to read with".into());
    }
    if connection.contains("{{") || c.folder.contains("{{") || c.account.contains("{{") {
        return Err(
            "the connection and folder are fixed when the routine is published; they can't be templates"
                .into(),
        );
    }
    let folder = c.folder.trim();
    if folder.is_empty() {
        return Err("choose a folder".into());
    }
    if !valid_folder(folder) {
        return Err(format!(
            "`{folder}` isn't an Outlook folder id; pick the folder again"
        ));
    }
    if !(1..=MAX_HOURS).contains(&c.hours) {
        return Err(format!("look back between 1 and {MAX_HOURS} hours"));
    }
    Ok(Binding {
        connection: connection.to_string(),
        account: c.account.trim().to_string(),
        folder: folder.to_string(),
        folder_name: Some(c.folder_name.trim())
            .filter(|n| !n.is_empty())
            .unwrap_or(folder)
            .to_string(),
        hours: c.hours,
        catch_up: c.catch_up,
    })
}

/// One message, as the node reports it.
fn message(item: &Value) -> Value {
    let from = &item["from"]["emailAddress"];
    json!({
        "id": item["id"],
        "conversationId": item["conversationId"],
        "subject": item["subject"].as_str().unwrap_or_default(),
        "from": {
            "name": from["name"].as_str().unwrap_or_default(),
            "address": from["address"].as_str().unwrap_or_default(),
        },
        "received": item["receivedDateTime"],
        "isRead": item["isRead"].as_bool().unwrap_or(false),
        "link": item["webLink"].as_str().and_then(safe_link),
    })
}

/// Graph's answer to a failed request, for a person.
fn graph_error(status: reqwest::StatusCode, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = v["error"]["message"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| body.chars().take(160).collect());
    let hint = match status.as_u16() {
        401 => " (the sign-in was refused)",
        403 => " (the connection may not read this mailbox)",
        404 => " (the folder was deleted or moved, or this account can't see it)",
        429 => " (throttled; try again later)",
        _ => "",
    };
    format!(
        "Outlook answered {status}{hint}{}",
        if message.trim().is_empty() {
            String::new()
        } else {
            format!(": {}", message.trim())
        }
    )
}

/// A signed-in Graph client: the connection's token on the connection's
/// own hosts, no redirects elsewhere.
pub(crate) struct Graph {
    client: reqwest::Client,
    token: String,
    base: String,
}

impl Graph {
    pub(crate) async fn sign_in(
        ms: &Microsoft,
        secrets: &Secrets,
        connection: &str,
        redactor: &Redactor,
    ) -> Result<(Self, crate::oauth::Session), SignInError> {
        let session = ms.access_token(secrets, connection, redactor).await?;
        let client = super::guarded_client(vec![session.connection.clone()])
            .map_err(|e| SignInError::Failed(e.0))?;
        Ok((
            Self {
                client,
                token: session.token.clone(),
                base: ms.graph.trim_end_matches('/').to_string(),
            },
            session,
        ))
    }

    pub(crate) async fn renew(
        ms: &Microsoft,
        secrets: &Secrets,
        connection: &str,
        redactor: &Redactor,
        refused: &str,
    ) -> Result<(Self, crate::oauth::Session), SignInError> {
        let session = ms.renew(secrets, connection, redactor, refused).await?;
        let client = super::guarded_client(vec![session.connection.clone()])
            .map_err(|e| SignInError::Failed(e.0))?;
        Ok((
            Self {
                client,
                token: session.token.clone(),
                base: ms.graph.trim_end_matches('/').to_string(),
            },
            session,
        ))
    }

    pub(crate) async fn get(&self, url: &str) -> Result<(reqwest::StatusCode, String), String> {
        self.request(url, None).await.map(|a| (a.status, a.text))
    }

    /// A GET with immutable ids and, when given, Graph's page size
    /// (`odata.maxpagesize`, for delta queries, which ignore `$top`).
    pub(crate) async fn request(
        &self,
        url: &str,
        page_size: Option<usize>,
    ) -> Result<Answer, String> {
        let prefer = match page_size {
            Some(n) => format!("IdType=\"ImmutableId\", odata.maxpagesize={n}"),
            None => "IdType=\"ImmutableId\"".to_string(),
        };
        let response = self
            .client
            .get(url)
            .header(ACCEPT, "application/json")
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header("prefer", prefer)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("Outlook couldn't be reached: {}", e.without_url()))?;
        let status = response.status();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let text = response
            .text()
            .await
            .map_err(|e| format!("Outlook's answer couldn't be read: {}", e.without_url()))?;
        Ok(Answer {
            status,
            text,
            retry_after,
        })
    }

    /// Whether `next` is a further page of this folder's messages on this
    /// Graph host, so a response can't send the token elsewhere.
    fn same_folder(&self, next: &str, folder: &str) -> bool {
        self.folder_link(next, folder, "messages")
    }

    /// Whether `link` is on this Graph host and names `folder`'s `rest`
    /// (`messages`, `messages/delta`): `…/me/mailFolders/{folder}/{rest}`,
    /// or the `mailFolders('{folder}')` form Graph also returns.
    pub(crate) fn folder_link(&self, link: &str, folder: &str, rest: &str) -> bool {
        let (Ok(base), Ok(link)) = (reqwest::Url::parse(&self.base), reqwest::Url::parse(link))
        else {
            return false;
        };
        if link.scheme() != base.scheme()
            || link.host_str() != base.host_str()
            || link.port_or_known_default() != base.port_or_known_default()
        {
            return false;
        }
        let path = percent_decode(link.path());
        let Some(path) = strip_prefix_ignore_case(&path, base.path().trim_end_matches('/')) else {
            return false;
        };
        let Some(path) = strip_prefix_ignore_case(path, "/me/mailFolders") else {
            return false;
        };
        let Some(path) = path
            .strip_prefix(&format!("/{folder}/"))
            .or_else(|| path.strip_prefix(&format!("('{folder}')/")))
        else {
            return false;
        };
        path.eq_ignore_ascii_case(rest)
    }
}

/// A response: its status, body and `Retry-After` (seconds), if any.
pub(crate) struct Answer {
    pub status: reqwest::StatusCode,
    pub text: String,
    pub retry_after: Option<u64>,
}

fn strip_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    (s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix))
    .then(|| &s[prefix.len()..])
}

/// A URL path with `%XX` escapes decoded (invalid ones kept as they are).
fn percent_decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads message text from the bound folder, for **What needs a reply?**.
struct FolderText<'a> {
    graph: &'a Graph,
    folder: &'a str,
    may_read: bool,
}

#[async_trait]
impl triage::MailText for FolderText<'_> {
    fn service(&self) -> &'static str {
        "Outlook"
    }

    fn may_read_text(&self) -> bool {
        self.may_read
    }

    /// The new text of one of the folder's messages (what it adds to the
    /// conversation, without the quoted history), as plain text: Graph's
    /// `uniqueBody`. Only from the bound folder: a message elsewhere is a
    /// 404.
    async fn text(&self, id: &str) -> Result<String, (u16, String)> {
        if !valid_folder(id) {
            return Err((0, "an unusual message id".into()));
        }
        let url = format!(
            "{}/me/mailFolders/{}/messages/{id}?$select=id,uniqueBody,bodyPreview",
            self.graph.base, self.folder
        );
        let response = self
            .graph
            .client
            .get(&url)
            .header(ACCEPT, "application/json")
            .header(AUTHORIZATION, format!("Bearer {}", self.graph.token))
            .header(
                "prefer",
                "IdType=\"ImmutableId\", outlook.body-content-type=\"text\"",
            )
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                (
                    0,
                    format!("Outlook couldn't be reached: {}", e.without_url()),
                )
            })?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err((status.as_u16(), graph_error(status, &text)));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| (0, "Outlook's answer wasn't JSON".to_string()))?;
        let body = v["uniqueBody"]["content"]
            .as_str()
            .filter(|t| !t.trim().is_empty())
            .or_else(|| v["bodyPreview"].as_str())
            .unwrap_or_default();
        Ok(triage::squash(body))
    }
}

/// What a read returned.
pub struct Read {
    pub messages: Vec<Value>,
    pub pages: usize,
    /// Why the read stopped early, if it did.
    pub error: Option<String>,
    /// Graph refused the token (401).
    pub refused: bool,
}

impl Graph {
    /// The folder's messages received at or after `since`, newest first.
    pub(crate) async fn messages(&self, folder: &str, since: &str) -> Read {
        let mut read = Read {
            messages: Vec::new(),
            pages: 0,
            error: None,
            refused: false,
        };
        let mut url = format!(
            "{}/me/mailFolders/{folder}/messages?$select={}&$filter={}&$orderby={}&$top={PAGE_SIZE}",
            self.base,
            enc(SELECT),
            enc(&format!("receivedDateTime ge {since}")),
            enc("receivedDateTime desc"),
        );
        for page in 1..=MAX_PAGES {
            let (status, text) = match self.get(&url).await {
                Ok(r) => r,
                Err(e) => {
                    read.error = Some(format!("Page {page} failed: {e}"));
                    return read;
                }
            };
            if !status.is_success() {
                read.refused = status.as_u16() == 401;
                read.error = Some(format!(
                    "Page {page} failed: {}",
                    graph_error(status, &text)
                ));
                return read;
            }
            let Ok(v) = serde_json::from_str::<Value>(&text) else {
                read.error = Some(format!("Page {page} failed: Outlook's answer wasn't JSON"));
                return read;
            };
            let Some(items) = v["value"].as_array() else {
                read.error = Some(format!(
                    "Page {page} failed: Outlook's answer had no messages list"
                ));
                return read;
            };
            read.pages = page;
            read.messages.extend(items.iter().map(message));
            match v["@odata.nextLink"].as_str() {
                None => return read,
                Some(next) if self.same_folder(next, folder) => url = next.to_string(),
                Some(_) => {
                    read.error = Some(format!(
                        "Page {page}'s next page pointed outside this folder; stopped there"
                    ));
                    return read;
                }
            }
        }
        read.error = Some(format!(
            "Stopped after {MAX_PAGES} pages ({} messages); shorten the time window",
            read.messages.len()
        ));
        read
    }
}

/// A mail folder, as the folder picker shows it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    /// Parent names and this one, e.g. `Inbox / Customer Support`.
    pub path: String,
    pub total: i64,
    pub unread: i64,
}

/// The folders a picker offers.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folders {
    pub account: String,
    pub folders: Vec<Folder>,
}

/// How deep the picker looks for subfolders.
const FOLDER_DEPTH: usize = 4;
/// Folders listed at most.
const MAX_FOLDERS: usize = 500;

pub struct InboxFolder {
    pub account: String,
    pub id: String,
    pub name: String,
}

/// Resolves the mailbox's built-in Inbox to its actual folder ID and name.
pub async fn inbox(
    ms: &Microsoft,
    secrets: &Secrets,
    connection: &str,
) -> Result<InboxFolder, SignInError> {
    let (graph, session) = Graph::sign_in(ms, secrets, connection, &Redactor::default()).await?;
    let url = format!("{}/me/mailFolders/inbox?$select=id,displayName", graph.base);
    let (status, text) = graph.get(&url).await.map_err(SignInError::Failed)?;
    if !status.is_success() {
        return Err(SignInError::Failed(graph_error(status, &text)));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| SignInError::Failed("Outlook's answer wasn't JSON".into()))?;
    let folder = value["id"].as_str().filter(|id| valid_folder(id));
    let (Some(id), Some(name)) = (folder, value["displayName"].as_str()) else {
        return Err(SignInError::Failed(
            "Outlook didn't identify the Inbox".into(),
        ));
    };
    Ok(InboxFolder {
        account: session.grant.account,
        id: id.into(),
        name: name.into(),
    })
}

/// Lists the mailbox's folders (and subfolders, a few levels down) for the
/// folder picker.
pub async fn folders(
    ms: &Microsoft,
    secrets: &Secrets,
    connection: &str,
) -> Result<Folders, SignInError> {
    let redactor = Redactor::default();
    let (graph, session) = Graph::sign_in(ms, secrets, connection, &redactor).await?;
    let mut out = Vec::new();
    // (url, parent path, depth)
    let mut queue = vec![(
        format!(
            "{}/me/mailFolders?$top=100&$select=id,displayName,totalItemCount,unreadItemCount,childFolderCount",
            graph.base
        ),
        String::new(),
        0usize,
    )];
    while let Some((url, parent, depth)) = queue.pop() {
        let (status, text) = graph.get(&url).await.map_err(SignInError::Failed)?;
        if status.as_u16() == 401 {
            return Err(SignInError::Reauthorize {
                connection: session.connection.id.clone(),
                message: graph_error(status, &text),
            });
        }
        if !status.is_success() {
            return Err(SignInError::Failed(graph_error(status, &text)));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| SignInError::Failed("Outlook's answer wasn't JSON".into()))?;
        for f in v["value"].as_array().into_iter().flatten() {
            let (Some(id), Some(name)) = (f["id"].as_str(), f["displayName"].as_str()) else {
                continue;
            };
            if !valid_folder(id) || out.len() >= MAX_FOLDERS {
                continue;
            }
            let path = if parent.is_empty() {
                name.to_string()
            } else {
                format!("{parent} / {name}")
            };
            if f["childFolderCount"].as_i64().unwrap_or(0) > 0 && depth + 1 < FOLDER_DEPTH {
                queue.push((
                    format!(
                        "{}/me/mailFolders/{id}/childFolders?$top=100&$select=id,displayName,totalItemCount,unreadItemCount,childFolderCount",
                        graph.base
                    ),
                    path.clone(),
                    depth + 1,
                ));
            }
            out.push(Folder {
                id: id.to_string(),
                name: name.to_string(),
                path,
                total: f["totalItemCount"].as_i64().unwrap_or(0),
                unread: f["unreadItemCount"].as_i64().unwrap_or(0),
            });
        }
        if let Some(next) = v["@odata.nextLink"].as_str()
            && reqwest::Url::parse(next)
                .ok()
                .and_then(|u| u.host_str().map(String::from))
                == reqwest::Url::parse(&graph.base)
                    .ok()
                    .and_then(|u| u.host_str().map(String::from))
        {
            queue.push((next.to_string(), parent, depth));
        }
    }
    out.sort_by_key(|f| f.path.to_lowercase());
    Ok(Folders {
        account: session.grant.account,
        folders: out,
    })
}

/// Reads one folder's recent conversations.
pub struct OutlookMail {
    secrets: Secrets,
    microsoft: Microsoft,
    checkpoints: Arc<dyn Checkpoints>,
    /// The models **What needs a reply?** asks; none by default.
    ai: Option<Arc<Ai>>,
}

impl OutlookMail {
    pub fn new(secrets: Secrets, microsoft: Microsoft) -> Self {
        Self {
            secrets,
            microsoft,
            checkpoints: Arc::new(NoCheckpoints),
            ai: None,
        }
    }

    pub fn with_ai(mut self, ai: Arc<Ai>) -> Self {
        self.ai = Some(ai);
        self
    }

    /// **What needs a reply?** on the messages a run shows, if it's on:
    /// adds `replies` to the output and the picks ahead of its digest.
    #[allow(clippy::too_many_arguments)]
    async fn replies(
        &self,
        config: &Value,
        ctx: &NodeContext,
        b: &Binding,
        graph: &Graph,
        grant: &crate::oauth::Grant,
        messages: &[Value],
        o: &mut Value,
    ) {
        if config["replies"].as_bool() != Some(true) {
            return;
        }
        let outcome = match &self.ai {
            Some(ai) => {
                let reader = FolderText {
                    graph,
                    folder: &b.folder,
                    may_read: grant.has_scope(crate::oauth::MAIL_READ),
                };
                triage::check(
                    ai,
                    ctx,
                    config,
                    &reader,
                    &grant.account,
                    &b.connection,
                    triage::Place {
                        name: &b.folder_name,
                        noun: "folder",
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
        o["markdown"] = json!(format!("{}{digest}", triage::markdown(&outcome, "folder")));
        o["replies"] = outcome.to_value();
    }

    pub fn with_checkpoints(mut self, checkpoints: Arc<dyn Checkpoints>) -> Self {
        self.checkpoints = checkpoints;
        self
    }

    /// Signs in again after Graph refused a token before it was due to
    /// expire. A refused sign-in reports a `reauthorize` fault.
    async fn renew(
        &self,
        b: &Binding,
        ctx: &NodeContext,
        refused: &str,
    ) -> Result<(Graph, crate::oauth::Session), NodeError> {
        match Graph::renew(
            &self.microsoft,
            &self.secrets,
            &b.connection,
            &ctx.redactor,
            refused,
        )
        .await
        {
            Ok(s) => Ok(s),
            Err(SignInError::Reauthorize {
                connection,
                message,
            }) => {
                ctx.fault(flow_core::Fault::reauthorize(connection));
                Err(NodeError(message))
            }
            Err(SignInError::Failed(message)) => Err(NodeError(message)),
        }
    }

    /// **Catch up since the last run**: see [`sync`].
    async fn catch_up(
        &self,
        config: &Value,
        b: &Binding,
        ctx: &NodeContext,
        graph: Graph,
        session: crate::oauth::Session,
    ) -> Result<Ports, NodeError> {
        use sync::{Kind, SyncState};

        if !crate::checkpoints::hold(&self.checkpoints, ctx, HOLD_WAIT).await {
            ctx.log("another run of this routine is still catching up on this folder; going on without waiting");
        }
        let loaded = crate::checkpoints::load(&self.checkpoints, ctx)
            .await
            .map_err(|e| NodeError(format!("Couldn't read the folder's last sync: {e}")))?;
        let account = session.grant.account.clone();
        let mut based_on = 0;
        let mut previous: Option<SyncState> = None;
        let mut fresh_because: Option<String> = None;
        if let Some((version, v)) = loaded {
            based_on = version;
            match serde_json::from_value::<SyncState>(v) {
                Ok(st) if st.folder != b.folder => {
                    fresh_because = Some(format!("the folder changed from {}", st.folder));
                }
                Ok(st) if !st.account.eq_ignore_ascii_case(&account) => {
                    fresh_because = Some(format!("the account changed from {}", st.account));
                }
                Ok(st) if !graph.same_delta(&st.delta_link, &b.folder) => {
                    fresh_because = Some("the last sync point wasn't this folder's".into());
                }
                Ok(st) => previous = Some(st),
                Err(e) => fresh_because = Some(format!("the last sync couldn't be read ({e})")),
            }
        }
        let until = Utc::now();
        let cutoff = until - chrono::Duration::hours(b.hours);
        let cutoff_text = cutoff.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let baseline = graph.delta_start(&b.folder, &cutoff_text);
        let mut kind = if previous.is_some() {
            Kind::Changes
        } else {
            Kind::Baseline
        };
        let start = previous
            .as_ref()
            .map_or(baseline.clone(), |p| p.delta_link.clone());
        let mut graph = graph;
        let mut session = session;
        let mut d = graph.delta(&start, &b.folder, &ctx.cancel).await;
        if d.refused && d.pages == 0 {
            (graph, session) = self.renew(b, ctx, &session.token).await?;
            let waited = d.waited;
            d = graph.delta(&start, &b.folder, &ctx.cancel).await;
            d.waited += waited;
        }
        let mut rebuilt_because = None;
        if d.expired && previous.is_some() {
            ctx.log(format!(
                "the last sync point expired ({}); rebuilding the folder's state",
                d.error.as_deref().unwrap_or("410")
            ));
            kind = Kind::Rebuilt;
            rebuilt_because = Some("Outlook no longer had the last sync point".to_string());
            let waited = d.waited;
            d = graph.delta(&baseline, &b.folder, &ctx.cancel).await;
            d.waited += waited;
        }
        if d.refused {
            ctx.fault(flow_core::Fault::reauthorize(session.connection.id.clone()));
            return Err(NodeError(format!(
                "Outlook refused connection `{}`; connect Outlook again in Settings → Connections ({})",
                b.connection,
                d.error.as_deref().unwrap_or("401")
            )));
        }
        if d.pages == 0 || d.expired {
            return Err(NodeError(format!(
                "Couldn't catch up on {}: {}",
                b.folder_name,
                d.error.as_deref().unwrap_or("no answer")
            )));
        }
        let since = match (&previous, kind) {
            (Some(p), Kind::Changes | Kind::Rebuilt) => p.synced_at.clone(),
            _ => cutoff_text.clone(),
        };
        let until_text = until.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let common = json!({
            "account": account,
            "folder": b.folder,
            "folderName": b.folder_name,
            "mode": "catchUp",
            "window": { "hours": b.hours, "since": since, "until": until_text },
            "pages": d.pages,
        });
        let (Some(link), None) = (d.delta_link.clone(), d.error.clone()) else {
            // Stopped early: nothing counts, nothing is committed.
            let error = d.error.unwrap_or_default();
            let mut o = common;
            o["complete"] = json!(false);
            o["error"] = json!(error);
            o["sync"] =
                json!({ "status": "kept", "reason": error, "new": 0, "removed": 0, "updated": 0 });
            o["count"] = json!(0);
            o["conversations"] = json!([]);
            o["removed"] = json!([]);
            o["checkpoint"] = Value::Null;
            o["markdown"] = json!(format!(
                "> **Couldn't catch up** on **{}**: {}. Nothing was marked as seen; the next run starts again from {}.\n",
                plain(&b.folder_name),
                plain(&error),
                when(&since)
            ));
            return Ok(out("out", o));
        };
        let applied = sync::apply(kind, previous.as_ref(), &d.items, &link, cutoff, until);
        let mut next = applied.next;
        next.account = account.clone();
        next.folder = b.folder.clone();
        let rows = conversations(&applied.new);
        let text = sync::markdown(
            &b.folder_name,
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
            "waited": d.waited,
            "tracked": next.messages.len(),
        });
        o["count"] = json!(applied.new.len());
        o["conversations"] = json!(rows);
        o["removed"] = json!(removed);
        o["markdown"] = json!(text);
        o["checkpoint"] = json!({ "basedOn": based_on, "baseline": next });
        self.replies(config, ctx, b, &graph, &session.grant, &applied.new, &mut o)
            .await;
        Ok(out("out", o))
    }
}

/// How long a run waits for another run of its routine to finish its sync
/// of the same folder.
const HOLD_WAIT: Duration = Duration::from_secs(120);

#[async_trait]
impl NodeExecutor for OutlookMail {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        // The input is never read: the request comes from the config alone.
        let b = binding(config).map_err(NodeError)?;
        let (graph, session) = match Graph::sign_in(
            &self.microsoft,
            &self.secrets,
            &b.connection,
            &ctx.redactor,
        )
        .await
        {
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
        if !b.account.is_empty()
            && !session.grant.account.is_empty()
            && !session.grant.account.eq_ignore_ascii_case(&b.account)
        {
            return Err(NodeError(format!(
                "connection `{}` is now signed in as {}, but this step reads {}'s folder; pick the folder again",
                b.connection, session.grant.account, b.account
            )));
        }
        if b.catch_up {
            return self.catch_up(config, &b, ctx, graph, session).await;
        }
        let until = Utc::now();
        let since = (until - chrono::Duration::hours(b.hours))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let mut read = graph.messages(&b.folder, &since).await;
        let (mut graph, mut session) = (graph, session);
        if read.refused && read.pages == 0 {
            // Graph turned the token down before it was due to expire:
            // renew it once, and read again.
            (graph, session) = self.renew(&b, ctx, &session.token).await?;
            read = graph.messages(&b.folder, &since).await;
        }
        if read.refused {
            ctx.fault(flow_core::Fault::reauthorize(session.connection.id.clone()));
            return Err(NodeError(format!(
                "Outlook refused connection `{}`; connect Outlook again in Settings → Connections ({})",
                b.connection,
                read.error.as_deref().unwrap_or("401")
            )));
        }
        if read.pages == 0 {
            // Nothing was read: a failure, never an empty folder.
            return Err(NodeError(format!(
                "Couldn't read {}: {}",
                b.folder_name,
                read.error.as_deref().unwrap_or("no answer")
            )));
        }
        let complete = read.error.is_none();
        let rows = conversations(&read.messages);
        let text = markdown(
            &b.folder_name,
            b.hours,
            &since,
            &rows,
            complete,
            read.error.as_deref(),
        );
        let mut o = json!({
                "account": session.grant.account,
                "folder": b.folder,
                "folderName": b.folder_name,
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
            &graph,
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
                    "Read Outlook folder",
                    Data,
                    "Recent conversations in one Outlook folder",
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
                        "An Outlook connection (Settings → Connections → Connect Outlook). Microsoft grants it the mailbox; this step reads only the folder below, and only sender, subject, time and links.",
                    ),
                ),
                (
                    "folder",
                    about(
                        placeholder(text("Folder", "", Some("mail_folder")), "Pick a folder"),
                        "Fixed when the routine is published: nothing a run receives can change which folder is read.",
                    ),
                ),
                ("folderName", hidden(text("Folder name", "", None))),
                ("account", hidden(text("Account", "", None))),
                (
                    "hours",
                    about(
                        integer("Look back (hours)", 1, MAX_HOURS, DEFAULT_HOURS),
                        "Messages received in this window, grouped by conversation, latest first. With Catch up, the first sync's window.",
                    ),
                ),
                (
                    "catchUp",
                    about(
                        boolean("Catch up since the last run", false),
                        "Show only messages that arrived since the published routine's last successful run, and those that left the folder, however long the runner was asleep. Preview shows what's new without marking it seen.",
                    ),
                ),
                (
                    "replies",
                    about(
                        boolean("What needs a reply?", false),
                        "Also read the text of the messages shown (not attachments) and send it to the model below, which marks conversations that may need a reply, each with a quote from the message that asks. Needs a connection allowed to read message text. Only the marks and quotes are kept in History.",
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
        .summary("folderName"),
        |deps| {
            Arc::new(
                OutlookMail::new(deps.secrets.clone(), deps.microsoft.clone())
                    .with_checkpoints(deps.baselines.clone())
                    .with_ai(deps.ai.clone()),
            )
        },
    )]
}

pub mod send;
pub mod sync;

#[cfg(test)]
mod tests;
