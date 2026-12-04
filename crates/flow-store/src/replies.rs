//! Conversations that may need a reply (docs/EMAIL-CONNECTOR-PLAN.md,
//! Phase 3b), as **Inbox** items: one per routine and conversation.
//!
//! A published routine's run with **What needs a reply?** marks the
//! conversations whose latest question may need an answer, each naming the
//! message that asks. Saving the run (in the transaction that saves it)
//! opens an item for a conversation the routine hasn't marked before, or
//! points the open one at the newest asking message. **Reviewed** records
//! which message the person handled; the item stays closed while runs keep
//! marking that message or an older one, and reopens when a later message
//! in the conversation asks again. Unpublishing retires a routine's open
//! items; deleting the workflow deletes them.
//!
//! Only what the mark carries is kept: sender, subject, link, a one-line
//! question and a short quote. Never message text.

use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use ts_rs::TS;

use crate::{Result, Store};

/// Schema 15: reply items.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE reply_items (
        id                TEXT PRIMARY KEY,
        workflow_id       TEXT NOT NULL,
        node_id           TEXT NOT NULL,
        conversation_id   TEXT NOT NULL,
        state             TEXT NOT NULL,
        message_id        TEXT NOT NULL,
        received          TEXT NOT NULL,
        subject           TEXT NOT NULL,
        from_name         TEXT NOT NULL,
        from_address      TEXT NOT NULL,
        link              TEXT,
        question          TEXT NOT NULL,
        quote             TEXT NOT NULL,
        run_id            TEXT NOT NULL,
        opened_at         INTEGER NOT NULL,
        updated_at        INTEGER NOT NULL,
        reviewed_message  TEXT,
        reviewed_received TEXT,
        reviewed_at       INTEGER,
        reopened          INTEGER NOT NULL DEFAULT 0
    );
    CREATE UNIQUE INDEX reply_items_conversation
        ON reply_items (workflow_id, conversation_id);
    CREATE INDEX reply_items_open ON reply_items (state, received);";

/// A conversation a run marked as possibly needing a reply, before it's
/// saved.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewMark {
    pub node_id: String,
    pub conversation_id: String,
    /// The message that asks.
    pub message_id: String,
    /// When it was received (RFC 3339, UTC, as Graph gives it).
    pub received: String,
    pub subject: String,
    pub from_name: String,
    pub from_address: String,
    pub link: Option<String>,
    pub question: String,
    pub quote: String,
}

/// One reply item, as **Inbox** and the tests see it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReplyItem {
    pub id: String,
    pub workflow_id: String,
    /// The routine's (workflow's) name now.
    pub routine: String,
    pub node_id: String,
    pub conversation_id: String,
    /// `open`, `reviewed`, or `retired` (the routine was unpublished).
    pub state: String,
    /// The message that asks, and when it arrived.
    pub message_id: String,
    pub received: String,
    pub subject: String,
    pub from_name: String,
    pub from_address: String,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    pub question: String,
    pub quote: String,
    /// The latest run that marked it.
    pub run_id: String,
    /// When it last opened (ms since the epoch).
    #[ts(type = "number")]
    pub opened_at: i64,
    /// The message the person marked reviewed, and when.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed_message: Option<String>,
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed_at: Option<i64>,
    /// How many times a new question reopened it.
    #[ts(type = "number")]
    pub reopened: i64,
}

const SELECT: &str = "SELECT r.id, r.workflow_id, w.name, r.node_id, r.conversation_id, r.state,
        r.message_id, r.received, r.subject, r.from_name, r.from_address, r.link, r.question,
        r.quote, r.run_id, r.opened_at, r.reviewed_message, r.reviewed_at, r.reopened
    FROM reply_items r
    JOIN workflows w ON w.id = r.workflow_id";

fn item(r: &rusqlite::Row) -> rusqlite::Result<ReplyItem> {
    Ok(ReplyItem {
        id: r.get(0)?,
        workflow_id: r.get(1)?,
        routine: r.get(2)?,
        node_id: r.get(3)?,
        conversation_id: r.get(4)?,
        state: r.get(5)?,
        message_id: r.get(6)?,
        received: r.get(7)?,
        subject: r.get(8)?,
        from_name: r.get(9)?,
        from_address: r.get(10)?,
        link: r.get(11)?,
        question: r.get(12)?,
        quote: r.get(13)?,
        run_id: r.get(14)?,
        opened_at: r.get(15)?,
        reviewed_message: r.get(16)?,
        reviewed_at: r.get(17)?,
        reopened: r.get(18)?,
    })
}

/// A time as Graph gives it (`2026-12-04T06:00:00Z`), comparable as text;
/// anything else is older than everything.
fn time(t: &str) -> &str {
    let b = t.as_bytes();
    if b.len() >= 20 && b[4] == b'-' && b[10] == b'T' && t.ends_with('Z') {
        t
    } else {
        ""
    }
}

/// Records the marks run `run_id` of `workflow_id` made, in `tx`, the
/// transaction that saves the run. Saving the same run again changes
/// nothing more.
pub(crate) fn record(
    tx: &Transaction,
    workflow_id: &str,
    run_id: &str,
    now: i64,
    marks: &[NewMark],
) -> Result<()> {
    for m in marks {
        let existing: Option<(String, String, String, Option<String>)> = tx
            .query_row(
                "SELECT id, state, received, reviewed_received FROM reply_items
                 WHERE workflow_id = ?1 AND conversation_id = ?2",
                params![workflow_id, m.conversation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((id, state, received, reviewed_received)) = existing else {
            tx.execute(
                "INSERT INTO reply_items
                   (id, workflow_id, node_id, conversation_id, state, message_id, received,
                    subject, from_name, from_address, link, question, quote, run_id,
                    opened_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
                params![
                    uuid::Uuid::new_v4().to_string(),
                    workflow_id,
                    m.node_id,
                    m.conversation_id,
                    m.message_id,
                    m.received,
                    m.subject,
                    m.from_name,
                    m.from_address,
                    m.link,
                    m.question,
                    m.quote,
                    run_id,
                    now
                ],
            )?;
            continue;
        };
        let newer = time(&m.received) >= time(&received);
        let reopens = match state.as_str() {
            // A later message asks again: the reviewed one was handled.
            "reviewed" => reviewed_received.is_none_or(|r| time(&m.received) > time(&r)),
            // Running again after it was unpublished.
            "retired" => true,
            _ => false,
        };
        if reopens {
            tx.execute(
                "UPDATE reply_items
                 SET state = 'open', node_id = ?2, message_id = ?3, received = ?4, subject = ?5,
                     from_name = ?6, from_address = ?7, link = ?8, question = ?9, quote = ?10,
                     run_id = ?11, opened_at = ?12, updated_at = ?12,
                     reopened = reopened + CASE WHEN state = 'reviewed' THEN 1 ELSE 0 END
                 WHERE id = ?1",
                params![
                    id,
                    m.node_id,
                    m.message_id,
                    m.received,
                    m.subject,
                    m.from_name,
                    m.from_address,
                    m.link,
                    m.question,
                    m.quote,
                    run_id,
                    now
                ],
            )?;
        } else if state == "open" && newer {
            // Still open: show the newest question.
            tx.execute(
                "UPDATE reply_items
                 SET node_id = ?2, message_id = ?3, received = ?4, subject = ?5, from_name = ?6,
                     from_address = ?7, link = ?8, question = ?9, quote = ?10, run_id = ?11,
                     updated_at = ?12
                 WHERE id = ?1",
                params![
                    id,
                    m.node_id,
                    m.message_id,
                    m.received,
                    m.subject,
                    m.from_name,
                    m.from_address,
                    m.link,
                    m.question,
                    m.quote,
                    run_id,
                    now
                ],
            )?;
        }
    }
    Ok(())
}

/// What marking an item reviewed did.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(tag = "outcome", content = "item", rename_all = "camelCase")]
#[ts(export)]
pub enum Reviewed {
    /// It was open on that message and is now reviewed.
    Now(ReplyItem),
    /// Nothing changed: it was reviewed or retired already.
    Already(ReplyItem),
    /// Nothing changed: a newer question arrived since the person saw it.
    Newer(ReplyItem),
}

impl Store {
    /// Every routine's open reply items, latest question first.
    pub fn open_replies(&self) -> Result<Vec<ReplyItem>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{SELECT} WHERE r.state = 'open' ORDER BY r.received DESC, r.id"
        ))?;
        let rows = stmt.query_map([], item)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A routine's reply items in any state, latest question first.
    pub fn reply_items(&self, workflow_id: &str) -> Result<Vec<ReplyItem>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{SELECT} WHERE r.workflow_id = ?1 ORDER BY r.received DESC, r.id"
        ))?;
        let rows = stmt.query_map([workflow_id], item)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn reply_item(&self, id: &str) -> Result<Option<ReplyItem>> {
        Ok(self
            .conn
            .query_row(&format!("{SELECT} WHERE r.id = ?1"), [id], item)
            .optional()?)
    }

    /// Marks item `id` reviewed, recording `message_id` as the message
    /// handled, if it's still open on that message.
    pub fn review_reply(&self, id: &str, message_id: &str, now: i64) -> Result<Reviewed> {
        let changed = self.conn.execute(
            "UPDATE reply_items
             SET state = 'reviewed', reviewed_message = message_id,
                 reviewed_received = received, reviewed_at = ?3, updated_at = ?3
             WHERE id = ?1 AND state = 'open' AND message_id = ?2",
            params![id, message_id, now],
        )?;
        let Some(after) = self.reply_item(id)? else {
            return Err(crate::StoreError::Invalid(format!(
                "there's no Inbox item `{id}`"
            )));
        };
        Ok(if changed == 1 {
            Reviewed::Now(after)
        } else if after.state == "open" {
            Reviewed::Newer(after)
        } else {
            Reviewed::Already(after)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routine(store: &Store, id: &str) {
        store
            .conn
            .execute(
                "INSERT INTO workflows (id, name, graph, created_at, updated_at)
                 VALUES (?1, ?1, '{}', 0, 0)",
                [id],
            )
            .unwrap();
    }

    fn save(store: &Store, wf: &str, run: &str, marks: &[NewMark]) {
        let tx = store.conn.unchecked_transaction().unwrap();
        record(&tx, wf, run, 1_000, marks).unwrap();
        tx.commit().unwrap();
    }

    fn mark(conversation: &str, message: &str, received: &str) -> NewMark {
        NewMark {
            node_id: "mail".into(),
            conversation_id: conversation.into(),
            message_id: message.into(),
            received: received.into(),
            subject: "Export fix before Friday?".into(),
            from_name: "Acme".into(),
            from_address: "acme@acme.test".into(),
            link: Some(format!(
                "https://outlook.office365.com/owa/?ItemID={message}"
            )),
            question: "Acme asks when the export fix ships.".into(),
            quote: "will the export fix ship before Friday?".into(),
        }
    }

    #[test]
    fn one_item_per_conversation_shows_the_newest_question() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "wf");
        save(
            &store,
            "wf",
            "r1",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        save(
            &store,
            "wf",
            "r2",
            &[mark("c1", "m2", "2026-12-04T07:00:00Z")],
        );
        // An older mark later (a rerun of an old window) changes nothing.
        save(
            &store,
            "wf",
            "r3",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        let open = store.open_replies().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].message_id, "m2");
        assert_eq!(open[0].run_id, "r2");
        assert_eq!(open[0].routine, "wf");
    }

    #[test]
    fn reviewed_stays_closed_until_a_later_question() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "wf");
        save(
            &store,
            "wf",
            "r1",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        let id = store.open_replies().unwrap()[0].id.clone();
        let Reviewed::Now(done) = store.review_reply(&id, "m1", 2_000).unwrap() else {
            panic!("not reviewed");
        };
        assert_eq!(done.state, "reviewed");
        assert_eq!(done.reviewed_message.as_deref(), Some("m1"));
        assert!(matches!(
            store.review_reply(&id, "m1", 3_000).unwrap(),
            Reviewed::Already(_)
        ));
        // The same question again, or an older one: still closed.
        save(
            &store,
            "wf",
            "r2",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        save(
            &store,
            "wf",
            "r3",
            &[mark("c1", "m0", "2026-12-04T05:00:00Z")],
        );
        assert!(store.open_replies().unwrap().is_empty());
        // A later question reopens it.
        save(
            &store,
            "wf",
            "r4",
            &[mark("c1", "m3", "2026-12-04T09:00:00Z")],
        );
        let open = store.open_replies().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, id);
        assert_eq!(open[0].message_id, "m3");
        assert_eq!(open[0].reopened, 1);
        assert_eq!(open[0].reviewed_message.as_deref(), Some("m1"));
    }

    #[test]
    fn a_stale_review_is_refused() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "wf");
        save(
            &store,
            "wf",
            "r1",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        let id = store.open_replies().unwrap()[0].id.clone();
        // A newer question arrives while the person looks at the first.
        save(
            &store,
            "wf",
            "r2",
            &[mark("c1", "m2", "2026-12-04T07:00:00Z")],
        );
        let Reviewed::Newer(now) = store.review_reply(&id, "m1", 2_000).unwrap() else {
            panic!("a stale review went through");
        };
        assert_eq!(now.state, "open");
        assert_eq!(now.message_id, "m2");
    }

    #[test]
    fn items_belong_to_their_routine() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "a");
        routine(&store, "b");
        save(
            &store,
            "a",
            "r1",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        save(
            &store,
            "b",
            "r2",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        assert_eq!(store.open_replies().unwrap().len(), 2);
        assert_eq!(store.reply_items("a").unwrap().len(), 1);
    }
}
