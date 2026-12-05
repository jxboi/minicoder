//! Digest baselines (docs/GITHUB-ISSUES-DIGEST-PLAN.md, Phase 3): what the
//! last successful digest of a published routine saw, one row per routine
//! and **List GitHub issues** node. A run compares with the baseline and
//! proposes the next one; [`Store::save_run_advancing`] saves the run and
//! moves the baseline in one transaction, and only from the version the
//! run compared with, so a run that overlapped a newer one can't put an
//! older baseline back.

use flow_core::run::RunRecord;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::{Result, Store, now_ms};

/// Schema 12: digest baselines.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE digest_baselines (
        workflow_id  TEXT NOT NULL,
        node_id      TEXT NOT NULL,
        version      INTEGER NOT NULL,
        baseline     TEXT NOT NULL,
        run_id       TEXT NOT NULL,
        saved_at     INTEGER NOT NULL,
        PRIMARY KEY (workflow_id, node_id)
    );";

/// A stored baseline.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredBaseline {
    /// Starts at 1 and goes up by one each time a digest advances it.
    pub version: i64,
    pub baseline: Value,
    /// The run whose digest set it.
    pub run_id: String,
    pub saved_at: i64,
}

/// A run's proposal to move a baseline.
#[derive(Debug, Clone, PartialEq)]
pub struct Advance {
    pub workflow_id: String,
    pub node_id: String,
    /// The version the run compared with; 0 when there was none.
    pub based_on: i64,
    pub baseline: Value,
}

impl Store {
    pub fn baseline(&self, workflow_id: &str, node_id: &str) -> Result<Option<StoredBaseline>> {
        self.conn
            .query_row(
                "SELECT version, baseline, run_id, saved_at FROM digest_baselines
                 WHERE workflow_id = ?1 AND node_id = ?2",
                params![workflow_id, node_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?
            .map(|(version, baseline, run_id, saved_at)| {
                Ok(StoredBaseline {
                    version,
                    baseline: serde_json::from_str(&baseline)?,
                    run_id,
                    saved_at,
                })
            })
            .transpose()
    }

    /// Whether `run_id` is a run the background runner dispatched (it has
    /// a queue row), as opposed to a Preview or test run.
    pub fn is_routine_run(&self, run_id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM run_queue WHERE run_id = ?1",
                [run_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Saves `run` and applies `advances`, in one transaction. A baseline
    /// moves only if it is still at the version the run compared with;
    /// returns, for each advance, whether it moved.
    pub fn save_run_advancing(&self, run: &RunRecord, advances: &[Advance]) -> Result<Vec<bool>> {
        self.save_run_digest(
            run,
            advances,
            &[],
            &crate::failures::RunFaults::default(),
            &[],
            &crate::page_items::RunPages::default(),
        )
    }

    /// [`Store::save_run_advancing`], and saves the label proposals the
    /// run made (see [`crate::labels`]) in the same transaction, with its
    /// faults, reply marks and flagged Notion pages. A step's flagged pages
    /// count only if its checkpoint moved: a run whose catch-up lost to
    /// another raises nothing.
    pub fn save_run_digest(
        &self,
        run: &RunRecord,
        advances: &[Advance],
        proposals: &[crate::labels::NewProposal],
        faults: &crate::failures::RunFaults,
        marks: &[crate::replies::NewMark],
        pages: &crate::page_items::RunPages,
    ) -> Result<Vec<bool>> {
        let tx = self.conn.unchecked_transaction()?;
        self.save_run(run)?;
        crate::labels::insert(&tx, &run.id, proposals, now_ms())?;
        crate::failures::record(&tx, &run.workflow_id, &run.id, run.started_at, faults)?;
        crate::replies::record(&tx, &run.workflow_id, &run.id, now_ms(), marks)?;
        let mut moved = Vec::with_capacity(advances.len());
        for a in advances {
            let baseline = serde_json::to_string(&a.baseline)?;
            let changed = if a.based_on == 0 {
                tx.execute(
                    "INSERT OR IGNORE INTO digest_baselines
                       (workflow_id, node_id, version, baseline, run_id, saved_at)
                     VALUES (?1, ?2, 1, ?3, ?4, ?5)",
                    params![a.workflow_id, a.node_id, baseline, run.id, now_ms()],
                )?
            } else {
                tx.execute(
                    "UPDATE digest_baselines
                     SET version = version + 1, baseline = ?3, run_id = ?4, saved_at = ?5
                     WHERE workflow_id = ?1 AND node_id = ?2 AND version = ?6",
                    params![
                        a.workflow_id,
                        a.node_id,
                        baseline,
                        run.id,
                        now_ms(),
                        a.based_on
                    ],
                )?
            };
            moved.push(changed == 1);
        }
        if !pages.is_empty() {
            let committed = |node: &str| {
                advances
                    .iter()
                    .zip(&moved)
                    .any(|(a, m)| *m && a.node_id == node)
            };
            let pages = crate::page_items::RunPages {
                flags: pages
                    .flags
                    .iter()
                    .filter(|f| committed(&f.node_id))
                    .cloned()
                    .collect(),
                gone: pages
                    .gone
                    .iter()
                    .filter(|(node, _)| committed(node))
                    .cloned()
                    .collect(),
            };
            crate::page_items::record(&tx, &run.workflow_id, &run.id, now_ms(), &pages)?;
        }
        tx.commit()?;
        Ok(moved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(id: &str) -> RunRecord {
        serde_json::from_value(json!({
            "id": id,
            "workflowId": "wf",
            "workflow": { "id": "wf", "name": "wf", "nodes": [], "edges": [] },
            "status": "succeeded",
            "startedAt": 1,
            "durationMs": 1,
            "input": null,
            "nodes": {},
        }))
        .unwrap()
    }

    fn advance(based_on: i64, open: &[i64]) -> Advance {
        Advance {
            workflow_id: "wf".into(),
            node_id: "issues".into(),
            based_on,
            baseline: json!({ "open": open }),
        }
    }

    #[test]
    fn a_baseline_moves_only_from_the_version_a_run_compared_with() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.baseline("wf", "issues").unwrap(), None);
        // The first digest sets it.
        assert_eq!(
            store
                .save_run_advancing(&run("r1"), &[advance(0, &[10, 11])])
                .unwrap(),
            [true]
        );
        let b = store.baseline("wf", "issues").unwrap().unwrap();
        assert_eq!((b.version, b.run_id.as_str()), (1, "r1"));
        // Two runs compared with version 1: the first to save moves it…
        assert_eq!(
            store
                .save_run_advancing(&run("r3"), &[advance(1, &[11, 12])])
                .unwrap(),
            [true]
        );
        // …and the other, though saved later, can't put its baseline back.
        assert_eq!(
            store
                .save_run_advancing(&run("r2"), &[advance(1, &[10, 11])])
                .unwrap(),
            [false]
        );
        let b = store.baseline("wf", "issues").unwrap().unwrap();
        assert_eq!((b.version, b.run_id.as_str()), (2, "r3"));
        assert_eq!(b.baseline, json!({ "open": [11, 12] }));
        // A second "first digest" doesn't replace an existing baseline.
        assert_eq!(
            store
                .save_run_advancing(&run("r4"), &[advance(0, &[1])])
                .unwrap(),
            [false]
        );
        // The runs were saved either way.
        assert!(store.load_run("r2").is_ok());
        assert!(store.load_run("r4").is_ok());
    }
}
