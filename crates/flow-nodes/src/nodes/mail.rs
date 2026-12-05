//! What the mail steps share, whichever service they read
//! (docs/EMAIL-CONNECTOR-PLAN.md): **Read Outlook folder** and **Read
//! Gmail label** turn their service's messages into one shape, and from
//! there the digest, the catch-up bookkeeping ([`sync`]), **What needs a
//! reply?** ([`triage`]) and the Inbox's review items are the same code.
//!
//! A message, as both steps report it:
//!
//! ```json
//! { "id": "…", "conversationId": "…", "subject": "…",
//!   "from": { "name": "…", "address": "…" },
//!   "received": "2026-12-05T09:00:00Z", "isRead": false,
//!   "link": "https://…" }
//! ```
//!
//! `conversationId` is Outlook's conversation or Gmail's thread, and
//! `link` opens the message (Outlook) or thread (Gmail) in the service.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

/// Percent-encodes a query value (everything but unreserved characters).
pub(crate) fn enc(s: &str) -> String {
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
pub(crate) fn plain(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['[', ']', '*', '_', '`', '<', '>'], "")
}

/// A link the service gave, if it's an https URL.
pub(crate) fn safe_link(link: &str) -> Option<String> {
    let url = reqwest::Url::parse(link).ok()?;
    (url.scheme() == "https").then(|| url.to_string())
}

/// An id that can't carry a template, a path or a query: letters, digits,
/// `-`, `_` and `=` (Graph's URL-safe ids, Gmail's label and message ids,
/// or a well-known name such as `inbox`).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'=')
}

pub(crate) fn when(t: &str) -> String {
    DateTime::parse_from_rfc3339(t)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%b %-d, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| t.to_string())
}

pub(crate) fn time(t: &Value) -> Option<DateTime<Utc>> {
    t.as_str()
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))
}

/// Messages grouped by conversation (thread), latest activity first. Each
/// row is the conversation's latest message (its sender, subject and
/// link), with how many messages it had in the window.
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
    let time = |m: &Value| time(&m["received"]);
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

/// The digest as Markdown, for a Display node. `place` is the folder or
/// label's name.
pub fn markdown(
    place: &str,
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
    let place = plain(place);
    if rows.is_empty() && complete {
        text.push_str(&format!(
            "**No messages** in **{place}** in the last {window} (since {}).\n",
            when(since)
        ));
        return text;
    }
    let n = rows.len();
    text.push_str(&format!(
        "**{n} conversation{}** in **{place}** · last {window} (since {}){}\n\n",
        if n == 1 { "" } else { "s" },
        when(since),
        if complete { "" } else { " (so far)" },
    ));
    text.push_str(&rows_markdown(rows));
    text
}

/// One line per conversation: sender, linked subject, count and time.
pub(crate) fn rows_markdown(rows: &[Value]) -> String {
    let mut text = String::new();
    for r in rows {
        let subject = plain(r["subject"].as_str().unwrap_or_default());
        let subject = if subject.is_empty() {
            "(no subject)".to_string()
        } else {
            subject
        };
        let from = sender(&r["from"]);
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

/// A sender's name, else address, as plain text.
pub(crate) fn sender(from: &Value) -> String {
    plain(
        from["name"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .or_else(|| from["address"].as_str())
            .unwrap_or("Unknown sender"),
    )
}

pub mod sync;
pub mod triage;
