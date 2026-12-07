//! Values that `data.kv_set` keeps for later runs (the `kv` table), and
//! the MCP servers Settings lists (`mcp_servers`).

use flow_core::McpServer;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::{Result, Store, StoreError, now_ms};

impl Store {
    /// The value stored under `key` in `scope`, if any.
    pub fn kv_get(&self, scope: &str, key: &str) -> Result<Option<Value>> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM kv WHERE scope = ?1 AND key = ?2",
                params![scope, key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.map(|r| serde_json::from_str(&r)).transpose()?)
    }

    /// Stores `value` under `key` in `scope`; null removes it.
    pub fn kv_set(&self, scope: &str, key: &str, value: &Value) -> Result<()> {
        if value.is_null() {
            self.conn.execute(
                "DELETE FROM kv WHERE scope = ?1 AND key = ?2",
                params![scope, key],
            )?;
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO kv (scope, key, value, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (scope, key) DO UPDATE SET value = ?3, updated_at = ?4",
            params![scope, key, serde_json::to_string(value)?, now_ms()],
        )?;
        Ok(())
    }

    /// The MCP servers, by name.
    pub fn mcp_servers(&self) -> Result<Vec<McpServer>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT name, transport FROM mcp_servers ORDER BY name")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (name, transport) = row?;
            out.push(McpServer {
                name,
                transport: serde_json::from_str(&transport)?,
            });
        }
        Ok(out)
    }

    /// Saves `server`, replacing the one named `previous` (a rename) or
    /// the one with its name.
    pub fn save_mcp_server(&self, server: &McpServer, previous: Option<&str>) -> Result<()> {
        server.check().map_err(StoreError::Invalid)?;
        let name = server.name.trim();
        let previous = previous.unwrap_or(name);
        if previous != name && self.mcp_servers()?.iter().any(|s| s.name == name) {
            return Err(StoreError::Invalid(format!(
                "there's already an MCP server named “{name}”"
            )));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM mcp_servers WHERE name = ?1", [previous])?;
        tx.execute(
            "INSERT INTO mcp_servers (name, transport, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (name) DO UPDATE SET transport = ?2, updated_at = ?3",
            params![name, serde_json::to_string(&server.transport)?, now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_mcp_server(&self, name: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM mcp_servers WHERE name = ?1", [name])?;
        Ok(())
    }
}

const NOTION_WRITES: &str = "notion-write-journal";

impl Store {
    pub fn claim_notion_write(
        &self,
        run_id: &str,
        node_id: &str,
        key: &str,
        action: Value,
    ) -> Result<Option<Value>> {
        let tx = self.conn.unchecked_transaction()?;
        let run = self.load_run(run_id)?;
        if run.trigger.is_some()
            || run.from_node.is_some()
            || !run
                .workflow
                .nodes
                .iter()
                .any(|node| node.kind == "trigger.manual")
            || !run.workflow.nodes.iter().any(|node| {
                node.id == node_id
                    && matches!(
                        node.kind.as_str(),
                        "output.notion_create_page" | "output.notion_update_page"
                    )
            })
            || self.is_routine_run(run_id)?
        {
            return Err(StoreError::Invalid(
                "Start a full manual run in Preview to write to Notion".into(),
            ));
        }
        if self.load(&run.workflow_id)? != run.workflow {
            return Err(StoreError::Invalid(
                "The workflow changed. Run again to review a fresh Notion proposal.".into(),
            ));
        }
        if let Some(entry) = self.kv_get(NOTION_WRITES, key)?
            && (entry["result"]["status"] != "failed" || entry["run"] == run_id)
        {
            return Ok(Some(entry["result"].clone()));
        }
        self.kv_set(
            NOTION_WRITES,
            key,
            &serde_json::json!({
                "run":run_id, "action":action, "result":{"status":"sending"}
            }),
        )?;
        tx.commit()?;
        Ok(None)
    }

    pub fn finish_notion_write(&self, key: &str, result: Value) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let mut entry = self
            .kv_get(NOTION_WRITES, key)?
            .ok_or_else(|| StoreError::Invalid("Notion write was never recorded".into()))?;
        entry["result"] = result;
        self.kv_set(NOTION_WRITES, key, &entry)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use flow_core::McpTransport;
    use serde_json::json;

    use crate::Store;

    #[test]
    fn kv_values_are_scoped_and_null_removes_them() {
        let s = Store::open_in_memory().unwrap();
        s.kv_set("wf:a", "seen", &json!(["x", "y"])).unwrap();
        s.kv_set("global", "seen", &json!(1)).unwrap();
        assert_eq!(s.kv_get("wf:a", "seen").unwrap(), Some(json!(["x", "y"])));
        assert_eq!(s.kv_get("global", "seen").unwrap(), Some(json!(1)));
        assert_eq!(s.kv_get("wf:b", "seen").unwrap(), None);
        s.kv_set("wf:a", "seen", &json!({ "n": 2 })).unwrap();
        assert_eq!(s.kv_get("wf:a", "seen").unwrap(), Some(json!({ "n": 2 })));
        s.kv_set("wf:a", "seen", &json!(null)).unwrap();
        assert_eq!(s.kv_get("wf:a", "seen").unwrap(), None);
    }

    #[test]
    fn mcp_servers_save_rename_and_delete() {
        let s = Store::open_in_memory().unwrap();
        let mut server = flow_core::McpServer {
            name: "atlas".into(),
            transport: McpTransport::Stdio {
                command: "node".into(),
                args: vec!["atlas.mjs".into()],
                env: Default::default(),
            },
        };
        s.save_mcp_server(&server, None).unwrap();
        server.name = "maps".into();
        s.save_mcp_server(&server, Some("atlas")).unwrap();
        let names: Vec<String> = s
            .mcp_servers()
            .unwrap()
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert_eq!(names, ["maps"]);
        server.name = "".into();
        assert!(s.save_mcp_server(&server, None).is_err());
        s.delete_mcp_server("maps").unwrap();
        assert!(s.mcp_servers().unwrap().is_empty());
    }
}

#[cfg(test)]
mod notion_write_tests {
    use super::*;
    use flow_core::run::RunRecord;

    #[test]
    fn notion_write_claim_survives_reopen_and_checks_the_saved_draft() {
        let dir = std::env::temp_dir().join(format!("notion-write-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("journal.db");
        let store = Store::open(&path).unwrap();
        let workflow: flow_core::Workflow = serde_json::from_value(serde_json::json!({
            "id":"draft","name":"Draft","nodes":[
                {"id":"start","kind":"trigger.manual","position":{"x":0,"y":0},"config":{}},
                {"id":"write","kind":"output.notion_create_page","position":{"x":100,"y":0},"config":{}}
            ]
        })).unwrap();
        store.import(&workflow).unwrap();
        let record: RunRecord = serde_json::from_value(serde_json::json!({
            "id":"run","workflowId":"draft","startedAt":1,"durationMs":0,
            "status":"waiting","input":null,"workflow":workflow,"nodes":{}
        }))
        .unwrap();
        store.save_run(&record).unwrap();
        let action = serde_json::json!({"title":"Synthetic digest"});
        assert_eq!(
            store
                .claim_notion_write("run", "write", "payload", action.clone())
                .unwrap(),
            None
        );
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(
            store
                .claim_notion_write("run", "write", "payload", action.clone())
                .unwrap()
                .unwrap()["status"],
            "sending"
        );
        store
            .finish_notion_write(
                "payload",
                serde_json::json!({"status":"written","pageId":"fake"}),
            )
            .unwrap();
        assert_eq!(
            store
                .claim_notion_write("run", "write", "payload", action.clone())
                .unwrap()
                .unwrap()["pageId"],
            "fake"
        );
        let mut edited = workflow;
        edited.nodes[1].config = serde_json::json!({"title":"Changed"});
        store.save(&edited).unwrap();
        assert!(
            store
                .claim_notion_write("run", "write", "another", action)
                .unwrap_err()
                .to_string()
                .contains("workflow changed")
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
