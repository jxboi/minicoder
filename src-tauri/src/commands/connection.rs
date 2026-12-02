//! Connections: metadata in SQLite, values in the OS keychain. Values go in
//! through `connection_create` / `connection_update` and never come back
//! out; the UI only learns whether each connection has one.

use std::sync::Arc;

use flow_ai::SecretStore;
use flow_core::{Connection, ConnectionKind, ConnectionStatus};
use flow_nodes::{ConnectionBook, Secrets};
use tauri::State;

use crate::CmdResult;
use crate::db::Db;

/// Where connection values live.
pub struct Vault(pub Arc<dyn SecretStore>);

/// Executors look connections up in the store, by name.
impl ConnectionBook for Db {
    fn find(&self, name: &str) -> Result<Option<Connection>, String> {
        self.with(|s| s.connection_by_name(name))
    }
}

/// What executors resolve connections through.
pub fn secrets(db: &Db, vault: &Vault) -> Secrets {
    Secrets::new(Arc::new(db.clone()), vault.0.clone())
}

/// Connection names, for the copilot.
pub fn names(db: &Db) -> Vec<String> {
    db.with(|s| s.list_connections())
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.name)
        .collect()
}

fn statuses(db: &Db, vault: &Vault) -> CmdResult<Vec<ConnectionStatus>> {
    db.with(|s| s.list_connections())?
        .into_iter()
        .map(|connection| {
            let has_value = vault
                .0
                .get_secret(&connection.id)
                .map_err(|e| e.to_string())?
                .is_some_and(|v| !v.is_empty());
            Ok(ConnectionStatus {
                connection,
                has_value,
            })
        })
        .collect()
}

/// Trims hosts and drops empty ones, then checks the connection.
fn tidy(mut c: Connection) -> CmdResult<Connection> {
    c.name = c.name.trim().to_string();
    c.host_allowlist = c
        .host_allowlist
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
    if c.kind == ConnectionKind::Header {
        c.header = c.header.map(|h| h.trim().to_string());
    } else {
        c.header = None;
    }
    c.check()?;
    Ok(c)
}

/// Every connection and whether it has a value. Never the values.
#[tauri::command]
pub fn connection_list(db: State<Db>, vault: State<Vault>) -> CmdResult<Vec<ConnectionStatus>> {
    statuses(&db, &vault)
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
    let connection = tidy(Connection {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        kind,
        header,
        host_allowlist,
    })?;
    if value.is_empty() {
        return Err("enter the connection's value".into());
    }
    db.with(|s| s.save_connection(&connection))?;
    if let Err(e) = vault.0.set_secret(&connection.id, &value) {
        // Don't leave a connection behind that can never work.
        let _ = db.with(|s| s.delete_connection(&connection.id));
        return Err(e.to_string());
    }
    statuses(&db, &vault)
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
    let connection = tidy(connection)?;
    db.with(|s| s.connection(&connection.id))?;
    db.with(|s| s.save_connection(&connection))?;
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        vault
            .0
            .set_secret(&connection.id, &value)
            .map_err(|e| e.to_string())?;
    }
    statuses(&db, &vault)
}

/// Removes a connection and its value. Workflows that use it fail with a
/// clear error until it's added again.
#[tauri::command]
pub fn connection_delete(
    db: State<Db>,
    vault: State<Vault>,
    id: String,
) -> CmdResult<Vec<ConnectionStatus>> {
    db.with(|s| s.delete_connection(&id))?;
    vault.0.clear_secret(&id).map_err(|e| e.to_string())?;
    statuses(&db, &vault)
}
