//! Connections: metadata in SQLite, values in the [`Vault`].

use std::sync::Arc;

use flow_ai::SecretStore;
use flow_nodes::Secrets;

use crate::db::Db;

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
