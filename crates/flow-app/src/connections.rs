//! Connections: metadata in SQLite, values in the [`Vault`]. Values go in
//! through [`create`] / [`update`] and never come back out; adapters only
//! learn whether each connection has one.

use std::sync::Arc;

use flow_ai::SecretStore;
use flow_core::{Connection, ConnectionKind, ConnectionStatus};
use flow_nodes::Secrets;

use crate::db::{AppResult, Db};

/// Where connection values live.
pub struct Vault(pub Arc<dyn SecretStore>);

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

/// A connection before it has an id.
pub struct NewConnection {
    pub name: String,
    pub kind: ConnectionKind,
    pub header: Option<String>,
    pub host_allowlist: Vec<String>,
}

/// Every connection and whether it has a value. Never the values.
pub fn statuses(db: &Db, vault: &Vault) -> AppResult<Vec<ConnectionStatus>> {
    db.with(|s| s.list_connections())?
        .into_iter()
        .map(|connection| {
            let value = vault
                .0
                .get_secret(&connection.id)
                .map_err(|e| e.to_string())?
                .filter(|v| !v.is_empty());
            // A sign-in's account isn't secret; Settings shows it.
            let (account, scope) = match (connection.kind, value.as_deref()) {
                (ConnectionKind::Microsoft | ConnectionKind::Google, Some(v)) => (
                    flow_nodes::oauth::account_of(v),
                    flow_nodes::oauth::scope_of(v),
                ),
                // The workspace and bot Notion named when it was saved.
                (ConnectionKind::Notion, Some(v)) => {
                    (flow_nodes::nodes::notion::account_of(v), None)
                }
                _ => (None, None),
            };
            let notion_write_workspace = (connection.kind == ConnectionKind::Notion)
                .then(|| {
                    value
                        .as_deref()
                        .and_then(flow_nodes::nodes::notion::Token::parse)
                })
                .flatten()
                .filter(|token| token.write_grant.is_some())
                .map(|token| token.workspace_id);
            Ok(ConnectionStatus {
                connection,
                has_value: value.is_some(),
                account,
                scope,
                notion_write_workspace,
            })
        })
        .collect()
}

/// Trims hosts and drops empty ones, then checks the connection.
fn tidy(mut c: Connection) -> AppResult<Connection> {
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

/// Adds a connection with its value and returns the updated list.
pub fn create(
    db: &Db,
    vault: &Vault,
    new: NewConnection,
    value: &str,
) -> AppResult<Vec<ConnectionStatus>> {
    if let Some(service) = new.kind.service() {
        return Err(format!(
            "{service} connections are added with Connect {service}"
        ));
    }
    let connection = tidy(Connection {
        id: uuid::Uuid::new_v4().to_string(),
        name: new.name,
        kind: new.kind,
        header: new.header,
        host_allowlist: new.host_allowlist,
    })?;
    if value.is_empty() {
        return Err("enter the connection's value".into());
    }
    db.with(|s| s.save_connection(&connection))?;
    if let Err(e) = vault.0.set_secret(&connection.id, value) {
        // Don't leave a connection behind that can never work.
        let _ = db.with(|s| s.delete_connection(&connection.id));
        return Err(e.to_string());
    }
    statuses(db, vault)
}

/// Saves a connection's metadata, and its value when `value` is given
/// (`None` keeps the stored one). Returns the updated list.
pub fn update(
    db: &Db,
    vault: &Vault,
    connection: Connection,
    value: Option<String>,
) -> AppResult<Vec<ConnectionStatus>> {
    let before = db.with(|s| s.connection(&connection.id))?;
    let connection = if before.kind.signs_in() || connection.kind.signs_in() {
        // Only the name of a sign-in connection changes here: its kind,
        // hosts and grant come from signing in (Reconnect).
        let service = before
            .kind
            .service()
            .or(connection.kind.service())
            .unwrap_or("this");
        if before.kind != connection.kind {
            return Err(format!(
                "a {service} connection can't change kind; add a new connection"
            ));
        }
        if value.as_deref().is_some_and(|v| !v.is_empty()) {
            return Err(if before.kind == ConnectionKind::Notion {
                "replace a Notion connection's token from its card, so Notion can check it".into()
            } else {
                format!("sign in again with Reconnect to renew a {service} connection")
            });
        }
        tidy(Connection {
            name: connection.name,
            ..before
        })?
    } else {
        tidy(connection)?
    };
    db.with(|s| s.save_connection(&connection))?;
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        vault
            .0
            .set_secret(&connection.id, &value)
            .map_err(|e| e.to_string())?;
    }
    statuses(db, vault)
}

/// Removes a connection and its value. Workflows that use it fail with a
/// clear error until it's added again.
pub fn delete(db: &Db, vault: &Vault, id: &str) -> AppResult<Vec<ConnectionStatus>> {
    db.with(|s| s.delete_connection(id))?;
    vault.0.clear_secret(id).map_err(|e| e.to_string())?;
    statuses(db, vault)
}
