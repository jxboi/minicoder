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

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde::Deserialize;
use serde_json::{Value, json};

use super::out;
use crate::oauth::{Microsoft, SignInError};
use crate::secrets::{Redactor, Secrets};
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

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
    /// How far back to look, in hours.
    pub hours: i64,
}

impl Default for OutlookMailConfig {
    fn default() -> Self {
        Self {
            connection: String::new(),
            account: String::new(),
            folder: String::new(),
            folder_name: String::new(),
            hours: DEFAULT_HOURS,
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
}

/// A folder id: letters, digits, `-`, `_` and `=` (Graph's URL-safe ids,
/// or a well-known name such as `inbox`), so it can't carry a template, a
/// path or a query.
pub fn valid_folder(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'=')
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
    })
}

/// Percent-encodes a query value (everything but unreserved characters).
fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Text from mail, safe in a Markdown line: one line, no link brackets.
fn plain(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['[', ']', '*', '_', '`', '<', '>'], "")
}

/// A link Outlook gave, if it's an https URL.
fn safe_link(link: &str) -> Option<String> {
    let url = reqwest::Url::parse(link).ok()?;
    (url.scheme() == "https").then(|| url.to_string())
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

/// Messages grouped by conversation, latest activity first. Each row is
/// the conversation's latest message (its sender, subject and link), with
/// how many messages it had in the window.
pub fn conversations(messages: &[Value]) -> Vec<Value> {
    let mut groups: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for m in messages {
        let key = m["conversationId"]
            .as_str()
            .filter(|c| !c.is_empty())
            .or_else(|| m["id"].as_str())
            .unwrap_or_default()
            .to_string();
        groups.entry(key).or_default().push(m);
    }
    let time = |m: &Value| {
        m["received"]
            .as_str()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc))
    };
    let mut rows: Vec<(Option<DateTime<Utc>>, Value)> = groups
        .into_iter()
        .map(|(id, mut ms)| {
            ms.sort_by_key(|m| std::cmp::Reverse(time(m)));
            let latest = ms[0];
            let unread = ms.iter().filter(|m| m["isRead"] == false).count();
            (
                time(latest),
                json!({
                    "id": id,
                    "subject": latest["subject"],
                    "from": latest["from"],
                    "latest": latest["received"],
                    "count": ms.len(),
                    "unread": unread,
                    "link": latest["link"],
                    "messages": ms.iter().map(|m| m["id"].clone()).collect::<Vec<_>>(),
                }),
            )
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    rows.into_iter().map(|(_, v)| v).collect()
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

/// The digest as Markdown, for a Display node.
pub fn markdown(
    folder_name: &str,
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
    let folder = plain(folder_name);
    if rows.is_empty() && complete {
        text.push_str(&format!(
            "**No messages** in **{folder}** in the last {window} (since {}).\n",
            when(since)
        ));
        return text;
    }
    let n = rows.len();
    text.push_str(&format!(
        "**{n} conversation{}** in **{folder}** · last {window} (since {}){}\n\n",
        if n == 1 { "" } else { "s" },
        when(since),
        if complete { "" } else { " (so far)" },
    ));
    for r in rows {
        let subject = plain(r["subject"].as_str().unwrap_or_default());
        let subject = if subject.is_empty() {
            "(no subject)".to_string()
        } else {
            subject
        };
        let from = plain(
            r["from"]["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .or_else(|| r["from"]["address"].as_str())
                .unwrap_or("Unknown sender"),
        );
        let title = match r["link"].as_str() {
            Some(link) => format!("[{subject}]({link})"),
            None => subject,
        };
        let count = r["count"].as_u64().unwrap_or(1);
        text.push_str(&format!(
            "- **{from}**: {title}{} · {}\n",
            if count > 1 {
                format!(" · {count} messages")
            } else {
                String::new()
            },
            when(r["latest"].as_str().unwrap_or_default())
        ));
    }
    text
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
        let response = self
            .client
            .get(url)
            .header(ACCEPT, "application/json")
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header("prefer", "IdType=\"ImmutableId\"")
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("Outlook couldn't be reached: {}", e.without_url()))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| format!("Outlook's answer couldn't be read: {}", e.without_url()))?;
        Ok((status, text))
    }

    /// Whether `next` is a further page of this folder's messages on this
    /// Graph host, so a response can't send the token elsewhere.
    fn same_folder(&self, next: &str, folder: &str) -> bool {
        let (Ok(base), Ok(next)) = (reqwest::Url::parse(&self.base), reqwest::Url::parse(next))
        else {
            return false;
        };
        let want = format!(
            "{}/me/mailFolders/{folder}/messages",
            base.path().trim_end_matches('/')
        );
        next.scheme() == base.scheme()
            && next.host_str() == base.host_str()
            && next.port_or_known_default() == base.port_or_known_default()
            && next.path().eq_ignore_ascii_case(&want)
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
}

impl OutlookMail {
    pub fn new(secrets: Secrets, microsoft: Microsoft) -> Self {
        Self { secrets, microsoft }
    }
}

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
        let until = Utc::now();
        let since = (until - chrono::Duration::hours(b.hours))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let mut read = graph.messages(&b.folder, &since).await;
        let mut session = session;
        if read.refused && read.pages == 0 {
            // Graph turned the token down before it was due to expire:
            // renew it once, and read again.
            match Graph::renew(
                &self.microsoft,
                &self.secrets,
                &b.connection,
                &ctx.redactor,
                &session.token,
            )
            .await
            {
                Ok((graph, renewed)) => {
                    session = renewed;
                    read = graph.messages(&b.folder, &since).await;
                }
                Err(SignInError::Reauthorize {
                    connection,
                    message,
                }) => {
                    ctx.fault(flow_core::Fault::reauthorize(connection));
                    return Err(NodeError(message));
                }
                Err(SignInError::Failed(message)) => return Err(NodeError(message)),
            }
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
        Ok(out(
            "out",
            json!({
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
            }),
        ))
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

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
                        "Messages received in this window, grouped by conversation, latest first.",
                    ),
                ),
            ],
        )
        .summary("folderName"),
        |deps| Arc::new(OutlookMail::new(deps.secrets.clone(), deps.microsoft.clone())),
    )]
}

#[cfg(test)]
mod tests;
