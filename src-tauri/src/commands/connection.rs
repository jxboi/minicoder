//! Connections: metadata in SQLite, values in the OS keychain. Values go in
//! through `connection_create` / `connection_update` and never come back
//! out; the UI only learns whether each connection has one.

use flow_app::Db;
pub use flow_app::Vault;
use flow_app::connections::{self, NewConnection};
use flow_core::{Connection, ConnectionKind, ConnectionStatus};
use tauri::State;

use crate::CmdResult;

/// Every connection and whether it has a value. Never the values.
#[tauri::command]
pub fn connection_list(db: State<Db>, vault: State<Vault>) -> CmdResult<Vec<ConnectionStatus>> {
    connections::statuses(&db, &vault)
}

/// Adds a connection with its value and returns the updated list.
#[tauri::command]
pub fn connection_create(
    db: State<Db>,
    vault: State<Vault>,
    name: String,
    kind: ConnectionKind,
    header: Option<String>,
    host_allowlist: Vec<String>,
    value: String,
) -> CmdResult<Vec<ConnectionStatus>> {
    let new = NewConnection {
        name,
        kind,
        header,
        host_allowlist,
    };
    connections::create(&db, &vault, new, &value)
}

/// Saves a connection's metadata, and its value when `value` is given
/// (`None` keeps the stored one). Returns the updated list.
#[tauri::command]
pub fn connection_update(
    db: State<Db>,
    vault: State<Vault>,
    connection: Connection,
    value: Option<String>,
) -> CmdResult<Vec<ConnectionStatus>> {
    connections::update(&db, &vault, connection, value)
}

/// Removes a connection and its value.
#[tauri::command]
pub fn connection_delete(
    db: State<Db>,
    vault: State<Vault>,
    id: String,
) -> CmdResult<Vec<ConnectionStatus>> {
    connections::delete(&db, &vault, &id)
}
