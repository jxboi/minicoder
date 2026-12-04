//! Saved workflow tests (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 6): a
//! trigger node, the input it emits (redacted as the user chose) and what
//! the run should do, kept per workflow.
//!
//! Test cases are kept apart from the runs they were captured from: saving
//! a run ([`Store::save_run`]) prunes History and the runner's queue, never
//! a test. Only deleting the test or its workflow removes it. The
//! assertions are stored as JSON, so their shape can grow without a
//! migration; `flow_app::cases` reads them.

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::{Result, Store, StoreError};

/// One saved test case.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredCase {
    pub id: String,
    pub workflow_id: String,
    pub name: String,
    /// The trigger node the case starts at.
    pub trigger_node: String,
    /// What the trigger emits, with redacted values already replaced.
    pub input: Value,
    /// JSON pointers into `input` whose values were redacted.
    pub redacted: Vec<String>,
    /// What the run should do.
    pub expectations: Value,
    /// The History run it was captured from (which may be gone since).
    pub source_run_id: Option<String>,
    /// What nodes that read outside services emitted in that run, by node
    /// id (their output ports): replayed instead of read again, so the
    /// test runs offline. An empty object for cases without any.
    pub recorded: Value,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Store {
    /// Saves a test case, replacing one with the same id.
    pub fn save_case(&self, case: &StoredCase) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO workflow_tests
               (id, workflow_id, name, trigger_node, input, redacted, expectations,
                source_run_id, created_at, updated_at, recorded)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                case.id,
                case.workflow_id,
                case.name,
                case.trigger_node,
                serde_json::to_string(&case.input)?,
                serde_json::to_string(&case.redacted)?,
                serde_json::to_string(&case.expectations)?,
                case.source_run_id,
                case.created_at,
                case.updated_at,
                serde_json::to_string(&case.recorded)?,
            ],
        )?;
        Ok(())
    }

    /// A workflow's test cases, oldest first.
    pub fn cases(&self, workflow_id: &str) -> Result<Vec<StoredCase>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, workflow_id, name, trigger_node, input, redacted, expectations,
                    source_run_id, created_at, updated_at, recorded
             FROM workflow_tests WHERE workflow_id = ?1 ORDER BY created_at, rowid",
        )?;
        let rows = stmt.query_map([workflow_id], case_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn case(&self, id: &str) -> Result<StoredCase> {
        self.conn
            .query_row(
                "SELECT id, workflow_id, name, trigger_node, input, redacted, expectations,
                        source_run_id, created_at, updated_at, recorded
                 FROM workflow_tests WHERE id = ?1",
                [id],
                case_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::Invalid(format!("test `{id}` not found")))?
    }

    pub fn delete_case(&self, id: &str) -> Result<()> {
        match self
            .conn
            .execute("DELETE FROM workflow_tests WHERE id = ?1", [id])?
        {
            0 => Err(StoreError::Invalid(format!("test `{id}` not found"))),
            _ => Ok(()),
        }
    }

    /// How many test cases each workflow has, for those with any.
    pub fn case_counts(&self) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT workflow_id, COUNT(*) FROM workflow_tests GROUP BY workflow_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn case_row(r: &rusqlite::Row) -> rusqlite::Result<Result<StoredCase>> {
    let input: String = r.get(4)?;
    let redacted: String = r.get(5)?;
    let expectations: String = r.get(6)?;
    let (id, workflow_id, name, trigger_node) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
    let (source_run_id, created_at, updated_at) = (r.get(7)?, r.get(8)?, r.get(9)?);
    let recorded: String = r.get(10)?;
    Ok((|| {
        Ok(StoredCase {
            id,
            workflow_id,
            name,
            trigger_node,
            input: serde_json::from_str(&input)?,
            redacted: serde_json::from_str(&redacted)?,
            expectations: serde_json::from_str(&expectations)?,
            source_run_id,
            recorded: serde_json::from_str(&recorded)?,
            created_at,
            updated_at,
        })
    })())
}

/// Schema 10 (Phase 6): saved test cases, kept apart from History.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE workflow_tests (
        id            TEXT PRIMARY KEY,
        workflow_id   TEXT NOT NULL,
        name          TEXT NOT NULL,
        trigger_node  TEXT NOT NULL,
        input         TEXT NOT NULL,
        redacted      TEXT NOT NULL,
        expectations  TEXT NOT NULL,
        source_run_id TEXT,
        created_at    INTEGER NOT NULL,
        updated_at    INTEGER NOT NULL
    );
    CREATE INDEX workflow_tests_by_workflow ON workflow_tests (workflow_id, created_at);";

/// Schema 11 (GitHub issues digest, Phase 1): the outside reads a case
/// recorded, replayed offline.
pub(crate) const MIGRATION_RECORDED: &str =
    "ALTER TABLE workflow_tests ADD COLUMN recorded TEXT NOT NULL DEFAULT '{}';";

#[cfg(test)]
mod tests {
    use super::*;
    use flow_core::run::{RunRecord, RunStatus};
    use serde_json::json;

    fn case(id: &str, workflow: &str) -> StoredCase {
        StoredCase {
            recorded: json!({}),
            id: id.into(),
            workflow_id: workflow.into(),
            name: format!("case {id}"),
            trigger_node: "hook".into(),
            input: json!({ "body": { "weightKg": 20 }, "headers": { "x-token": "[redacted]" } }),
            redacted: vec!["/headers/x-token".into()],
            expectations: json!([{ "kind": "branch", "node": "threshold", "port": "true" }]),
            source_run_id: Some("run-1".into()),
            created_at: 1,
            updated_at: 1,
        }
    }

    fn run(id: &str, workflow: &str, at: i64) -> RunRecord {
        RunRecord {
            id: id.into(),
            workflow_id: workflow.into(),
            started_at: at,
            duration_ms: 1,
            status: RunStatus::Succeeded,
            error: None,
            input: Value::Null,
            from_node: None,
            trigger: None,
            workflow: Default::default(),
            nodes: Default::default(),
            waits: Vec::new(),
        }
    }

    #[test]
    fn cases_round_trip_and_outlive_history_pruning() {
        let store = Store::open_in_memory().unwrap();
        let wf = store.create("Shipment Intake").unwrap();
        store.save_run(&run("run-1", &wf.id, 1)).unwrap();
        store.save_case(&case("a", &wf.id)).unwrap();
        store.save_case(&case("b", &wf.id)).unwrap();
        assert_eq!(
            store.cases(&wf.id).unwrap(),
            [case("a", &wf.id), case("b", &wf.id)]
        );
        assert_eq!(store.case_counts().unwrap(), [(wf.id.clone(), 2)]);

        // History moves on past the run the case came from.
        for i in 0..(crate::RUNS_KEPT as i64 + 5) {
            store
                .save_run(&run(&format!("later-{i}"), &wf.id, 10 + i))
                .unwrap();
        }
        assert!(store.load_run("run-1").is_err());
        store.prune_queue(&wf.id).unwrap();
        assert_eq!(store.cases(&wf.id).unwrap().len(), 2);
        assert_eq!(store.case("a").unwrap().redacted, ["/headers/x-token"]);

        store.delete_case("a").unwrap();
        assert!(store.delete_case("a").is_err());
        assert_eq!(store.cases(&wf.id).unwrap(), [case("b", &wf.id)]);

        // Deleting the workflow takes its tests with it.
        store.delete(&wf.id).unwrap();
        assert!(store.cases(&wf.id).unwrap().is_empty());
    }
}
