//! Failures that need a person (docs/ROUTINE-INBOX-PLAN.md, Phase 2): a
//! published routine's runs that failed for a reason the author can fix,
//! grouped so **Inbox** shows one item however many runs hit it.
//!
//! A group is one routine, one reason and one connection. It's open from
//! the first failed run until a later run of that routine uses the
//! connection successfully (`recovered`) or the routine stops running
//! (`retired`); a failure after that opens a new group. Each run counts
//! once: its occurrence is keyed by the run id and saved in the
//! transaction that saves the run, so a restart can't count it twice.

use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use ts_rs::TS;

use crate::{Result, Store};

/// Schema 14: failure groups and the runs in them.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE failure_groups (
        id            TEXT PRIMARY KEY,
        workflow_id   TEXT NOT NULL,
        reason        TEXT NOT NULL,
        connection_id TEXT NOT NULL,
        first_at      INTEGER NOT NULL,
        latest_at     INTEGER NOT NULL,
        latest_run    TEXT NOT NULL,
        occurrences   INTEGER NOT NULL,
        closed_at     INTEGER,
        closed_by     TEXT,
        closed_run    TEXT
    );
    CREATE UNIQUE INDEX failure_groups_open
        ON failure_groups (workflow_id, reason, connection_id) WHERE closed_at IS NULL;
    CREATE TABLE failure_runs (
        run_id    TEXT PRIMARY KEY,
        group_id  TEXT NOT NULL,
        at        INTEGER NOT NULL
    );
    CREATE INDEX failure_runs_by_group ON failure_runs (group_id, at);";

/// What a routine's finished run says about its connections, saved with
/// the run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunFaults {
    /// Why it failed, when a person can fix it: `(reason, connection id)`.
    pub faults: Vec<(String, String)>,
    /// The connections (by id) its steps used successfully.
    pub used: Vec<String>,
}

impl RunFaults {
    pub fn is_empty(&self) -> bool {
        self.faults.is_empty() && self.used.is_empty()
    }
}

/// One group of failures, as **Inbox** and the tests see it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FailureGroup {
    pub id: String,
    pub workflow_id: String,
    /// The routine's (workflow's) name now.
    pub routine: String,
    /// `reauthorize`: the connection's value is missing or was refused.
    pub reason: String,
    pub connection_id: String,
    /// The connection's name now; absent if it was deleted since.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    /// When the first and the latest failed run started (ms since the epoch).
    #[ts(type = "number")]
    pub first_at: i64,
    #[ts(type = "number")]
    pub latest_at: i64,
    /// The latest failed run.
    pub latest_run: String,
    /// How many runs failed this way.
    #[ts(type = "number")]
    pub occurrences: i64,
    /// When it closed, if it has.
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<i64>,
    /// `recovered` (a later run used the connection) or `retired` (the
    /// routine was unpublished).
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_by: Option<String>,
}

const SELECT: &str = "SELECT g.id, g.workflow_id, w.name, g.reason, g.connection_id, c.name,
        g.first_at, g.latest_at, g.latest_run, g.occurrences, g.closed_at, g.closed_by
    FROM failure_groups g
    JOIN workflows w ON w.id = g.workflow_id
    LEFT JOIN connections c ON c.id = g.connection_id";

fn group(r: &rusqlite::Row) -> rusqlite::Result<FailureGroup> {
    Ok(FailureGroup {
        id: r.get(0)?,
        workflow_id: r.get(1)?,
        routine: r.get(2)?,
        reason: r.get(3)?,
        connection_id: r.get(4)?,
        connection: r.get(5)?,
        first_at: r.get(6)?,
        latest_at: r.get(7)?,
        latest_run: r.get(8)?,
        occurrences: r.get(9)?,
        closed_at: r.get(10)?,
        closed_by: r.get(11)?,
    })
}

/// Records what routine run `run_id` (of `workflow_id`, started at `at`)
/// says, in `tx`, the transaction that saves the run. Successful uses
/// close the routine's open groups for those connections first; then each
/// fault joins its open group, or opens one. Saving the same run again
/// counts nothing twice.
pub(crate) fn record(
    tx: &Transaction,
    workflow_id: &str,
    run_id: &str,
    at: i64,
    faults: &RunFaults,
) -> Result<()> {
    for connection in &faults.used {
        tx.execute(
            "UPDATE failure_groups
             SET closed_at = ?3, closed_by = 'recovered', closed_run = ?4
             WHERE workflow_id = ?1 AND connection_id = ?2 AND closed_at IS NULL
               AND latest_at <= ?3",
            params![workflow_id, connection, at, run_id],
        )?;
    }
    for (reason, connection) in &faults.faults {
        let open: Option<String> = tx
            .query_row(
                "SELECT id FROM failure_groups
                 WHERE workflow_id = ?1 AND reason = ?2 AND connection_id = ?3
                   AND closed_at IS NULL",
                params![workflow_id, reason, connection],
                |r| r.get(0),
            )
            .optional()?;
        let id = match open {
            Some(id) => id,
            None => {
                // This run may have been counted in a group that has
                // closed since (saved again after a recovery): leave it.
                let counted: Option<String> = tx
                    .query_row(
                        "SELECT group_id FROM failure_runs WHERE run_id = ?1",
                        [run_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if counted.is_some() {
                    continue;
                }
                let id = uuid::Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO failure_groups
                       (id, workflow_id, reason, connection_id, first_at, latest_at,
                        latest_run, occurrences)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, 0)",
                    params![id, workflow_id, reason, connection, at, run_id],
                )?;
                id
            }
        };
        let added = tx.execute(
            "INSERT OR IGNORE INTO failure_runs (run_id, group_id, at) VALUES (?1, ?2, ?3)",
            params![run_id, id, at],
        )?;
        if added == 1 {
            tx.execute(
                "UPDATE failure_groups
                 SET occurrences = occurrences + 1,
                     first_at = MIN(first_at, ?2),
                     latest_run = CASE WHEN ?2 >= latest_at THEN ?3 ELSE latest_run END,
                     latest_at = MAX(latest_at, ?2)
                 WHERE id = ?1",
                params![id, at, run_id],
            )?;
        }
    }
    Ok(())
}

impl Store {
    /// The open failure groups of every routine, latest failure first.
    pub fn open_failures(&self) -> Result<Vec<FailureGroup>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{SELECT} WHERE g.closed_at IS NULL ORDER BY g.latest_at DESC, g.id"
        ))?;
        let rows = stmt.query_map([], group)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One failure group, open or closed.
    pub fn failure_group(&self, id: &str) -> Result<Option<FailureGroup>> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("{SELECT} WHERE g.id = ?1"))?;
        Ok(stmt.query_row([id], group).optional()?)
    }

    /// A routine's failure groups, open and closed, newest first.
    pub fn failure_groups(&self, workflow_id: &str) -> Result<Vec<FailureGroup>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{SELECT} WHERE g.workflow_id = ?1 ORDER BY g.first_at DESC, g.id"
        ))?;
        let rows = stmt.query_map([workflow_id], group)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The runs counted in a group, oldest first.
    pub fn failure_runs(&self, group_id: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT run_id FROM failure_runs WHERE group_id = ?1 ORDER BY at, run_id",
        )?;
        let rows = stmt.query_map([group_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Closes a routine's open groups because it stopped running.
    pub fn retire_failures(&self, workflow_id: &str, now: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE failure_groups SET closed_at = ?2, closed_by = 'retired'
             WHERE workflow_id = ?1 AND closed_at IS NULL",
            params![workflow_id, now],
        )?)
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

    fn save(store: &Store, wf: &str, run: &str, at: i64, faults: RunFaults) {
        let tx = store.conn.unchecked_transaction().unwrap();
        record(&tx, wf, run, at, &faults).unwrap();
        tx.commit().unwrap();
    }

    fn refused(connection: &str) -> RunFaults {
        RunFaults {
            faults: vec![("reauthorize".into(), connection.into())],
            used: vec![],
        }
    }

    fn used(connection: &str) -> RunFaults {
        RunFaults {
            faults: vec![],
            used: vec![connection.into()],
        }
    }

    #[test]
    fn failures_group_count_once_and_close_on_recovery() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "a");
        routine(&store, "b");
        save(&store, "a", "r1", 100, refused("gh"));
        save(&store, "a", "r2", 200, refused("gh"));
        // Saved again (a restart): not counted twice.
        save(&store, "a", "r2", 200, refused("gh"));
        save(&store, "a", "r3", 300, refused("gh"));
        save(&store, "b", "s1", 250, refused("gh"));
        let open = store.open_failures().unwrap();
        assert_eq!(open.len(), 2);
        let a = open.iter().find(|g| g.workflow_id == "a").unwrap();
        assert_eq!(
            (
                a.occurrences,
                a.first_at,
                a.latest_at,
                a.latest_run.as_str()
            ),
            (3, 100, 300, "r3")
        );
        assert_eq!(store.failure_runs(&a.id).unwrap(), ["r1", "r2", "r3"]);

        // A later run of the same routine uses the connection: closed.
        // Routine b's stays open.
        save(&store, "a", "r4", 400, used("gh"));
        let open = store.open_failures().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].workflow_id, "b");
        let closed = &store.failure_groups("a").unwrap()[0];
        assert_eq!(
            (closed.closed_at, closed.closed_by.as_deref()),
            (Some(400), Some("recovered"))
        );
        // r3 saved again after the recovery doesn't reopen anything.
        save(&store, "a", "r3", 300, refused("gh"));
        assert_eq!(store.open_failures().unwrap().len(), 1);

        // It comes back: a new group.
        save(&store, "a", "r5", 500, refused("gh"));
        let groups = store.failure_groups("a").unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].occurrences, groups[0].closed_at), (1, None));

        // Unpublished: retired.
        assert_eq!(store.retire_failures("a", 600).unwrap(), 1);
        assert_eq!(store.open_failures().unwrap().len(), 1);
    }
}
