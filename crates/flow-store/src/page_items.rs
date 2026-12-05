//! Notion pages flagged for a look (docs/NOTION-CONNECTOR-PLAN.md, Phase
//! 3), as **Inbox** review items: one per routine and page, with the same
//! item model as the mail review items in [`crate::replies`].
//!
//! A published routine's run with **Flag when…** rules lists the pages a
//! rule raised, each with what raised it (the rule, the property, its old
//! and new values) and when (`at`). Saving the run, in the transaction
//! that saves it and only when its catch-up checkpoint moves, opens an item
//! for a page the routine hasn't flagged before, or brings the open one up
//! to date. **Reviewed** records the page's `last_edited_time` and the
//! raise the person saw. The item stays closed while runs raise nothing
//! newer, and reopens when a later change matches a rule again. A page the
//! run lists as gone (archived, trashed or left the database) closes its
//! open item. Unpublishing retires a routine's open items; deleting the
//! workflow deletes them.
//!
//! Only what the flag carries is kept: the page's id, title and link, and
//! the property values that raised it. Never page text.

use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Result, Store};

/// Schema 17: page review items.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE page_items (
        id              TEXT PRIMARY KEY,
        workflow_id     TEXT NOT NULL,
        node_id         TEXT NOT NULL,
        page_id         TEXT NOT NULL,
        state           TEXT NOT NULL,
        database        TEXT NOT NULL,
        title           TEXT NOT NULL,
        url             TEXT,
        last_edited     TEXT NOT NULL,
        raised          TEXT NOT NULL,
        raised_at       TEXT NOT NULL,
        run_id          TEXT NOT NULL,
        opened_at       INTEGER NOT NULL,
        updated_at      INTEGER NOT NULL,
        reviewed_edited TEXT,
        reviewed_raised TEXT,
        reviewed_at     INTEGER,
        reopened        INTEGER NOT NULL DEFAULT 0
    );
    CREATE UNIQUE INDEX page_items_page ON page_items (workflow_id, page_id);
    CREATE INDEX page_items_open ON page_items (state, raised_at);";

/// What raised a page: a rule, the property it read, and the property's
/// old and new values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PageRaise {
    /// `becomes`, `new` or `due`.
    pub rule: String,
    /// The rule in a phrase: "Status becomes Urgent".
    pub text: String,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub property: Option<String>,
    #[serde(default)]
    pub old: serde_json::Value,
    #[serde(default)]
    pub new: serde_json::Value,
    /// When it happened (RFC 3339, UTC).
    #[serde(default)]
    pub at: String,
}

/// A page a run flagged, before it's saved.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewFlag {
    pub node_id: String,
    pub page_id: String,
    /// The database's name, for showing.
    pub database: String,
    pub title: String,
    pub url: Option<String>,
    pub last_edited: String,
    pub raised: Vec<PageRaise>,
}

impl NewFlag {
    /// When the latest of its raises happened.
    fn raised_at(&self) -> String {
        self.raised
            .iter()
            .map(|r| time(&r.at))
            .chain([time(&self.last_edited)])
            .max()
            .unwrap_or_default()
            .to_string()
    }
}

/// What a run's catch-up steps flagged, and which pages they listed as
/// gone, by step. Recorded only for steps whose checkpoint moved.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunPages {
    pub flags: Vec<NewFlag>,
    /// `(node id, page id)` of pages that left.
    pub gone: Vec<(String, String)>,
}

impl RunPages {
    pub fn is_empty(&self) -> bool {
        self.flags.is_empty() && self.gone.is_empty()
    }
}

/// One page review item, as **Inbox** and the tests see it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PageItem {
    pub id: String,
    pub workflow_id: String,
    /// The routine's (workflow's) name now.
    pub routine: String,
    pub node_id: String,
    pub page_id: String,
    /// `open`, `reviewed`, `gone` (the page left the database) or
    /// `retired` (the routine was unpublished).
    pub state: String,
    pub database: String,
    pub title: String,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The page's `last_edited_time` when it was last flagged.
    pub last_edited: String,
    /// What raised it, latest run's.
    pub raised: Vec<PageRaise>,
    /// When the latest raise happened: what **Reviewed** names.
    pub raised_at: String,
    /// The latest run that flagged it.
    pub run_id: String,
    /// When it last opened (ms since the epoch).
    #[ts(type = "number")]
    pub opened_at: i64,
    /// The page's `last_edited_time` the person reviewed, and when.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed_edited: Option<String>,
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed_at: Option<i64>,
    /// How many times a later change reopened it after review.
    #[ts(type = "number")]
    pub reopened: i64,
}

const SELECT: &str = "SELECT p.id, p.workflow_id, w.name, p.node_id, p.page_id, p.state,
        p.database, p.title, p.url, p.last_edited, p.raised, p.raised_at, p.run_id,
        p.opened_at, p.reviewed_edited, p.reviewed_at, p.reopened
    FROM page_items p
    JOIN workflows w ON w.id = p.workflow_id";

fn item(r: &rusqlite::Row) -> rusqlite::Result<PageItem> {
    let raised: String = r.get(10)?;
    Ok(PageItem {
        id: r.get(0)?,
        workflow_id: r.get(1)?,
        routine: r.get(2)?,
        node_id: r.get(3)?,
        page_id: r.get(4)?,
        state: r.get(5)?,
        database: r.get(6)?,
        title: r.get(7)?,
        url: r.get(8)?,
        last_edited: r.get(9)?,
        raised: serde_json::from_str(&raised).unwrap_or_default(),
        raised_at: r.get(11)?,
        run_id: r.get(12)?,
        opened_at: r.get(13)?,
        reviewed_edited: r.get(14)?,
        reviewed_at: r.get(15)?,
        reopened: r.get(16)?,
    })
}

/// A time as Notion gives it (`2026-12-05T08:00:00.000Z`), comparable as
/// text; anything else is older than everything.
fn time(t: &str) -> &str {
    let b = t.as_bytes();
    if b.len() >= 20 && b[4] == b'-' && b[10] == b'T' && t.ends_with('Z') {
        t
    } else {
        ""
    }
}

/// Records what run `run_id` of `workflow_id` flagged and found gone, in
/// `tx`, the transaction that saves the run. Saving the same run again
/// changes nothing more.
pub(crate) fn record(
    tx: &Transaction,
    workflow_id: &str,
    run_id: &str,
    now: i64,
    pages: &RunPages,
) -> Result<()> {
    for f in &pages.flags {
        let raised = serde_json::to_string(&f.raised)?;
        let raised_at = f.raised_at();
        let existing: Option<(String, String, String, Option<String>)> = tx
            .query_row(
                "SELECT id, state, raised_at, reviewed_raised FROM page_items
                 WHERE workflow_id = ?1 AND page_id = ?2",
                params![workflow_id, f.page_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((id, state, was_raised, reviewed_raised)) = existing else {
            tx.execute(
                "INSERT INTO page_items
                   (id, workflow_id, node_id, page_id, state, database, title, url, last_edited,
                    raised, raised_at, run_id, opened_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                params![
                    uuid::Uuid::new_v4().to_string(),
                    workflow_id,
                    f.node_id,
                    f.page_id,
                    f.database,
                    f.title,
                    f.url,
                    f.last_edited,
                    raised,
                    raised_at,
                    run_id,
                    now
                ],
            )?;
            continue;
        };
        let reopens = match state.as_str() {
            // A later change matched a rule again.
            "reviewed" => reviewed_raised.is_none_or(|r| time(&raised_at) > time(&r)),
            // The page came back, or the routine runs again after it was
            // unpublished.
            "gone" | "retired" => true,
            _ => false,
        };
        if reopens {
            tx.execute(
                "UPDATE page_items
                 SET state = 'open', node_id = ?2, database = ?3, title = ?4, url = ?5,
                     last_edited = ?6, raised = ?7, raised_at = ?8, run_id = ?9,
                     opened_at = ?10, updated_at = ?10,
                     reopened = reopened + CASE WHEN state = 'reviewed' THEN 1 ELSE 0 END
                 WHERE id = ?1",
                params![
                    id,
                    f.node_id,
                    f.database,
                    f.title,
                    f.url,
                    f.last_edited,
                    raised,
                    raised_at,
                    run_id,
                    now
                ],
            )?;
        } else if state == "open" && time(&raised_at) >= time(&was_raised) {
            // Still open: show the latest raise.
            tx.execute(
                "UPDATE page_items
                 SET node_id = ?2, database = ?3, title = ?4, url = ?5, last_edited = ?6,
                     raised = ?7, raised_at = ?8, run_id = ?9, updated_at = ?10
                 WHERE id = ?1",
                params![
                    id,
                    f.node_id,
                    f.database,
                    f.title,
                    f.url,
                    f.last_edited,
                    raised,
                    raised_at,
                    run_id,
                    now
                ],
            )?;
        }
    }
    for (_, page_id) in &pages.gone {
        tx.execute(
            "UPDATE page_items SET state = 'gone', run_id = ?3, updated_at = ?4
             WHERE workflow_id = ?1 AND page_id = ?2 AND state = 'open'",
            params![workflow_id, page_id, run_id, now],
        )?;
    }
    Ok(())
}

/// What marking a page item reviewed did.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(tag = "outcome", content = "item", rename_all = "camelCase")]
#[ts(export)]
pub enum PageReviewed {
    /// It was open on that raise and is now reviewed.
    Now(PageItem),
    /// Nothing changed: it was reviewed, gone or retired already.
    Already(PageItem),
    /// Nothing changed: a later change raised it since the person saw it.
    Newer(PageItem),
}

impl Store {
    /// Every routine's open page items, latest raise first.
    pub fn open_page_items(&self) -> Result<Vec<PageItem>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{SELECT} WHERE p.state = 'open' ORDER BY p.raised_at DESC, p.id"
        ))?;
        let rows = stmt.query_map([], item)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A routine's page items in any state, latest raise first.
    pub fn page_items(&self, workflow_id: &str) -> Result<Vec<PageItem>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{SELECT} WHERE p.workflow_id = ?1 ORDER BY p.raised_at DESC, p.id"
        ))?;
        let rows = stmt.query_map([workflow_id], item)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn page_item(&self, id: &str) -> Result<Option<PageItem>> {
        Ok(self
            .conn
            .query_row(&format!("{SELECT} WHERE p.id = ?1"), [id], item)
            .optional()?)
    }

    /// Marks item `id` reviewed, if it's still open on the raise the person
    /// saw (`raised_at`): records the page's `last_edited_time` with it.
    pub fn review_page(&self, id: &str, raised_at: &str, now: i64) -> Result<PageReviewed> {
        let changed = self.conn.execute(
            "UPDATE page_items
             SET state = 'reviewed', reviewed_edited = last_edited,
                 reviewed_raised = raised_at, reviewed_at = ?3, updated_at = ?3
             WHERE id = ?1 AND state = 'open' AND raised_at = ?2",
            params![id, raised_at, now],
        )?;
        let Some(after) = self.page_item(id)? else {
            return Err(crate::StoreError::Invalid(format!(
                "there's no Inbox item `{id}`"
            )));
        };
        Ok(if changed == 1 {
            PageReviewed::Now(after)
        } else if after.state == "open" {
            PageReviewed::Newer(after)
        } else {
            PageReviewed::Already(after)
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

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

    fn save(store: &Store, run: &str, pages: RunPages) {
        let tx = store.conn.unchecked_transaction().unwrap();
        record(&tx, "wf", run, 1_000, &pages).unwrap();
        tx.commit().unwrap();
    }

    fn t(minute: u32) -> String {
        format!("2026-12-05T08:{minute:02}:00.000Z")
    }

    fn flag(page: &str, edited: u32, old: &str, new: &str) -> RunPages {
        RunPages {
            flags: vec![NewFlag {
                node_id: "notion".into(),
                page_id: page.into(),
                database: "Customer Feedback".into(),
                title: "Checkout fails".into(),
                url: Some(format!("https://www.notion.so/{page}")),
                last_edited: t(edited),
                raised: vec![PageRaise {
                    rule: "becomes".into(),
                    text: "Status becomes Urgent".into(),
                    property: Some("Status".into()),
                    old: json!(old),
                    new: json!(new),
                    at: t(edited),
                }],
            }],
            gone: vec![],
        }
    }

    #[test]
    fn reviewed_stays_closed_until_a_later_change_raises_it_again() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "wf");
        save(&store, "r1", flag("p1", 1, "Planned", "Urgent"));
        let open = store.open_page_items().unwrap();
        assert_eq!(open.len(), 1);
        let item = &open[0];
        assert_eq!(
            (item.state.as_str(), item.raised_at.as_str()),
            ("open", t(1).as_str())
        );
        assert_eq!(item.raised[0].old, json!("Planned"));

        // Reviewed on the raise the person saw; again is a no-op.
        let PageReviewed::Now(done) = store.review_page(&item.id, &t(1), 5).unwrap() else {
            panic!()
        };
        assert_eq!(done.reviewed_edited.as_deref(), Some(t(1).as_str()));
        assert!(matches!(
            store.review_page(&item.id, &t(1), 6).unwrap(),
            PageReviewed::Already(_)
        ));
        // The same raise again (a rerun): stays closed.
        save(&store, "r2", flag("p1", 1, "Planned", "Urgent"));
        assert!(store.open_page_items().unwrap().is_empty());
        // A later change that matches again: the same item reopens.
        save(&store, "r3", flag("p1", 9, "Blocked", "Urgent"));
        let open = store.open_page_items().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, item.id);
        assert_eq!(open[0].reopened, 1);
        assert_eq!(open[0].run_id, "r3");
        // Reviewing what the person saw before is refused.
        assert!(matches!(
            store.review_page(&item.id, &t(1), 7).unwrap(),
            PageReviewed::Newer(_)
        ));
    }

    #[test]
    fn a_gone_page_closes_its_open_item_and_a_restored_one_reopens() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "wf");
        save(&store, "r1", flag("p1", 1, "Planned", "Urgent"));
        save(&store, "r1", flag("p2", 2, "Planned", "Urgent"));
        save(
            &store,
            "r2",
            RunPages {
                flags: vec![],
                gone: vec![("notion".into(), "p1".into())],
            },
        );
        let all = store.page_items("wf").unwrap();
        let state = |p: &str| all.iter().find(|i| i.page_id == p).unwrap().state.clone();
        assert_eq!(state("p1"), "gone");
        assert_eq!(state("p2"), "open");
        // Restored and raised again: it opens.
        save(&store, "r3", flag("p1", 5, "", "Urgent"));
        assert_eq!(store.open_page_items().unwrap().len(), 2);
    }
}
