//! SQLite persistence for workflows. One row per workflow; the graph is
//! stored as JSON so the schema doesn't churn as node types evolve.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use flow_core::{Edge, Node, Workflow};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("workflow `{0}` not found")]
    NotFound(String),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("stored graph is corrupt: {0}")]
    Corrupt(#[from] serde_json::Error),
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
}

#[derive(Serialize, Deserialize)]
struct Graph {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

/// Each entry upgrades the schema by one version (`PRAGMA user_version`).
const MIGRATIONS: &[&str] = &["CREATE TABLE workflows (
        id          TEXT PRIMARY KEY,
        name        TEXT NOT NULL,
        graph       TEXT NOT NULL,
        node_count  INTEGER NOT NULL DEFAULT 0,
        created_at  INTEGER NOT NULL,
        updated_at  INTEGER NOT NULL
    );"];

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
            tx.pragma_update(None, "user_version", i + 1)?;
        }
        tx.commit()?;
        Ok(Self { conn })
    }

    /// Most recently edited first.
    pub fn list(&self) -> Result<Vec<WorkflowSummary>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, updated_at, node_count FROM workflows
             ORDER BY updated_at DESC, created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(WorkflowSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                updated_at: r.get(2)?,
                node_count: r.get(3)?,
            })
        })?;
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
        let Graph { nodes, edges } = serde_json::from_str(&graph)?;
        Ok(Workflow {
            id: id.to_string(),
            name,
            nodes,
            edges,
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

    pub fn rename(&self, id: &str, name: &str) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE workflows SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, name, now_ms()],
        )?;
        self.expect_one(changed, id)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM workflows WHERE id = ?1", [id])?;
        self.expect_one(changed, id)
    }

    fn expect_one(&self, changed: usize, id: &str) -> Result<()> {
        match changed {
            0 => Err(StoreError::NotFound(id.to_string())),
            _ => Ok(()),
        }
    }
}

fn graph_json(wf: &Workflow) -> Result<String> {
    #[derive(Serialize)]
    struct GraphRef<'a> {
        nodes: &'a [Node],
        edges: &'a [Edge],
    }
    Ok(serde_json::to_string(&GraphRef {
        nodes: &wf.nodes,
        edges: &wf.edges,
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_core::Position;
    use serde_json::json;

    fn sample(wf: &mut Workflow) {
        wf.nodes = vec![
            Node {
                id: "a".into(),
                kind: "trigger.manual".into(),
                label: Some("Start".into()),
                position: Position { x: 10.0, y: 20.5 },
                config: json!({ "fields": [] }),
            },
            Node {
                id: "b".into(),
                kind: "output.display".into(),
                label: None,
                position: Position { x: 300.0, y: 20.0 },
                config: json!({ "title": "Result" }),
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
}
