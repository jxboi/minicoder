//! MCP servers: their settings in SQLite, their processes in the
//! [`McpHub`]. Saving or deleting a server hands the new list to the hub,
//! which stops the servers whose settings changed.

use flow_core::{McpServer, McpToolInfo};
use flow_mcp::McpHub;
use flow_nodes::McpServers;
use serde::Serialize;
use tauri::State;
use ts_rs::TS;

use crate::CmdResult;
use crate::db::Db;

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

async fn statuses(db: &Db, hub: &McpHub) -> CmdResult<Vec<McpServerStatus>> {
    let servers = db.call(|s| s.mcp_servers()).await?;
    let mut out = Vec::with_capacity(servers.len());
    for server in servers {
        let running = hub.is_running(&server.name).await;
        out.push(McpServerStatus { server, running });
    }
    Ok(out)
}

/// Gives the hub the stored list.
pub async fn sync(db: &Db, hub: &McpHub) -> CmdResult<()> {
    let servers = db.call(|s| s.mcp_servers()).await?;
    hub.set_servers(servers).await;
    Ok(())
}

#[tauri::command]
pub async fn mcp_list(
    db: State<'_, Db>,
    hub: State<'_, McpHub>,
) -> CmdResult<Vec<McpServerStatus>> {
    statuses(&db, &hub).await
}

/// Creates or updates a server; `previous` is its old name when renamed.
/// Returns the updated list.
#[tauri::command]
pub async fn mcp_save(
    db: State<'_, Db>,
    hub: State<'_, McpHub>,
    server: McpServer,
    previous: Option<String>,
) -> CmdResult<Vec<McpServerStatus>> {
    let mut server = server;
    server.name = server.name.trim().to_string();
    db.call(move |s| s.save_mcp_server(&server, previous.as_deref()))
        .await?;
    sync(&db, &hub).await?;
    statuses(&db, &hub).await
}

#[tauri::command]
pub async fn mcp_delete(
    db: State<'_, Db>,
    hub: State<'_, McpHub>,
    name: String,
) -> CmdResult<Vec<McpServerStatus>> {
    db.call(move |s| s.delete_mcp_server(&name)).await?;
    sync(&db, &hub).await?;
    statuses(&db, &hub).await
}

/// The server's tools, starting it if need be: Settings' "Test", and the
/// inspector's tool picker.
#[tauri::command]
pub async fn mcp_tools(hub: State<'_, McpHub>, name: String) -> CmdResult<Vec<McpToolInfo>> {
    hub.tools(&name).await
}

/// MCP server names, for the copilot.
pub fn names(hub: &McpHub) -> Vec<String> {
    hub.names()
}
