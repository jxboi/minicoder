//! **Connect Notion** and the database picker
//! (docs/NOTION-CONNECTOR-PLAN.md, Phase 1): checks and saves an
//! integration token, and lists the data sources it can reach.

use flow_app::notion::Notion;
use flow_core::ConnectionStatus;
use flow_nodes::nodes::notion::{DataSources, PropertyInfo};
use tauri::State;

use crate::CmdResult;

/// Checks `token` with Notion and saves it: as a new connection, or as
/// `reconnect`'s new token.
#[tauri::command]
pub async fn notion_connect(
    notion: State<'_, Notion>,
    token: String,
    reconnect: Option<String>,
    approved_writes: Option<bool>,
) -> CmdResult<Vec<ConnectionStatus>> {
    notion
        .connect_with_writes(&token, reconnect, approved_writes.unwrap_or_default())
        .await
}

/// The data sources a Notion connection can reach.
#[tauri::command]
pub async fn notion_data_sources(
    notion: State<'_, Notion>,
    connection: String,
) -> CmdResult<DataSources> {
    notion.data_sources(&connection).await
}

/// The status, select and date properties of a data source, with their
/// options, for the **Flag when…** rules editor.
#[tauri::command]
pub async fn notion_properties(
    notion: State<'_, Notion>,
    connection: String,
    data_source: String,
) -> CmdResult<Vec<PropertyInfo>> {
    notion.properties(&connection, &data_source).await
}

#[tauri::command]
pub async fn notion_resolve_write_target(
    notion: State<'_, Notion>,
    connection: String,
    input: String,
    allow_database: bool,
) -> CmdResult<flow_nodes::nodes::notion::write::ResolvedTarget> {
    notion
        .resolve_write_target(&connection, &input, allow_database)
        .await
}
