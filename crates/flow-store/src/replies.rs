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
//!
//! **Draft reply** (Phase 4) keeps one local draft per item: the message it
//! answers, the recipient (that message's sender) and the person's own
//! text. Nothing here writes to Outlook. When a newer question has marked
//! the item since the draft was started, [`DraftView::newer`] says so and
//! the item shows that question beside the draft, until the person answers
//! it instead ([`Store::save_draft`] with the newer message) or discards
//! the draft. A draft outlives **Reviewed** and retirement, so the text is
//! never lost and comes back, flagged, if the item reopens on a new
//! question; deleting the routine deletes it with its items.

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

/// Schema 16: reply drafts, one per item.
pub(crate) const MIGRATION_DRAFTS: &str = "
    CREATE TABLE reply_drafts (
        item_id      TEXT PRIMARY KEY,
        message_id   TEXT NOT NULL,
        received     TEXT NOT NULL,
        subject      TEXT NOT NULL,
        question     TEXT NOT NULL,
        quote        TEXT NOT NULL,
        to_name      TEXT NOT NULL,
        to_address   TEXT NOT NULL,
        body         TEXT NOT NULL,
        created_at   INTEGER NOT NULL,
        updated_at   INTEGER NOT NULL
    );";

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
    /// When its draft reply was last saved, if it has one.
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_saved_at: Option<i64>,
    /// Its latest email's state in the outbox (Phase 5), if it has one:
    /// `proposed`, `queued`, `sending`, `accepted`, `failed`, `uncertain`…
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_state: Option<String>,
}

const SELECT: &str = "SELECT r.id, r.workflow_id, w.name, r.node_id, r.conversation_id, r.state,
        r.message_id, r.received, r.subject, r.from_name, r.from_address, r.link, r.question,
        r.quote, r.run_id, r.opened_at, r.reviewed_message, r.reviewed_at, r.reopened,
        d.updated_at,
        (SELECT o.state FROM outbox o
         WHERE o.source = 'reply_item' AND o.source_id = r.id
         ORDER BY o.updated_at DESC, o.id LIMIT 1)
    FROM reply_items r
    JOIN workflows w ON w.id = r.workflow_id
    LEFT JOIN reply_drafts d ON d.item_id = r.id";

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
        draft_saved_at: r.get(19)?,
        email_state: r.get(20)?,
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

/// A draft reply, saved locally. Only the person's own text: the message
/// it answers is named, never copied.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReplyDraft {
    pub item_id: String,
    /// The inbound message this answers, and when it arrived.
    pub message_id: String,
    pub received: String,
    /// That message's subject, and its mark: the question in a sentence
    /// and the quoted passage.
    pub subject: String,
    pub question: String,
    pub quote: String,
    /// The proposed recipient: that message's sender.
    pub to_name: String,
    pub to_address: String,
    pub body: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

/// A review item with its draft, as **Draft reply** shows them.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DraftView {
    /// The item, showing its newest question.
    pub item: ReplyItem,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<ReplyDraft>,
    /// A newer question marked the item since the draft was started: the
    /// item's question isn't the one the draft answers.
    pub newer: bool,
    /// The item's latest email in the outbox (Phase 5): a reply waiting
    /// for approval, sent, failed or uncertain.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<crate::outbox::OutboxEmail>,
}

const DRAFT: &str = "SELECT item_id, message_id, received, subject, question, quote, to_name,
        to_address, body, created_at, updated_at
    FROM reply_drafts";

fn draft(r: &rusqlite::Row) -> rusqlite::Result<ReplyDraft> {
    Ok(ReplyDraft {
        item_id: r.get(0)?,
        message_id: r.get(1)?,
        received: r.get(2)?,
        subject: r.get(3)?,
        question: r.get(4)?,
        quote: r.get(5)?,
        to_name: r.get(6)?,
        to_address: r.get(7)?,
        body: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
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

    /// Item `id` and its draft, if it has one.
    pub fn draft_view(&self, id: &str) -> Result<DraftView> {
        let Some(item) = self.reply_item(id)? else {
            return Err(crate::StoreError::Invalid(format!(
                "there's no Inbox item `{id}`"
            )));
        };
        let draft = self
            .conn
            .query_row(&format!("{DRAFT} WHERE item_id = ?1"), [id], draft)
            .optional()?;
        let newer = draft.as_ref().is_some_and(|d| {
            d.message_id != item.message_id && time(&item.received) >= time(&d.received)
        });
        let email = self.latest_email_from(crate::outbox::FROM_REPLY_ITEM, id)?;
        Ok(DraftView {
            item,
            draft,
            newer,
            email,
        })
    }

    /// Saves `body` as item `id`'s draft reply to `message_id`.
    ///
    /// The first save starts the draft, answering the item's current
    /// question and addressed to its sender. Later saves change the text
    /// only, while `message_id` is the one the draft answers. Naming the
    /// item's newer question instead answers that one: the draft keeps its
    /// text and takes the newer message and its sender. Any other message
    /// is refused, so a stale editor can't move a draft.
    pub fn save_draft(
        &self,
        id: &str,
        message_id: &str,
        body: &str,
        now: i64,
    ) -> Result<DraftView> {
        let view = self.draft_view(id)?;
        let item = &view.item;
        let retarget = || {
            self.conn.execute(
                "INSERT INTO reply_drafts
                   (item_id, message_id, received, subject, question, quote, to_name,
                    to_address, body, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
                 ON CONFLICT (item_id) DO UPDATE SET
                   message_id = ?2, received = ?3, subject = ?4, question = ?5, quote = ?6,
                   to_name = ?7, to_address = ?8, body = ?9, updated_at = ?10",
                params![
                    id,
                    item.message_id,
                    item.received,
                    item.subject,
                    item.question,
                    item.quote,
                    item.from_name,
                    item.from_address,
                    body,
                    now
                ],
            )
        };
        match &view.draft {
            Some(d) if d.message_id == message_id => {
                self.conn.execute(
                    "UPDATE reply_drafts SET body = ?2, updated_at = ?3 WHERE item_id = ?1",
                    params![id, body, now],
                )?;
            }
            // A new draft, or answering the newer question instead.
            _ if item.message_id == message_id => {
                retarget()?;
            }
            // Started now on a question the editor didn't show yet: answer
            // the current one and let the view show it.
            None => {
                retarget()?;
            }
            Some(d) => {
                return Err(crate::StoreError::Invalid(format!(
                    "this draft answers `{}`, not `{message_id}`",
                    d.message_id
                )));
            }
        }
        self.draft_view(id)
    }

    /// Discards item `id`'s draft, if it has one.
    pub fn discard_draft(&self, id: &str) -> Result<DraftView> {
        self.conn
            .execute("DELETE FROM reply_drafts WHERE item_id = ?1", [id])?;
        self.draft_view(id)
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

    #[test]
    fn a_draft_keeps_its_exact_text_across_reopening_the_store() {
        let dir = std::env::temp_dir().join(format!("replies-draft-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("minicoder.db");
        let text = "Hi Acme,\n\nYes — the export fix ships Thursday. 🚀\n\n  Sam ";
        let id = {
            let store = Store::open(&path).unwrap();
            routine(&store, "wf");
            save(
                &store,
                "wf",
                "r1",
                &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
            );
            let id = store.open_replies().unwrap()[0].id.clone();
            assert!(store.draft_view(&id).unwrap().draft.is_none());
            store.save_draft(&id, "m1", "Hi", 2_000).unwrap();
            let view = store.save_draft(&id, "m1", text, 3_000).unwrap();
            let d = view.draft.unwrap();
            assert_eq!((d.created_at, d.updated_at), (2_000, 3_000));
            id
        };
        let store = Store::open(&path).unwrap();
        let view = store.draft_view(&id).unwrap();
        let d = view.draft.unwrap();
        assert_eq!(d.body, text);
        assert_eq!(d.message_id, "m1");
        assert_eq!(d.to_name, "Acme");
        assert_eq!(d.to_address, "acme@acme.test");
        assert!(!view.newer);
        assert_eq!(store.open_replies().unwrap()[0].draft_saved_at, Some(3_000));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_newer_question_is_flagged_beside_the_draft() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "wf");
        save(
            &store,
            "wf",
            "r1",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        let id = store.open_replies().unwrap()[0].id.clone();
        store.save_draft(&id, "m1", "Thursday.", 2_000).unwrap();
        let mut follow = mark("c1", "m2", "2026-12-04T07:00:00Z");
        follow.from_name = "Dana at Acme".into();
        follow.from_address = "dana@acme.test".into();
        follow.question = "Acme asks for the CSV in UTF-8.".into();
        save(&store, "wf", "r2", &[follow]);

        let view = store.draft_view(&id).unwrap();
        assert!(view.newer);
        assert_eq!(view.item.message_id, "m2");
        assert_eq!(view.item.question, "Acme asks for the CSV in UTF-8.");
        let d = view.draft.as_ref().unwrap();
        assert_eq!(
            (d.message_id.as_str(), d.to_address.as_str()),
            ("m1", "acme@acme.test")
        );
        assert_eq!(d.question, "Acme asks when the export fix ships.");

        // Editing keeps answering m1, still flagged.
        let view = store
            .save_draft(&id, "m1", "Thursday, in UTF-8.", 3_000)
            .unwrap();
        assert!(view.newer);
        assert_eq!(view.draft.as_ref().unwrap().body, "Thursday, in UTF-8.");
        // An unknown message is refused and changes nothing.
        assert!(store.save_draft(&id, "m9", "x", 4_000).is_err());
        // Answering the newer question keeps the text, takes its sender.
        let view = store
            .save_draft(&id, "m2", "Thursday, in UTF-8.", 5_000)
            .unwrap();
        assert!(!view.newer);
        let d = view.draft.unwrap();
        assert_eq!(d.message_id, "m2");
        assert_eq!(d.to_name, "Dana at Acme");
        assert_eq!(d.question, "Acme asks for the CSV in UTF-8.");
        assert_eq!(d.to_address, "dana@acme.test");
        assert_eq!(d.body, "Thursday, in UTF-8.");
        assert_eq!(d.created_at, 2_000);
    }

    #[test]
    fn drafts_outlive_review_and_go_with_the_routine() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "wf");
        save(
            &store,
            "wf",
            "r1",
            &[mark("c1", "m1", "2026-12-04T06:00:00Z")],
        );
        let id = store.open_replies().unwrap()[0].id.clone();
        store.save_draft(&id, "m1", "Kept.", 2_000).unwrap();
        store.review_reply(&id, "m1", 3_000).unwrap();
        assert_eq!(store.draft_view(&id).unwrap().draft.unwrap().body, "Kept.");
        // Reopened by a later question: the draft is back, flagged.
        save(
            &store,
            "wf",
            "r2",
            &[mark("c1", "m2", "2026-12-04T08:00:00Z")],
        );
        let view = store.draft_view(&id).unwrap();
        assert_eq!(view.item.state, "open");
        assert!(view.newer);
        // Discarding it is the person's call.
        assert!(store.discard_draft(&id).unwrap().draft.is_none());
        store.save_draft(&id, "m2", "Again.", 4_000).unwrap();
        store.delete("wf").unwrap();
        let left: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM reply_drafts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }
}
