//! SQLite persistence for workflows, their run history and connection
//! metadata (never secret values; those live in the OS keychain), the
//! values workflows remember between runs, and MCP server settings. One row per
//! workflow and per run; graphs and traces are stored as JSON so the
//! schema doesn't churn as node types evolve. Embedded chunks for the
//! retrieval nodes live here too (see `vectors.rs`).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use flow_core::run::{RunRecord, RunStatus, RunSummary};
use flow_core::{Edge, Frame, Node, Workflow};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub mod cases;
pub mod chats;
pub mod choice;
pub mod digest;
pub mod events;
pub mod failures;
pub mod labels;
pub mod lists;
mod memory;
pub mod mini_app_templates;
pub mod mini_apps;
pub mod outbox;
pub mod page_items;
pub mod people;
pub mod replies;
pub mod routines;
pub mod summary;
mod vectors;
pub mod waitlist;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("workflow `{0}` not found")]
    NotFound(String),
    #[error("run `{0}` not found")]
    RunNotFound(String),
    #[error("connection `{0}` not found")]
    ConnectionNotFound(String),
    #[error("there's already a connection named `{0}`")]
    ConnectionNameTaken(String),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("stored graph is corrupt: {0}")]
    Corrupt(#[from] serde_json::Error),
    #[error("{0}")]
    Vector(String),
    #[error("{0}")]
    Invalid(String),
    #[error("workflow `{0}` was saved by a newer version of the app (graph format {1})")]
    TooNew(String, u32),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// A sidebar row: everything but the graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WorkflowSummary {
    pub id: String,
    pub name: String,
    /// Milliseconds since the Unix epoch.
    #[ts(type = "number")]
    pub updated_at: i64,
    #[ts(type = "number")]
    pub node_count: i64,
    /// Whether its schedule, webhook and file triggers are on.
    pub triggers_enabled: bool,
}

/// The format of the `graph` JSON column. Bump it (and teach [`Store::load`]
/// to upgrade older graphs) when a change can't be read by `serde(default)`
/// alone. Graphs saved before versioning have none and count as 1.
const GRAPH_VERSION: u32 = 1;

fn first_graph_version() -> u32 {
    1
}

#[derive(Serialize, Deserialize)]
struct Graph {
    #[serde(default = "first_graph_version")]
    version: u32,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    #[serde(default)]
    frames: Vec<Frame>,
}

/// Each entry upgrades the schema by one version (`PRAGMA user_version`).
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE workflows (
        id          TEXT PRIMARY KEY,
        name        TEXT NOT NULL,
        graph       TEXT NOT NULL,
        node_count  INTEGER NOT NULL DEFAULT 0,
        created_at  INTEGER NOT NULL,
        updated_at  INTEGER NOT NULL
    );",
    // Run history. The scalar columns serve the list; `record` holds the
    // whole RunRecord (input, graph snapshot, per-node traces).
    "CREATE TABLE runs (
        id           TEXT PRIMARY KEY,
        workflow_id  TEXT NOT NULL,
        started_at   INTEGER NOT NULL,
        duration_ms  INTEGER NOT NULL,
        status       TEXT NOT NULL,
        error        TEXT,
        input        TEXT NOT NULL,
        from_node    TEXT,
        tokens       INTEGER NOT NULL DEFAULT 0,
        record       TEXT NOT NULL
    );
    CREATE INDEX runs_by_workflow ON runs (workflow_id, started_at DESC);",
    // Triggers: a per-workflow on/off switch, and what started each run
    // (JSON, null for runs started from the editor).
    "ALTER TABLE workflows ADD COLUMN triggers_enabled INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE runs ADD COLUMN trigger TEXT;",
    // Connections: metadata only. The secret is in the keychain under `id`.
    "CREATE TABLE connections (
        id              TEXT PRIMARY KEY,
        name            TEXT NOT NULL UNIQUE,
        kind            TEXT NOT NULL,
        header          TEXT,
        host_allowlist  TEXT NOT NULL,
        created_at      INTEGER NOT NULL,
        updated_at      INTEGER NOT NULL
    );",
    // Embedded chunks for data.index / data.retrieve (see vectors.rs).
    "CREATE TABLE vector_chunks (
        collection  TEXT NOT NULL,
        source      TEXT NOT NULL,
        seq         INTEGER NOT NULL,
        text        TEXT NOT NULL,
        model       TEXT NOT NULL,
        dims        INTEGER NOT NULL,
        vector      BLOB NOT NULL,
        updated_at  INTEGER NOT NULL,
        PRIMARY KEY (collection, source, seq)
    );",
    // Memory for data.kv_get / data.kv_set (`scope` is `workflow:<id>` or
    // `global`), and the MCP servers Settings lists (see memory.rs).
    "CREATE TABLE kv (
        scope       TEXT NOT NULL,
        key         TEXT NOT NULL,
        value       TEXT NOT NULL,
        updated_at  INTEGER NOT NULL,
        PRIMARY KEY (scope, key)
    );
    CREATE TABLE mcp_servers (
        name        TEXT PRIMARY KEY,
        transport   TEXT NOT NULL,
        updated_at  INTEGER NOT NULL
    );",
    routines::MIGRATION,
    routines::MIGRATION_PAUSE,
    routines::MIGRATION_DELIVERY_KEYS,
    cases::MIGRATION,
    cases::MIGRATION_RECORDED,
    digest::MIGRATION,
    labels::MIGRATION,
    failures::MIGRATION,
    replies::MIGRATION,
    replies::MIGRATION_DRAFTS,
    page_items::MIGRATION,
    mini_apps::MIGRATION,
    events::MIGRATION,
    mini_apps::MIGRATION_STARTS,
    mini_app_templates::MIGRATION,
    outbox::MIGRATION,
    mini_apps::MIGRATION_PUBLISH,
    chats::MIGRATION,
    people::MIGRATION,
    lists::MIGRATION,
    events::MIGRATION_WAITLIST,
    events::MIGRATION_PRIORITY,
];

/// Work a migration needs that SQL alone can't do, run in the same
/// transaction right after the migration with that index.
type Backfill = fn(&Connection) -> Result<()>;
const BACKFILLS: &[(usize, Backfill)] = &[(PEOPLE_MIGRATION, people::backfill)];

/// The index of [`people::MIGRATION`] in [`MIGRATIONS`].
const PEOPLE_MIGRATION: usize = 24;

/// Runs kept per workflow; older ones are dropped as new ones are saved.
pub const RUNS_KEPT: usize = 100;

pub struct Store {
    conn: Connection,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // The desktop app and `minicoder-cli` may share the file: wait for
        // the other's write instead of failing with "database is locked".
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        let version: usize = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let tx = conn.transaction()?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            tx.execute_batch(sql)?;
            for (_, backfill) in BACKFILLS.iter().filter(|(at, _)| *at == i) {
                backfill(&tx)?;
            }
            tx.pragma_update(None, "user_version", i + 1)?;
        }
        tx.commit()?;
        Ok(Self { conn })
    }

    /// Most recently edited first.
    pub fn list(&self) -> Result<Vec<WorkflowSummary>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, updated_at, node_count, triggers_enabled FROM workflows
             ORDER BY updated_at DESC, created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(WorkflowSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                updated_at: r.get(2)?,
                node_count: r.get(3)?,
                triggers_enabled: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Turns a workflow's triggers on or off. Doesn't count as an edit.
    pub fn set_triggers_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE workflows SET triggers_enabled = ?2 WHERE id = ?1",
            params![id, enabled],
        )?;
        self.expect_one(changed, id)
    }

    /// Ids of the workflows whose triggers are on.
    pub fn triggers_enabled(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id FROM workflows WHERE triggers_enabled != 0")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn create(&self, name: &str) -> Result<Workflow> {
        let wf = Workflow {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            ..Default::default()
        };
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO workflows (id, name, graph, node_count, created_at, updated_at)
             VALUES (?1, ?2, ?3, 0, ?4, ?4)",
            params![wf.id, wf.name, graph_json(&wf)?, now],
        )?;
        Ok(wf)
    }

    pub fn load(&self, id: &str) -> Result<Workflow> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT name, graph FROM workflows WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (name, graph) = row.ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        let Graph {
            version,
            nodes,
            edges,
            frames,
        } = serde_json::from_str(&graph)?;
        if version > GRAPH_VERSION {
            return Err(StoreError::TooNew(id.to_string(), version));
        }
        Ok(Workflow {
            id: id.to_string(),
            name,
            nodes,
            edges,
            frames,
        })
    }

    /// Replaces the stored workflow (name and graph).
    pub fn save(&self, wf: &Workflow) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE workflows SET name = ?2, graph = ?3, node_count = ?4, updated_at = ?5
             WHERE id = ?1",
            params![
                wf.id,
                wf.name,
                graph_json(wf)?,
                wf.nodes.len() as i64,
                now_ms()
            ],
        )?;
        self.expect_one(changed, &wf.id)
    }

    /// Saves a workflow under its own id, adding it if it's new (a workflow
    /// file loaded from disk). An existing one keeps its creation time and
    /// triggers switch.
    pub fn import(&self, wf: &Workflow) -> Result<()> {
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO workflows (id, name, graph, node_count, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, graph = excluded.graph,
                 node_count = excluded.node_count, updated_at = excluded.updated_at",
            params![wf.id, wf.name, graph_json(wf)?, wf.nodes.len() as i64, now],
        )?;
        Ok(())
    }

    pub fn import_bundle(&self, workflows: &[Workflow], cases: &[cases::StoredCase]) -> Result<()> {
        let transaction = self.conn.unchecked_transaction()?;
        for workflow in workflows {
            self.import(workflow)?;
        }
        for case in cases {
            self.save_case(case)?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE workflows SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, name, now_ms()],
        )?;
        self.expect_one(changed, id)
    }

    /// Deletes the workflow, its published routine, its run history, its
    /// saved tests, its label suggestions and its failure groups together.
    pub fn delete(&self, id: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute("DELETE FROM workflows WHERE id = ?1", [id])?;
        self.expect_one(changed, id)?;
        tx.execute("DELETE FROM runs WHERE workflow_id = ?1", [id])?;
        tx.execute("DELETE FROM run_queue WHERE workflow_id = ?1", [id])?;
        tx.execute("DELETE FROM trigger_cursors WHERE workflow_id = ?1", [id])?;
        tx.execute("DELETE FROM published WHERE workflow_id = ?1", [id])?;
        tx.execute("DELETE FROM delivery_keys WHERE workflow_id = ?1", [id])?;
        tx.execute("DELETE FROM workflow_tests WHERE workflow_id = ?1", [id])?;
        tx.execute("DELETE FROM label_proposals WHERE workflow_id = ?1", [id])?;
        tx.execute(
            "DELETE FROM failure_runs WHERE group_id IN
               (SELECT id FROM failure_groups WHERE workflow_id = ?1)",
            [id],
        )?;
        tx.execute("DELETE FROM failure_groups WHERE workflow_id = ?1", [id])?;
        tx.execute(
            "DELETE FROM reply_drafts WHERE item_id IN
               (SELECT id FROM reply_items WHERE workflow_id = ?1)",
            [id],
        )?;
        tx.execute("DELETE FROM reply_items WHERE workflow_id = ?1", [id])?;
        // Sent mail stays on record; what was only proposed never goes.
        tx.execute(
            "UPDATE outbox SET state = 'rejected', settled_at = ?2, updated_at = ?2,
                    outcome = 'The routine was deleted; nothing was sent.'
             WHERE workflow_id = ?1 AND state = 'proposed'",
            params![id, now_ms()],
        )?;
        tx.execute("DELETE FROM page_items WHERE workflow_id = ?1", [id])?;
        tx.execute(
            "DELETE FROM workflow_revisions WHERE workflow_id = ?1",
            [id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Saves a run (replacing one with the same id): a finished one, or a
    /// checkpoint of one still going. Then drops the workflow's finished
    /// runs beyond the newest [`RUNS_KEPT`]; unfinished ones are kept.
    /// Finished rows of the background runner's queue go with their runs
    /// ([`Store::prune_queue`]).
    pub fn save_run(&self, run: &RunRecord) -> Result<()> {
        // One savepoint, so the people a run touched are noted with it.
        self.conn.execute_batch("SAVEPOINT save_run")?;
        match self.save_run_inner(run) {
            Ok(()) => Ok(self.conn.execute_batch("RELEASE save_run")?),
            Err(e) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO save_run; RELEASE save_run");
                Err(e)
            }
        }
    }

    fn save_run_inner(&self, run: &RunRecord) -> Result<()> {
        let status = status_name(run.status);
        let record = serde_json::to_value(run)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO runs
               (id, workflow_id, started_at, duration_ms, status, error, input, from_node, tokens, record, trigger)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                run.id,
                run.workflow_id,
                run.started_at,
                run.duration_ms as i64,
                status,
                run.error,
                serde_json::to_string(&run.input)?,
                run.from_node,
                run.total_tokens() as i64,
                serde_json::to_string(&record)?,
                run.trigger.as_ref().map(serde_json::to_string).transpose()?,
            ],
        )?;
        people::link_run(&self.conn, &run.id, &record)?;
        self.conn.execute(
            "DELETE FROM runs WHERE workflow_id = ?1
               AND status NOT IN ('running', 'waiting') AND id NOT IN (
               SELECT id FROM runs WHERE workflow_id = ?1
               ORDER BY started_at DESC, rowid DESC LIMIT ?2)",
            params![run.workflow_id, RUNS_KEPT as i64],
        )?;
        // The runner's queue rows go with their runs.
        self.prune_queue(&run.workflow_id)?;
        Ok(())
    }

    /// A workflow's runs, newest first, without their traces.
    pub fn list_runs(&self, workflow_id: &str) -> Result<Vec<RunSummary>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, workflow_id, started_at, duration_ms, status, error, input, from_node, tokens, trigger,
                    CASE WHEN record LIKE '%notion_%_page%' THEN record ELSE NULL END
             FROM runs WHERE workflow_id = ?1 ORDER BY started_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map([workflow_id], |r| {
            Ok((
                RunSummary {
                    id: r.get(0)?,
                    workflow_id: r.get(1)?,
                    started_at: r.get(2)?,
                    duration_ms: r.get::<_, i64>(3)? as u64,
                    status: status_from(&r.get::<_, String>(4)?),
                    error: r.get(5)?,
                    input: serde_json::Value::Null,
                    from_node: r.get(7)?,
                    tokens: r.get::<_, i64>(8)? as u64,
                    trigger: None,
                    outcome: None,
                },
                r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, Option<String>>(10)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (mut summary, input, trigger, notion_record) = row?;
            summary.input = serde_json::from_str(&input)?;
            summary.trigger = trigger.as_deref().map(serde_json::from_str).transpose()?;
            if let Some(raw) = notion_record {
                let record: RunRecord = serde_json::from_str(&raw)?;
                summary.outcome = flow_core::run::notion_write_outcome(&record);
            }
            out.push(summary);
        }
        Ok(out)
    }

    pub fn load_run(&self, id: &str) -> Result<RunRecord> {
        let record: Option<String> = self
            .conn
            .query_row("SELECT record FROM runs WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        let record = record.ok_or_else(|| StoreError::RunNotFound(id.to_string()))?;
        Ok(serde_json::from_str(&record)?)
    }

    /// Runs saved as `running` or `waiting` that the app can restore,
    /// oldest first. The background runner recovers runs in its queue.
    pub fn unfinished_runs(&self) -> Result<Vec<RunRecord>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT record FROM runs WHERE status IN ('running', 'waiting')
             AND NOT EXISTS (SELECT 1 FROM run_queue WHERE run_id = runs.id)
             ORDER BY started_at, rowid",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }

    pub fn delete_run(&self, id: &str) -> Result<()> {
        match self.conn.execute("DELETE FROM runs WHERE id = ?1", [id])? {
            0 => Err(StoreError::RunNotFound(id.to_string())),
            _ => Ok(()),
        }
    }

    /// Every connection, by name.
    pub fn list_connections(&self) -> Result<Vec<flow_core::Connection>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, kind, header, host_allowlist FROM connections ORDER BY name",
        )?;
        let rows = stmt.query_map([], connection_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn connection_by_name(&self, name: &str) -> Result<Option<flow_core::Connection>> {
        self.conn
            .query_row(
                "SELECT id, name, kind, header, host_allowlist FROM connections WHERE name = ?1",
                [name],
                connection_row,
            )
            .optional()?
            .transpose()
    }

    pub fn connection(&self, id: &str) -> Result<flow_core::Connection> {
        self.conn
            .query_row(
                "SELECT id, name, kind, header, host_allowlist FROM connections WHERE id = ?1",
                [id],
                connection_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::ConnectionNotFound(id.to_string()))?
    }

    /// Creates the connection, or updates the one with its id.
    pub fn save_connection(&self, c: &flow_core::Connection) -> Result<()> {
        if let Some(other) = self.connection_by_name(&c.name)?
            && other.id != c.id
        {
            return Err(StoreError::ConnectionNameTaken(c.name.clone()));
        }
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO connections (id, name, kind, header, host_allowlist, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT (id) DO UPDATE SET name = ?2, kind = ?3, header = ?4,
               host_allowlist = ?5, updated_at = ?6",
            params![
                c.id,
                c.name,
                serde_json::to_value(c.kind)?.as_str().unwrap_or_default(),
                c.header,
                serde_json::to_string(&c.host_allowlist)?,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn delete_connection(&self, id: &str) -> Result<()> {
        match self
            .conn
            .execute("DELETE FROM connections WHERE id = ?1", [id])?
        {
            0 => Err(StoreError::ConnectionNotFound(id.to_string())),
            _ => Ok(()),
        }
    }

    fn expect_one(&self, changed: usize, id: &str) -> Result<()> {
        match changed {
            0 => Err(StoreError::NotFound(id.to_string())),
            _ => Ok(()),
        }
    }
}

fn status_name(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Succeeded => "succeeded",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
        RunStatus::Running => "running",
        RunStatus::Waiting => "waiting",
        RunStatus::Interrupted => "interrupted",
    }
}

fn status_from(name: &str) -> RunStatus {
    match name {
        "succeeded" => RunStatus::Succeeded,
        "failed" => RunStatus::Failed,
        "running" => RunStatus::Running,
        "waiting" => RunStatus::Waiting,
        "interrupted" => RunStatus::Interrupted,
        _ => RunStatus::Cancelled,
    }
}

fn connection_row(r: &rusqlite::Row) -> rusqlite::Result<Result<flow_core::Connection>> {
    let kind: String = r.get(2)?;
    let hosts: String = r.get(4)?;
    let parsed = (|| {
        Ok(flow_core::Connection {
            id: r.get(0)?,
            name: r.get(1)?,
            kind: serde_json::from_value(serde_json::Value::String(kind))?,
            header: r.get(3)?,
            host_allowlist: serde_json::from_str(&hosts)?,
        })
    })();
    Ok(parsed)
}

fn graph_json(wf: &Workflow) -> Result<String> {
    #[derive(Serialize)]
    struct GraphRef<'a> {
        version: u32,
        nodes: &'a [Node],
        edges: &'a [Edge],
        #[serde(skip_serializing_if = "<[Frame]>::is_empty")]
        frames: &'a [Frame],
    }
    Ok(serde_json::to_string(&GraphRef {
        version: GRAPH_VERSION,
        nodes: &wf.nodes,
        edges: &wf.edges,
        frames: &wf.frames,
    })?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn backfills_follow_their_migrations() {
        assert_eq!(
            super::MIGRATIONS[super::PEOPLE_MIGRATION],
            super::people::MIGRATION
        );
    }

    use super::*;
    use flow_core::Position;
    use serde_json::json;

    fn sample(wf: &mut Workflow) {
        wf.frames = vec![Frame {
            id: "f".into(),
            title: "Inputs".into(),
            color: "green".into(),
            position: Position { x: -20.0, y: -40.0 },
            width: 300.0,
            height: 200.0,
        }];
        wf.nodes = vec![
            Node {
                id: "a".into(),
                kind: "trigger.manual".into(),
                label: Some("Start".into()),
                position: Position { x: 10.0, y: 20.5 },
                config: json!({ "fields": [] }),
                pinned: None,
            },
            Node {
                id: "b".into(),
                kind: "output.display".into(),
                label: None,
                position: Position { x: 300.0, y: 20.0 },
                config: json!({ "title": "Result" }),
                pinned: Some(json!({ "display": "mock" }).as_object().unwrap().clone()),
            },
        ];
        wf.edges = vec![Edge {
            id: "e".into(),
            source: "a".into(),
            source_port: "out".into(),
            target: "b".into(),
            target_port: "in".into(),
        }];
    }

    #[test]
    fn import_adds_a_workflow_under_its_id_then_updates_it() {
        let store = Store::open_in_memory().unwrap();
        let mut wf = Workflow {
            id: "from-file".into(),
            name: "From file".into(),
            ..Default::default()
        };
        store.import(&wf).unwrap();
        store.set_triggers_enabled(&wf.id, true).unwrap();
        wf.name = "Renamed".into();
        store.import(&wf).unwrap();
        assert_eq!(store.load("from-file").unwrap().name, "Renamed");
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].triggers_enabled);
    }

    #[test]
    fn create_save_load_round_trip() {
        let store = Store::open_in_memory().unwrap();
        let mut wf = store.create("Daily digest").unwrap();
        assert!(store.load(&wf.id).unwrap().nodes.is_empty());
        sample(&mut wf);
        store.save(&wf).unwrap();
        assert_eq!(store.load(&wf.id).unwrap(), wf);
        let list = store.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Daily digest");
        assert_eq!(list[0].node_count, 2);
    }

    #[test]
    fn list_is_most_recent_first() {
        let store = Store::open_in_memory().unwrap();
        let a = store.create("A").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
        let b = store.create("B").unwrap();
        let names =
            |s: &Store| -> Vec<String> { s.list().unwrap().into_iter().map(|w| w.name).collect() };
        assert_eq!(names(&store), ["B", "A"]);
        std::thread::sleep(std::time::Duration::from_millis(3));
        store.save(&a).unwrap();
        assert_eq!(names(&store), ["A", "B"]);
        store.rename(&b.id, "B2").unwrap();
        assert_eq!(names(&store), ["B2", "A"]);
    }

    #[test]
    fn triggers_switch_is_stored_and_listed() {
        let store = Store::open_in_memory().unwrap();
        let a = store.create("A").unwrap();
        let b = store.create("B").unwrap();
        assert!(store.triggers_enabled().unwrap().is_empty());
        store.set_triggers_enabled(&b.id, true).unwrap();
        assert_eq!(store.triggers_enabled().unwrap(), [b.id.as_str()]);
        let list = store.list().unwrap();
        let on = |id: &str| list.iter().find(|w| w.id == id).unwrap().triggers_enabled;
        assert!(on(&b.id) && !on(&a.id));
        store.set_triggers_enabled(&b.id, false).unwrap();
        assert!(store.triggers_enabled().unwrap().is_empty());
        assert!(matches!(
            store.set_triggers_enabled("ghost", true),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn graphs_saved_before_frames_still_load() {
        let store = Store::open_in_memory().unwrap();
        let wf = store.create("Old").unwrap();
        store
            .conn
            .execute(
                "UPDATE workflows SET graph = ?1",
                [r#"{"nodes":[],"edges":[]}"#],
            )
            .unwrap();
        assert!(store.load(&wf.id).unwrap().frames.is_empty());
    }

    #[test]
    fn rename_and_delete() {
        let store = Store::open_in_memory().unwrap();
        let wf = store.create("Old").unwrap();
        store.rename(&wf.id, "New").unwrap();
        assert_eq!(store.load(&wf.id).unwrap().name, "New");
        store.delete(&wf.id).unwrap();
        assert!(matches!(store.load(&wf.id), Err(StoreError::NotFound(_))));
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn missing_ids_are_not_found() {
        let store = Store::open_in_memory().unwrap();
        let ghost = Workflow {
            id: "ghost".into(),
            ..Default::default()
        };
        assert!(matches!(store.save(&ghost), Err(StoreError::NotFound(_))));
        assert!(matches!(
            store.rename("ghost", "x"),
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            store.delete("ghost"),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn persists_across_reopen() {
        let dir = std::env::temp_dir().join(format!("flow-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let mut wf = Store::open(&path).unwrap().create("Kept").unwrap();
        sample(&mut wf);
        Store::open(&path).unwrap().save(&wf).unwrap();
        // Reopening runs migrations again; they must be idempotent.
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.load(&wf.id).unwrap(), wf);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_graph_is_an_error_not_a_panic() {
        let store = Store::open_in_memory().unwrap();
        let wf = store.create("X").unwrap();
        store
            .conn
            .execute("UPDATE workflows SET graph = 'nope'", [])
            .unwrap();
        assert!(matches!(store.load(&wf.id), Err(StoreError::Corrupt(_))));
    }

    fn record(store_wf: &Workflow, id: &str, started_at: i64, status: RunStatus) -> RunRecord {
        use flow_engine::{NodeStatus, NodeTrace, RunEvent, TokenUsage};
        let mut rec = flow_engine::Recorder::new(store_wf.clone(), json!({ "topic": id }), None);
        rec.apply(&RunEvent::RunStarted {
            run_id: id.into(),
            workflow_id: store_wf.id.clone(),
            nodes: vec!["a".into(), "b".into()],
        });
        rec.apply(&RunEvent::RunFinished {
            run_id: id.into(),
            status,
            duration_ms: 42,
            error: None,
        });
        let mut r = rec.finish();
        r.started_at = started_at;
        r.nodes.insert(
            "b".into(),
            NodeTrace {
                usage: Some(TokenUsage {
                    model: "m".into(),
                    input_tokens: 7,
                    output_tokens: 3,
                    calls: 1,
                }),
                ..serde_json::from_value::<NodeTrace>(json!({ "status": "done" })).unwrap()
            },
        );
        assert_eq!(r.nodes["b"].status, NodeStatus::Done);
        r
    }

    #[test]
    fn runs_save_list_load_and_delete() {
        let store = Store::open_in_memory().unwrap();
        let mut wf = store.create("Flow").unwrap();
        sample(&mut wf);
        let other = store.create("Other").unwrap();
        store
            .save_run(&record(&wf, "r1", 1_000, RunStatus::Succeeded))
            .unwrap();
        store
            .save_run(&record(&wf, "r2", 2_000, RunStatus::Failed))
            .unwrap();
        store
            .save_run(&record(&other, "o1", 1_500, RunStatus::Cancelled))
            .unwrap();

        let mut hooked = record(&wf, "r3", 500, RunStatus::Succeeded);
        hooked.trigger = Some(flow_engine::RunTrigger {
            kind: "trigger.webhook".into(),
            node: "a".into(),
            detail: "POST /hooks/x".into(),
            parent: None,
        });
        store.save_run(&hooked).unwrap();
        assert_eq!(store.list_runs(&wf.id).unwrap()[2].trigger, hooked.trigger);
        assert_eq!(store.load_run("r3").unwrap().trigger, hooked.trigger);
        store.delete_run("r3").unwrap();

        let list = store.list_runs(&wf.id).unwrap();
        let ids: Vec<&str> = list.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["r2", "r1"]);
        assert_eq!(list[0].trigger, None);
        assert_eq!(list[0].status, RunStatus::Failed);
        assert_eq!(list[0].input, json!({ "topic": "r2" }));
        assert_eq!(list[0].tokens, 10);
        assert_eq!(list[0].duration_ms, 42);
        assert_eq!(
            store.list_runs(&other.id).unwrap()[0].status,
            RunStatus::Cancelled
        );

        let loaded = store.load_run("r1").unwrap();
        assert_eq!(loaded, record(&wf, "r1", 1_000, RunStatus::Succeeded));
        assert_eq!(loaded.workflow.nodes[1].pinned, wf.nodes[1].pinned);

        store.delete_run("r1").unwrap();
        assert!(matches!(
            store.load_run("r1"),
            Err(StoreError::RunNotFound(_))
        ));
        assert!(matches!(
            store.delete_run("r1"),
            Err(StoreError::RunNotFound(_))
        ));

        // Deleting a workflow drops its history, and only its history.
        store.delete(&wf.id).unwrap();
        assert!(store.list_runs(&wf.id).unwrap().is_empty());
        assert_eq!(store.list_runs(&other.id).unwrap().len(), 1);
    }

    #[test]
    fn history_keeps_the_newest_runs() {
        let store = Store::open_in_memory().unwrap();
        let wf = store.create("Busy").unwrap();
        for i in 0..RUNS_KEPT + 5 {
            store
                .save_run(&record(
                    &wf,
                    &format!("r{i}"),
                    i as i64,
                    RunStatus::Succeeded,
                ))
                .unwrap();
        }
        let list = store.list_runs(&wf.id).unwrap();
        assert_eq!(list.len(), RUNS_KEPT);
        assert_eq!(list[0].id, format!("r{}", RUNS_KEPT + 4));
        assert_eq!(list.last().unwrap().id, "r5");
    }

    #[test]
    fn unfinished_runs_are_listed_and_never_pruned() {
        let store = Store::open_in_memory().unwrap();
        let wf = store.create("Paused").unwrap();
        let mut waiting = record(&wf, "w", 0, RunStatus::Succeeded);
        waiting.status = RunStatus::Waiting;
        store.save_run(&waiting).unwrap();
        let mut running = record(&wf, "g", 1, RunStatus::Succeeded);
        running.status = RunStatus::Running;
        store.save_run(&running).unwrap();
        for i in 0..RUNS_KEPT + 2 {
            store
                .save_run(&record(
                    &wf,
                    &format!("r{i}"),
                    10 + i as i64,
                    RunStatus::Failed,
                ))
                .unwrap();
        }
        let unfinished: Vec<String> = store
            .unfinished_runs()
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(unfinished, ["w", "g"], "oldest first, and kept");
        let list = store.list_runs(&wf.id).unwrap();
        assert_eq!(list.len(), RUNS_KEPT + 2);
        assert!(list.iter().any(|r| r.status == RunStatus::Waiting));

        // Finishing it makes it an ordinary run.
        waiting.status = RunStatus::Succeeded;
        store.save_run(&waiting).unwrap();
        assert_eq!(store.unfinished_runs().unwrap().len(), 1);
    }

    #[test]
    fn history_survives_reopen_and_upgrades_an_old_database() {
        let dir = std::env::temp_dir().join(format!("flow-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        // A database from before run history (schema version 1).
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let wf = store.create("Kept").unwrap();
        store
            .save_run(&record(&wf, "r", 5, RunStatus::Succeeded))
            .unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.list_runs(&wf.id).unwrap().len(), 1);
        assert_eq!(
            reopened.load_run("r").unwrap().input,
            json!({ "topic": "r" })
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn workflows_from_the_first_schema_load_and_newer_graphs_are_refused() {
        let dir = std::env::temp_dir().join(format!("flow-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("v1.db");
        // Schema version 1, with a graph as M1 wrote it: no version, no
        // frames, no trigger columns.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            let graph = json!({
                "nodes": [{ "id": "a", "kind": "trigger.manual", "position": { "x": 0.0, "y": 0.0 }, "config": {} }],
                "edges": []
            });
            conn.execute(
                "INSERT INTO workflows (id, name, graph, node_count, created_at, updated_at)
                 VALUES ('old', 'Old', ?1, 1, 0, 0)",
                [graph.to_string()],
            )
            .unwrap();
            let newer = json!({ "version": GRAPH_VERSION + 1, "nodes": [], "edges": [] });
            conn.execute(
                "INSERT INTO workflows (id, name, graph, node_count, created_at, updated_at)
                 VALUES ('new', 'New', ?1, 0, 0, 0)",
                [newer.to_string()],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let old = store.load("old").unwrap();
        assert_eq!(old.nodes[0].kind, "trigger.manual");
        assert!(old.frames.is_empty());
        assert!(!store.list().unwrap()[0].triggers_enabled);
        assert!(matches!(store.load("new"), Err(StoreError::TooNew(_, _))));

        // Saving writes the current version.
        store.save(&old).unwrap();
        let raw: String = store
            .conn
            .query_row("SELECT graph FROM workflows WHERE id = 'old'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()["version"],
            GRAPH_VERSION
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn connections_keep_metadata_and_unique_names() {
        use flow_core::{Connection, ConnectionKind};
        let store = Store::open_in_memory().unwrap();
        let mut gh = Connection {
            id: "c1".into(),
            name: "github".into(),
            kind: ConnectionKind::Bearer,
            header: None,
            host_allowlist: vec!["api.github.com".into()],
        };
        store.save_connection(&gh).unwrap();
        let key = Connection {
            id: "c2".into(),
            name: "weather".into(),
            kind: ConnectionKind::Header,
            header: Some("X-Api-Key".into()),
            host_allowlist: vec!["*.weather.io".into()],
        };
        store.save_connection(&key).unwrap();
        assert_eq!(
            store.list_connections().unwrap(),
            vec![gh.clone(), key.clone()]
        );

        gh.host_allowlist.push("uploads.github.com".into());
        store.save_connection(&gh).unwrap();
        assert_eq!(store.connection("c1").unwrap(), gh);
        assert_eq!(store.connection_by_name("weather").unwrap(), Some(key));

        let clash = Connection {
            id: "c3".into(),
            ..gh.clone()
        };
        assert!(matches!(
            store.save_connection(&clash),
            Err(StoreError::ConnectionNameTaken(_))
        ));

        store.delete_connection("c2").unwrap();
        assert_eq!(store.connection_by_name("weather").unwrap(), None);
        assert!(matches!(
            store.delete_connection("c2"),
            Err(StoreError::ConnectionNotFound(_))
        ));
    }

    #[test]
    fn list_runs_surfaces_notion_outcome_only_for_notion_write_runs() {
        use flow_core::Position;
        use flow_core::run::{NodeStatus, NodeTrace, Ports, RunRecord, RunStatus};
        use std::collections::BTreeMap;

        let store = Store::open_in_memory().unwrap();
        let mut wf_notion = store.create("Notion note").unwrap();
        wf_notion.nodes.push(Node {
            id: "write".into(),
            kind: "output.notion_create_page".into(),
            label: Some("Create page".into()),
            position: Position { x: 0.0, y: 0.0 },
            config: json!({}),
            pinned: None,
        });
        store.save(&wf_notion).unwrap();

        let mut outputs = Ports::new();
        outputs.insert("out".into(), json!({ "status": "written" }));
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "write".into(),
            NodeTrace {
                status: NodeStatus::Done,
                outputs: Some(outputs),
                ..Default::default()
            },
        );
        store
            .save_run(&RunRecord {
                id: "run-notion".into(),
                workflow_id: wf_notion.id.clone(),
                started_at: 100,
                duration_ms: 25,
                status: RunStatus::Succeeded,
                error: None,
                input: json!({}),
                from_node: None,
                trigger: None,
                workflow: wf_notion.clone(),
                nodes,
                waits: Vec::new(),
            })
            .unwrap();

        let mut wf_plain = store.create("Plain workflow").unwrap();
        sample(&mut wf_plain);
        store.save(&wf_plain).unwrap();
        store
            .save_run(&RunRecord {
                id: "run-plain".into(),
                workflow_id: wf_plain.id.clone(),
                started_at: 200,
                duration_ms: 10,
                status: RunStatus::Succeeded,
                error: None,
                input: json!({}),
                from_node: None,
                trigger: None,
                workflow: wf_plain.clone(),
                nodes: BTreeMap::new(),
                waits: Vec::new(),
            })
            .unwrap();

        assert_eq!(
            store.list_runs(&wf_notion.id).unwrap()[0]
                .outcome
                .as_deref(),
            Some("Approved · Notion page created")
        );
        assert_eq!(store.list_runs(&wf_plain.id).unwrap()[0].outcome, None);
    }
}
