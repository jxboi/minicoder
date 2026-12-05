//! MCP servers: settings in SQLite, processes in the [`McpHub`].

use flow_app::Db;
pub use flow_app::mcp::McpServerStatus;
use flow_core::{McpServer, McpToolInfo};
use flow_mcp::McpHub;
use flow_nodes::McpServers;
use tauri::State;

use crate::CmdResult;

#[tauri::command]
pub async fn mcp_list(
    db: State<'_, Db>,
    hub: State<'_, McpHub>,
) -> CmdResult<Vec<McpServerStatus>> {
    flow_app::mcp::statuses(&db, &hub).await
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
    flow_app::mcp::save(&db, &hub, server, previous).await
}

#[tauri::command]
pub async fn mcp_delete(
    db: State<'_, Db>,
    hub: State<'_, McpHub>,
    name: String,
) -> CmdResult<Vec<McpServerStatus>> {
    flow_app::mcp::delete(&db, &hub, name).await
}

/// The server's tools, starting it if need be: Settings' "Test", and the
/// inspector's tool picker.
#[tauri::command]
pub async fn mcp_tools(hub: State<'_, McpHub>, name: String) -> CmdResult<Vec<McpToolInfo>> {
    hub.tools(&name).await
}
