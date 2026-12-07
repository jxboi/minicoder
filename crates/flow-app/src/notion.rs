//! **Connect Notion** and the database picker
//! (docs/NOTION-CONNECTOR-PLAN.md, Phase 1).
//!
//! Connecting takes an internal integration's token, checks it with
//! Notion's `GET /v1/users/me`, and saves it in the [`Vault`] as a Notion
//! connection's value, with the workspace and bot Notion named. The
//! connection may be sent only to Notion's API host. Pasting a token for
//! an integration that already has a connection updates that one rather
//! than adding a second.
//!
//! **Replace token** sets a new token for an existing connection. It must
//! be the same workspace: a routine published for one workspace never
//! starts reading another.

use std::sync::Arc;

use flow_core::{Connection, ConnectionKind, ConnectionStatus};
use flow_nodes::nodes::notion::{self, DataSources, NotionError, Token};

use crate::connections::{self, Vault};
use crate::db::{AppResult, Db};

/// Notion tokens and data source listings.
#[derive(Clone)]
pub struct Notion {
    db: Db,
    vault: Arc<dyn flow_ai::SecretStore>,
    api: String,
}

/// A connection name for `workspace` that isn't taken: `notion`, else
/// `notion_<workspace>`, else with a number.
fn free_name(taken: &[String], workspace: &str) -> String {
    let slug: String = workspace
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let slug = slug
        .split('_')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    let mut candidates = vec!["notion".to_string()];
    if !slug.is_empty() {
        candidates.push(format!("notion_{slug}"));
    }
    if let Some(name) = candidates.iter().find(|c| !taken.contains(c)) {
        return name.clone();
    }
    (2..)
        .map(|n| format!("{}_{n}", candidates.last().unwrap()))
        .find(|c| !taken.contains(c))
        .unwrap_or_default()
}

impl Notion {
    pub fn new(db: Db, vault: &Vault, api: impl Into<String>) -> Self {
        Self {
            db,
            vault: vault.0.clone(),
            api: api.into(),
        }
    }

    /// The API Notion steps and this service reach.
    pub fn api(&self) -> &str {
        &self.api
    }

    fn stored(&self, id: &str) -> Option<Token> {
        self.vault
            .get_secret(id)
            .ok()
            .flatten()
            .and_then(|v| Token::parse(&v))
    }

    /// Checks `token` with Notion and saves it: as a new connection, as
    /// `reconnect`'s new token, or over the connection that already holds
    /// this integration's token. Returns the updated list.
    pub async fn connect(
        &self,
        token: &str,
        reconnect: Option<String>,
    ) -> AppResult<Vec<ConnectionStatus>> {
        self.connect_with_writes(token, reconnect, false).await
    }

    pub async fn connect_with_writes(
        &self,
        token: &str,
        reconnect: Option<String>,
        approved_writes: bool,
    ) -> AppResult<Vec<ConnectionStatus>> {
        let mut checked = notion::check_token(&self.api, token).await?;
        if approved_writes {
            if checked.workspace_id.is_empty() || checked.bot_id.is_empty() {
                return Err("Notion did not identify the workspace and integration".into());
            }
            checked.write_grant = Some(uuid::Uuid::new_v4().to_string());
        }
        let hosts = vec![notion::api_host(&self.api)];
        let notion_connections = || -> Vec<Connection> {
            self.db
                .with(|s| s.list_connections())
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.kind == ConnectionKind::Notion)
                .collect()
        };
        let existing = match reconnect {
            Some(id) => {
                let c = self.db.with(|s| s.connection(&id))?;
                if c.kind != ConnectionKind::Notion {
                    return Err(format!("`{}` isn't a Notion connection", c.name));
                }
                if let Some(before) = self.stored(&c.id)
                    && !before.workspace_id.is_empty()
                    && !checked.workspace_id.is_empty()
                    && before.workspace_id != checked.workspace_id
                {
                    return Err(format!(
                        "this token is for workspace {}, but `{}` is {}'s connection; use Connect Notion to add it as another connection",
                        checked.workspace_name, c.name, before.workspace_name
                    ));
                }
                Some(c)
            }
            None => notion_connections().into_iter().find(|c| {
                self.stored(&c.id).is_some_and(|t| {
                    !t.bot_id.is_empty()
                        && t.bot_id == checked.bot_id
                        && t.workspace_id == checked.workspace_id
                })
            }),
        };
        let vault = Vault(self.vault.clone());
        match existing {
            Some(c) => {
                let connection = Connection {
                    host_allowlist: hosts,
                    ..c
                };
                self.db.with(|s| s.save_connection(&connection))?;
                self.vault
                    .set_secret(&connection.id, &checked.to_value())
                    .map_err(|e| e.to_string())?;
            }
            None => {
                let taken = connections::names(&self.db);
                let connection = Connection {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: free_name(&taken, &checked.workspace_name),
                    kind: ConnectionKind::Notion,
                    header: None,
                    host_allowlist: hosts,
                };
                connection.check()?;
                self.db.with(|s| s.save_connection(&connection))?;
                if let Err(e) = vault.0.set_secret(&connection.id, &checked.to_value()) {
                    let _ = self.db.with(|s| s.delete_connection(&connection.id));
                    return Err(e.to_string());
                }
            }
        }
        connections::statuses(&self.db, &vault)
    }

    pub async fn resolve_write_target(
        &self,
        connection: &str,
        input: &str,
        allow_database: bool,
    ) -> AppResult<notion::write::ResolvedTarget> {
        let secrets = connections::secrets(&self.db, &Vault(self.vault.clone()));
        notion::write::resolve_target(&self.api, &secrets, connection, input, allow_database).await
    }

    /// The data sources the Notion connection `connection` can reach, for
    /// the picker.
    pub async fn data_sources(&self, connection: &str) -> AppResult<DataSources> {
        let secrets = connections::secrets(&self.db, &Vault(self.vault.clone()));
        notion::data_sources(&self.api, &secrets, connection)
            .await
            .map_err(|e| match e {
                NotionError::Reauthorize { message, .. } => message,
                NotionError::Failed(message) => message,
            })
    }

    /// The status, select and date properties of `data_source`, with
    /// their options, for the **Flag when…** rules editor.
    pub async fn properties(
        &self,
        connection: &str,
        data_source: &str,
    ) -> AppResult<Vec<notion::PropertyInfo>> {
        let secrets = connections::secrets(&self.db, &Vault(self.vault.clone()));
        notion::properties(&self.api, &secrets, connection, data_source)
            .await
            .map_err(|e| match e {
                NotionError::Reauthorize { message, .. } => message,
                NotionError::Failed(message) => message,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_free() {
        assert_eq!(free_name(&[], "Acme"), "notion");
        assert_eq!(
            free_name(&["notion".into()], "Acme Inc."),
            "notion_acme_inc"
        );
        assert_eq!(
            free_name(&["notion".into(), "notion_acme".into()], "Acme"),
            "notion_acme_2"
        );
        assert_eq!(free_name(&["notion".into()], ""), "notion_2");
    }
}
