//! MCP servers: their settings in SQLite, their processes in the
//! [`McpHub`]. Saving or deleting a server hands the new list to the hub,
//! which stops the servers whose settings changed.

use flow_core::McpServer;
use flow_mcp::McpHub;
use serde::Serialize;
use ts_rs::TS;

use crate::db::{AppResult, Db};

/// A server as Settings shows it.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpServerStatus {
    #[serde(flatten)]
    pub server: McpServer,
    /// Whether its process (or connection) is up right now.
    pub running: bool,
}

/// Every server and whether it's up.
pub async fn statuses(db: &Db, hub: &McpHub) -> AppResult<Vec<McpServerStatus>> {
    let servers = db.call(|s| s.mcp_servers()).await?;
    let mut out = Vec::with_capacity(servers.len());
    for server in servers {
        let running = hub.is_running(&server.name).await;
        out.push(McpServerStatus { server, running });
    }
    Ok(out)
}

/// Gives the hub the stored list.
async fn sync(db: &Db, hub: &McpHub) -> AppResult<()> {
    let servers = db.call(|s| s.mcp_servers()).await?;
    hub.set_servers(servers).await;
    Ok(())
}

/// Creates or updates a server; `previous` is its old name when renamed.
/// Returns the updated list.
pub async fn save(
    db: &Db,
    hub: &McpHub,
    mut server: McpServer,
    previous: Option<String>,
) -> AppResult<Vec<McpServerStatus>> {
    server.name = server.name.trim().to_string();
    db.call(move |s| s.save_mcp_server(&server, previous.as_deref()))
        .await?;
    sync(db, hub).await?;
    statuses(db, hub).await
}

/// Removes a server (stopping it) and returns the updated list.
pub async fn delete(db: &Db, hub: &McpHub, name: String) -> AppResult<Vec<McpServerStatus>> {
    db.call(move |s| s.delete_mcp_server(&name)).await?;
    sync(db, hub).await?;
    statuses(db, hub).await
}
