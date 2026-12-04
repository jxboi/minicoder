//! Desktop alerts for **Inbox** (docs/ROUTINE-INBOX-PLAN.md, Phase 3):
//! what the desktop did about each item the first time it saw it, so an
//! item alerts at most once, across restarts.
//!
//! The desktop claims an item before it alerts (`claim_alert`), so two
//! sweeps can't both send one; it then records how delivery went.

use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

/// Schema 15: one row per Inbox item the desktop has seen.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE inbox_alerts (
        kind     TEXT NOT NULL,
        item_id  TEXT NOT NULL,
        outcome  TEXT NOT NULL,
        at       INTEGER NOT NULL,
        PRIMARY KEY (kind, item_id)
    );";

/// What became of an item's alert.
pub mod outcome {
    /// Seen without an alert: its kind's alerts were off, or it was
    /// already waiting when the desktop started.
    pub const QUIET: &str = "quiet";
    /// Claimed, and being sent.
    pub const SENDING: &str = "sending";
    pub const SENT: &str = "sent";
    /// The system refused it (notifications not allowed); it's in Inbox.
    pub const FAILED: &str = "failed";
}

impl Store {
    /// Records the first sight of an item (`kind` is `label` or
    /// `failure`). True if this call recorded it; false if it was seen
    /// before, whatever happened then.
    pub fn claim_alert(&self, kind: &str, item_id: &str, outcome: &str, at: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "INSERT OR IGNORE INTO inbox_alerts (kind, item_id, outcome, at) VALUES (?1, ?2, ?3, ?4)",
            params![kind, item_id, outcome, at],
        )? == 1)
    }

    /// Records how sending a claimed alert went.
    pub fn alert_delivered(&self, kind: &str, item_id: &str, outcome: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE inbox_alerts SET outcome = ?3 WHERE kind = ?1 AND item_id = ?2",
            params![kind, item_id, outcome],
        )?;
        Ok(())
    }

    /// What became of an item's alert, if it was seen.
    pub fn alert_outcome(&self, kind: &str, item_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT outcome FROM inbox_alerts WHERE kind = ?1 AND item_id = ?2",
                params![kind, item_id],
                |r| r.get(0),
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_is_claimed_once() {
        let store = Store::open_in_memory().unwrap();
        assert!(
            store
                .claim_alert("failure", "g1", outcome::SENDING, 1)
                .unwrap()
        );
        assert!(
            !store
                .claim_alert("failure", "g1", outcome::QUIET, 2)
                .unwrap()
        );
        // The same id of another kind is another item.
        assert!(store.claim_alert("label", "g1", outcome::QUIET, 2).unwrap());
        store
            .alert_delivered("failure", "g1", outcome::SENT)
            .unwrap();
        assert_eq!(
            store.alert_outcome("failure", "g1").unwrap().as_deref(),
            Some(outcome::SENT)
        );
        assert_eq!(store.alert_outcome("failure", "g2").unwrap(), None);
    }
}
