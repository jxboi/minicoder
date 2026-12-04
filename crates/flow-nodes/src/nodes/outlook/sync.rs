//! **Catch up since the last run** (docs/EMAIL-CONNECTOR-PLAN.md, Phase 2).
//!
//! The folder is followed with Graph's message delta query and immutable
//! ids. The first sync is a baseline of the look-back window; later runs
//! ask only for what changed since the delta link the last successful run
//! committed. Every page is followed before anything counts: the run's
//! output proposes the folder's next state (its messages and the final
//! delta link) as one checkpoint, which the app saves with the run, so a
//! run stopped between pages, or one whose read stopped early, commits
//! nothing and the next run starts again from the same point. Two runs of
//! one routine don't sync at once (see [`crate::checkpoints::hold`]).
//!
//! New messages show once: the run that commits them. A message that left
//! the folder (moved or deleted) is dropped from the state and reported
//! once. When Outlook no longer has the sync point (`410 Gone`), the
//! folder's state is rebuilt from a fresh baseline: messages already seen
//! keep when they were first seen and aren't shown again. Throttling
//! (`429`, `503`) waits for `Retry-After` a few times, then stops the read
//! without committing.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Graph, SELECT, enc, graph_error, message, plain, when};

/// Messages asked for per delta page.
const DELTA_PAGE_SIZE: usize = 50;
/// Delta pages followed at most in one run (5 000 messages); past that the
/// read is incomplete and nothing is committed.
const MAX_DELTA_PAGES: usize = 100;
/// Throttled answers waited out per run.
const MAX_WAITS: usize = 5;
/// The longest `Retry-After` waited for; a longer one stops the read.
const MAX_WAIT: Duration = Duration::from_secs(60);
/// Messages a folder's state keeps at most (the newest).
pub const MAX_KEPT: usize = 5000;

/// A folder's sync state, as the last successful run committed it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncState {
    pub account: String,
    pub folder: String,
    /// Graph's delta link: where the next sync asks for changes.
    pub delta_link: String,
    /// Messages received before this don't count as new.
    pub since: String,
    /// When the state was committed.
    pub synced_at: String,
    /// The folder's messages in the window, by immutable id, each with
    /// `firstSeen`: when a sync first reported it.
    pub messages: BTreeMap<String, Value>,
}

/// What a delta read returned.
#[derive(Debug, Default)]
pub struct Delta {
    /// Changed messages, and `@removed` entries, in Graph's order.
    pub items: Vec<Value>,
    /// The final page's delta link; none if the read stopped early.
    pub delta_link: Option<String>,
    pub pages: usize,
    /// Why the read stopped early, if it did.
    pub error: Option<String>,
    /// Graph refused the token (401).
    pub refused: bool,
    /// Graph no longer has the sync point (410): rebuild the baseline.
    pub expired: bool,
    /// Seconds spent waiting out throttling.
    pub waited: u64,
}

impl Graph {
    /// The first page of a baseline: the folder's messages received at or
    /// after `since`.
    pub(crate) fn delta_start(&self, folder: &str, since: &str) -> String {
        format!(
            "{}/me/mailFolders/{folder}/messages/delta?$select={}&$filter={}",
            self.base,
            enc(SELECT),
            enc(&format!("receivedDateTime ge {since}")),
        )
    }

    /// Whether a link is this folder's delta query on this Graph host.
    pub(crate) fn same_delta(&self, link: &str, folder: &str) -> bool {
        self.folder_link(link, folder, "messages/delta")
    }

    /// Follows a delta query from `start` to its final page.
    pub(crate) async fn delta(
        &self,
        start: &str,
        folder: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Delta {
        let mut d = Delta::default();
        let mut url = start.to_string();
        let mut waits = 0;
        let mut page = 1;
        while page <= MAX_DELTA_PAGES {
            let answer = match self.request(&url, Some(DELTA_PAGE_SIZE)).await {
                Ok(a) => a,
                Err(e) => {
                    d.error = Some(format!("Page {page} failed: {e}"));
                    return d;
                }
            };
            let status = answer.status.as_u16();
            if status == 429 || status == 503 {
                let wait = Duration::from_secs(answer.retry_after.unwrap_or(5));
                if waits >= MAX_WAITS || wait > MAX_WAIT {
                    d.error = Some(format!(
                        "Page {page} failed: Outlook asked to wait {}s{}; the next run catches up",
                        wait.as_secs(),
                        if waits >= MAX_WAITS {
                            format!(" again after {waits} waits")
                        } else {
                            String::new()
                        }
                    ));
                    return d;
                }
                waits += 1;
                d.waited += wait.as_secs();
                tokio::select! {
                    _ = cancel.cancelled() => {
                        d.error = Some("Cancelled while Outlook asked to wait".into());
                        return d;
                    }
                    _ = tokio::time::sleep(wait) => {}
                }
                continue;
            }
            if status == 410 {
                d.expired = true;
                d.error = Some(graph_error(answer.status, &answer.text));
                return d;
            }
            if !answer.status.is_success() {
                d.refused = status == 401;
                d.error = Some(format!(
                    "Page {page} failed: {}",
                    graph_error(answer.status, &answer.text)
                ));
                return d;
            }
            let Ok(v) = serde_json::from_str::<Value>(&answer.text) else {
                d.error = Some(format!("Page {page} failed: Outlook's answer wasn't JSON"));
                return d;
            };
            let Some(items) = v["value"].as_array() else {
                d.error = Some(format!(
                    "Page {page} failed: Outlook's answer had no messages list"
                ));
                return d;
            };
            d.pages = page;
            d.items.extend(items.iter().cloned());
            if let Some(next) = v["@odata.nextLink"].as_str() {
                if !self.same_delta(next, folder) {
                    d.error = Some(format!(
                        "Page {page}'s next page pointed outside this folder; stopped there"
                    ));
                    return d;
                }
                url = next.to_string();
                page += 1;
                continue;
            }
            match v["@odata.deltaLink"].as_str() {
                Some(link) if self.same_delta(link, folder) => {
                    d.delta_link = Some(link.to_string());
                }
                Some(_) => {
                    d.error = Some("Outlook's sync point named another folder or host".into());
                }
                None => {
                    d.error = Some(format!(
                        "Page {page} had neither a next page nor a sync point"
                    ));
                }
            }
            return d;
        }
        d.error = Some(format!(
            "Stopped after {MAX_DELTA_PAGES} pages ({} changes); the next run starts again from the last sync",
            d.items.len()
        ));
        d
    }
}

/// How a sync compares with the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No state yet (or it was for another folder): the window's messages.
    Baseline,
    /// Changes since the committed delta link.
    Changes,
    /// The sync point had expired; a fresh baseline compared with the state.
    Rebuilt,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Baseline => "baseline",
            Kind::Changes => "changes",
            Kind::Rebuilt => "rebuilt",
        }
    }
}

/// A complete sync, applied to the last state.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    /// Messages new since the last sync, as [`message`] shapes them.
    pub new: Vec<Value>,
    /// Messages that left the folder since the last sync.
    pub removed: Vec<Value>,
    /// Known messages that changed (read, flagged, …).
    pub updated: usize,
    pub next: SyncState,
}

fn time(t: &Value) -> Option<DateTime<Utc>> {
    t.as_str()
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))
}

/// Applies a complete delta read to `previous` (none for a baseline).
/// `cutoff` is the start of the look-back window now: messages received
/// before it are dropped from the state, and never count as new.
pub fn apply(
    kind: Kind,
    previous: Option<&SyncState>,
    items: &[Value],
    delta_link: &str,
    cutoff: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Applied {
    let empty = SyncState::default();
    let prev = previous.unwrap_or(&empty);
    // Nothing older than the last state's start, or the window, is new.
    let floor = time(&json!(prev.since))
        .filter(|_| kind != Kind::Baseline)
        .map_or(cutoff, |s| s.min(cutoff));
    let now_text = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();

    // The folder's messages after this sync, by id.
    let mut messages: BTreeMap<String, Value> = match kind {
        Kind::Changes => prev.messages.clone(),
        Kind::Baseline | Kind::Rebuilt => BTreeMap::new(),
    };
    let mut removed_ids: BTreeSet<String> = BTreeSet::new();
    let mut updated: BTreeSet<String> = BTreeSet::new();
    for item in items {
        let Some(id) = item["id"].as_str().filter(|i| !i.is_empty()) else {
            continue;
        };
        if !item["@removed"].is_null() {
            messages.remove(id);
            removed_ids.insert(id.to_string());
            continue;
        }
        removed_ids.remove(id);
        let mut m = message(item);
        let first_seen = prev.messages.get(id).map(|k| k["firstSeen"].clone());
        if first_seen.is_some() {
            updated.insert(id.to_string());
        }
        m["firstSeen"] = first_seen.unwrap_or_else(|| json!(now_text));
        messages.insert(id.to_string(), m);
    }
    // A rebuild's baseline lists the whole window: what the state had and
    // it doesn't has left the folder.
    if kind == Kind::Rebuilt {
        for id in prev.messages.keys() {
            if !messages.contains_key(id) {
                removed_ids.insert(id.clone());
            }
        }
    }
    let new: Vec<Value> = messages
        .iter()
        .filter(|(id, m)| {
            !prev.messages.contains_key(*id) && time(&m["received"]).is_some_and(|t| t >= floor)
        })
        .map(|(_, m)| m.clone())
        .collect();
    let removed: Vec<Value> = removed_ids
        .iter()
        .filter_map(|id| prev.messages.get(id).cloned())
        .collect();

    // Keep the window, newest first, at most MAX_KEPT.
    let mut kept: Vec<(String, Value)> = messages
        .into_iter()
        .filter(|(_, m)| time(&m["received"]).is_some_and(|t| t >= cutoff))
        .collect();
    kept.sort_by_key(|(_, m)| std::cmp::Reverse(time(&m["received"])));
    kept.truncate(MAX_KEPT);
    let since = match kind {
        Kind::Baseline => cutoff,
        _ => time(&json!(prev.since)).map_or(cutoff, |s| s.max(cutoff)),
    };
    Applied {
        new,
        removed,
        updated: updated.len(),
        next: SyncState {
            account: prev.account.clone(),
            folder: prev.folder.clone(),
            delta_link: delta_link.to_string(),
            since: since.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            synced_at: now_text,
            messages: kept.into_iter().collect(),
        },
    }
}

/// A catch-up digest as Markdown, for a Display node.
#[allow(clippy::too_many_arguments)]
pub fn markdown(
    folder_name: &str,
    kind: Kind,
    rebuilt_because: Option<&str>,
    since: &str,
    rows: &[Value],
    new: usize,
    removed: &[Value],
) -> String {
    let folder = plain(folder_name);
    let mut text = String::new();
    if kind == Kind::Rebuilt {
        text.push_str(&format!(
            "> **Sync rebuilt.** {}. Messages already shown aren't shown again.\n\n",
            rebuilt_because.unwrap_or("Outlook no longer had the last sync point")
        ));
    }
    let n = rows.len();
    let s = |n: usize| if n == 1 { "" } else { "s" };
    if kind == Kind::Baseline {
        if n == 0 {
            text.push_str(&format!(
                "**First sync** of **{folder}**: no messages since {}. Later runs show what arrives after this one.\n",
                when(since)
            ));
            return text;
        }
        text.push_str(&format!(
            "**First sync** of **{folder}**: {n} conversation{} since {}. Later runs show only what arrives after this one.\n\n",
            s(n),
            when(since)
        ));
    } else if n == 0 {
        text.push_str(&format!(
            "**Nothing new** in **{folder}** since {}.\n",
            when(since)
        ));
    } else {
        text.push_str(&format!(
            "**{new} new message{}** in **{folder}** since {} · {n} conversation{}\n\n",
            s(new),
            when(since),
            s(n)
        ));
    }
    text.push_str(&super::rows_markdown(rows));
    if !removed.is_empty() {
        text.push_str(&format!(
            "\n{} message{} left the folder (moved or deleted):\n\n",
            removed.len(),
            s(removed.len())
        ));
        for m in removed.iter().take(20) {
            let subject = plain(m["subject"].as_str().unwrap_or_default());
            let from = plain(
                m["from"]["name"]
                    .as_str()
                    .filter(|n| !n.trim().is_empty())
                    .or_else(|| m["from"]["address"].as_str())
                    .unwrap_or("Unknown sender"),
            );
            text.push_str(&format!(
                "- {} · {from}\n",
                if subject.is_empty() {
                    "(no subject)".to_string()
                } else {
                    subject
                }
            ));
        }
        if removed.len() > 20 {
            text.push_str(&format!("- and {} more\n", removed.len() - 20));
        }
    }
    text
}
