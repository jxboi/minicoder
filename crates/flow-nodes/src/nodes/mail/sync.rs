//! **Catch up since the last run**, whichever service is followed
//! (docs/EMAIL-CONNECTOR-PLAN.md, Phases 2 and 6).
//!
//! Outlook follows a folder with Graph delta queries and Gmail follows a
//! label with history cursors; each turns what changed into messages in
//! the shared shape (see [`super`]), or `{ "id", "@removed" }` for one that
//! left. [`apply`] compares them with what the routine's last successful
//! run committed: new messages show once, ones that left are reported
//! once, and a rebuild after an expired cursor keeps when each message was
//! first seen, so nothing already shown shows again.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use super::{plain, rows_markdown, sender, time, when};

/// Throttled answers waited out per run.
pub(crate) const MAX_WAITS: usize = 5;
/// The longest `Retry-After` waited for; a longer one stops the read.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(60);
/// Messages a sync state keeps at most (the newest).
pub const MAX_KEPT: usize = 5000;

/// How a sync compares with the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No state yet (or it was for another folder, label or account): the
    /// window's messages.
    Baseline,
    /// Changes since the committed cursor.
    Changes,
    /// The cursor had expired; a fresh baseline compared with the state.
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
    /// Messages new since the last sync.
    pub new: Vec<Value>,
    /// Messages that left since the last sync.
    pub removed: Vec<Value>,
    /// Known messages that changed (read, flagged, …).
    pub updated: usize,
    /// The messages the next state keeps, by id, each with `firstSeen`.
    pub messages: BTreeMap<String, Value>,
    /// Messages received before this don't count as new.
    pub since: String,
    /// When this sync was applied.
    pub synced_at: String,
}

/// Applies a complete read of changes (`items`: shaped messages, and
/// `{ "id", "@removed" }` for ones that left) to the last state's `since`
/// and `messages` (empty for a baseline). `cutoff` is the start of the
/// look-back window now: messages received before it are dropped from the
/// state, and never count as new.
pub fn apply(
    kind: Kind,
    prev_since: &str,
    prev: &BTreeMap<String, Value>,
    items: &[Value],
    cutoff: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Applied {
    // Nothing older than the last state's start, or the window, is new.
    let floor = time(&json!(prev_since))
        .filter(|_| kind != Kind::Baseline)
        .map_or(cutoff, |s| s.min(cutoff));
    let now_text = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();

    let mut messages: BTreeMap<String, Value> = match kind {
        Kind::Changes => prev.clone(),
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
        let mut m = item.clone();
        let first_seen = prev.get(id).map(|k| k["firstSeen"].clone());
        if first_seen.is_some() {
            updated.insert(id.to_string());
        }
        m["firstSeen"] = first_seen.unwrap_or_else(|| json!(now_text));
        messages.insert(id.to_string(), m);
    }
    // A rebuild's baseline lists the whole window: what the state had and
    // it doesn't has left.
    if kind == Kind::Rebuilt {
        for id in prev.keys() {
            if !messages.contains_key(id) {
                removed_ids.insert(id.clone());
            }
        }
    }
    let new: Vec<Value> = messages
        .iter()
        .filter(|(id, m)| {
            !prev.contains_key(*id) && time(&m["received"]).is_some_and(|t| t >= floor)
        })
        .map(|(_, m)| m.clone())
        .collect();
    let removed: Vec<Value> = removed_ids
        .iter()
        .filter_map(|id| prev.get(id).cloned())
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
        _ => time(&json!(prev_since)).map_or(cutoff, |s| s.max(cutoff)),
    };
    Applied {
        new,
        removed,
        updated: updated.len(),
        messages: kept.into_iter().collect(),
        since: since.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        synced_at: now_text,
    }
}

/// Words for where the mail is followed, in a catch-up digest.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    /// The folder or label's name.
    pub name: &'a str,
    /// `folder` or `label`.
    pub noun: &'a str,
    /// Why a message leaves it: `moved or deleted`.
    pub leaving: &'a str,
    /// Why a sync was rebuilt, when no reason is given.
    pub expired: &'a str,
}

/// A catch-up digest as Markdown, for a Display node.
pub fn markdown(
    place: Place,
    kind: Kind,
    rebuilt_because: Option<&str>,
    since: &str,
    rows: &[Value],
    new: usize,
    removed: &[Value],
) -> String {
    let name = plain(place.name);
    let mut text = String::new();
    if kind == Kind::Rebuilt {
        text.push_str(&format!(
            "> **Sync rebuilt.** {}. Messages already shown aren't shown again.\n\n",
            rebuilt_because.unwrap_or(place.expired)
        ));
    }
    let n = rows.len();
    let s = |n: usize| if n == 1 { "" } else { "s" };
    if kind == Kind::Baseline {
        if n == 0 {
            text.push_str(&format!(
                "**First sync** of **{name}**: no messages since {}. Later runs show what arrives after this one.\n",
                when(since)
            ));
            return text;
        }
        text.push_str(&format!(
            "**First sync** of **{name}**: {n} conversation{} since {}. Later runs show only what arrives after this one.\n\n",
            s(n),
            when(since)
        ));
    } else if n == 0 {
        text.push_str(&format!(
            "**Nothing new** in **{name}** since {}.\n",
            when(since)
        ));
    } else {
        text.push_str(&format!(
            "**{new} new message{}** in **{name}** since {} · {n} conversation{}\n\n",
            s(new),
            when(since),
            s(n)
        ));
    }
    text.push_str(&rows_markdown(rows));
    if !removed.is_empty() {
        text.push_str(&format!(
            "\n{} message{} left the {} ({}):\n\n",
            removed.len(),
            s(removed.len()),
            place.noun,
            place.leaving
        ));
        for m in removed.iter().take(20) {
            let subject = plain(m["subject"].as_str().unwrap_or_default());
            text.push_str(&format!(
                "- {} · {}\n",
                if subject.is_empty() {
                    "(no subject)".to_string()
                } else {
                    subject
                },
                sender(&m["from"])
            ));
        }
        if removed.len() > 20 {
            text.push_str(&format!("- and {} more\n", removed.len() - 20));
        }
    }
    text
}

/// What a removed message keeps in the output: never more than its
/// metadata.
pub(crate) fn removed_rows(removed: &[Value]) -> Vec<Value> {
    removed
        .iter()
        .map(|m| json!({ "id": m["id"], "subject": m["subject"], "from": m["from"], "received": m["received"] }))
        .collect()
}
