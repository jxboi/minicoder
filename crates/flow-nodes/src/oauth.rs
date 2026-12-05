//! Delegated sign-in for mail connections (docs/EMAIL-CONNECTOR-PLAN.md).
//!
//! **Connect Outlook** signs the user in to Microsoft with OAuth (the app
//! does that part) and saves a [`Grant`] as the connection's value: the
//! renewable refresh token, the last access token and when it expires, the
//! client it was issued to, and the account. Mail steps call
//! [`Microsoft::access_token`], which hands out the saved access token
//! while it's fresh and otherwise trades the refresh token for a new pair,
//! saving it back. Refreshes of one connection take turns within a process,
//! and each rereads the grant after its turn comes, so two steps don't both
//! spend the same refresh token.
//!
//! A grant never leaves this module except as a bearer token for the
//! connection's own hosts: [`crate::Secrets::resolve`] refuses sign-in
//! connections, so an HTTP node, a template or an MCP server can't send it
//! anywhere.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use flow_core::{Connection, ConnectionKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::secrets::{Redactor, Secrets};

/// Microsoft's sign-in service, for any work, school or personal account.
pub const MICROSOFT_LOGIN: &str = "https://login.microsoftonline.com/common";

/// Microsoft Graph.
pub const GRAPH_API: &str = "https://graph.microsoft.com/v1.0";

/// What Phase 1 asks for: stay signed in, who the account is, and mail
/// metadata (sender, subject, time, conversation, link), never bodies.
/// [Mail.ReadBasic](https://learn.microsoft.com/en-us/graph/permissions-reference#mailreadbasic)
pub const SCOPES_BASIC: &str = "offline_access User.Read Mail.ReadBasic";

/// What a sign-in asks for when the user also lets MiniCoder read message
/// text, for **What needs a reply?** (Phase 3): [`SCOPES_BASIC`] and
/// [Mail.Read](https://learn.microsoft.com/en-us/graph/permissions-reference#mailread).
pub const SCOPES_TEXT: &str = "offline_access User.Read Mail.ReadBasic Mail.Read";

/// The permission that reads message text.
pub const MAIL_READ: &str = "Mail.Read";

/// The permissions a stored value was granted, for Settings.
pub fn scope_of(value: &str) -> Option<String> {
    Grant::parse(value)
        .map(|g| g.scope)
        .filter(|s| !s.trim().is_empty())
}

/// Refresh this long before the access token runs out.
const EARLY: i64 = 120;

const TIMEOUT: Duration = Duration::from_secs(30);

/// Where Microsoft is reached: the real services, or local stand-ins for
/// demos and tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Microsoft {
    /// The authority: `https://login.microsoftonline.com/common`.
    pub login: String,
    /// Graph's base URL: `https://graph.microsoft.com/v1.0`.
    pub graph: String,
}

impl Default for Microsoft {
    fn default() -> Self {
        Self {
            login: MICROSOFT_LOGIN.into(),
            graph: GRAPH_API.into(),
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
}

/// The application (client) ID of an Azure app registration, from
/// `MINICODER_MICROSOFT_CLIENT_ID`, if set.
pub fn client_id_from_env() -> Option<String> {
    env("MINICODER_MICROSOFT_CLIENT_ID")
}

/// The host of a base URL.
pub fn host_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_default()
}

/// `pairs` as an `application/x-www-form-urlencoded` string.
pub fn form(pairs: &[(&str, &str)]) -> String {
    let mut url = reqwest::Url::parse("http://x/").expect("static URL");
    url.query_pairs_mut().extend_pairs(pairs);
    url.query().unwrap_or_default().to_string()
}

/// What a sign-in connection stores as its value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Grant {
    /// The app registration the tokens were issued to; refreshing needs it.
    pub client_id: String,
    pub refresh_token: String,
    pub access_token: String,
    /// Unix seconds.
    pub expires_at: i64,
    /// The signed-in account's address.
    pub account: String,
    /// The permissions granted, space-separated.
    pub scope: String,
}

impl Grant {
    pub fn parse(value: &str) -> Option<Self> {
        serde_json::from_str::<Self>(value)
            .ok()
            .filter(|g| !g.refresh_token.is_empty())
    }

    pub fn to_value(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Whether `permission` (e.g. `Mail.Read`) was granted.
    pub fn has_scope(&self, permission: &str) -> bool {
        self.scope.split_whitespace().any(|s| {
            s.eq_ignore_ascii_case(permission)
                || s.to_ascii_lowercase()
                    .ends_with(&format!("/{}", permission.to_ascii_lowercase()))
        })
    }
}

/// The account a stored value signed in as, for Settings.
pub fn account_of(value: &str) -> Option<String> {
    Grant::parse(value)
        .map(|g| g.account)
        .filter(|a| !a.is_empty())
}

/// Why no token could be had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInError {
    /// The user has to connect again: nothing saved, or Microsoft refused
    /// the saved sign-in (revoked, expired, password changed). Carries the
    /// connection's id.
    Reauthorize { connection: String, message: String },
    /// Anything else: no such connection, the network, Microsoft down.
    Failed(String),
}

impl std::fmt::Display for SignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Reauthorize { message, .. } | Self::Failed(message) => f.write_str(message),
        }
    }
}

/// A connection and a fresh access token for it.
pub struct Session {
    pub connection: Connection,
    pub token: String,
    pub grant: Grant,
}

/// One lock per connection id, so a process refreshes a grant once at a
/// time.
fn turn(connection: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(connection.to_string())
        .or_default()
        .clone()
}

/// Token endpoint errors that mean the sign-in itself is no good.
fn refused(error: &str) -> bool {
    matches!(
        error,
        "invalid_grant" | "interaction_required" | "consent_required" | "unauthorized_client"
    )
}

impl Microsoft {
    /// `MINICODER_MICROSOFT_LOGIN` and `MINICODER_GRAPH_API` if set (local
    /// stand-ins), else the real services.
    pub fn from_env() -> Self {
        Self {
            login: env("MINICODER_MICROSOFT_LOGIN").unwrap_or_else(|| MICROSOFT_LOGIN.into()),
            graph: env("MINICODER_GRAPH_API").unwrap_or_else(|| GRAPH_API.into()),
        }
    }

    pub fn authorize_url(&self) -> String {
        format!("{}/oauth2/v2.0/authorize", self.login)
    }

    pub fn token_url(&self) -> String {
        format!("{}/oauth2/v2.0/token", self.login)
    }

    /// The hosts a Microsoft connection may be sent to: sign-in and Graph.
    pub fn hosts(&self) -> Vec<String> {
        let mut hosts = vec![host_of(&self.login), host_of(&self.graph)];
        hosts.dedup();
        hosts.retain(|h| !h.is_empty());
        hosts
    }

    /// Posts a token request; on success, the grant it makes, keeping
    /// `previous`'s refresh token and account if the answer leaves them
    /// out.
    pub async fn token_request(
        &self,
        body: &str,
        previous: &Grant,
    ) -> Result<Grant, (bool, String)> {
        let response = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| (false, e.to_string()))?
            .post(self.token_url())
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body.to_string())
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                (
                    false,
                    format!("Microsoft sign-in couldn't be reached: {}", e.without_url()),
                )
            })?;
        let status = response.status();
        let v: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() || v["access_token"].as_str().is_none() {
            let error = v["error"].as_str().unwrap_or_default();
            let detail = v["error_description"]
                .as_str()
                .and_then(|d| d.lines().next())
                .unwrap_or_default();
            return Err((
                refused(error),
                format!(
                    "Microsoft sign-in answered {status}{}{}",
                    if error.is_empty() {
                        String::new()
                    } else {
                        format!(" ({error})")
                    },
                    if detail.is_empty() {
                        String::new()
                    } else {
                        format!(": {detail}")
                    }
                ),
            ));
        }
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Ok(Grant {
            client_id: previous.client_id.clone(),
            refresh_token: Some(text("refresh_token"))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| previous.refresh_token.clone()),
            access_token: text("access_token"),
            expires_at: chrono::Utc::now().timestamp() + v["expires_in"].as_i64().unwrap_or(3600),
            account: previous.account.clone(),
            scope: Some(text("scope"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| previous.scope.clone()),
        })
    }

    /// A fresh access token for the Microsoft connection `name`, refreshed
    /// and saved back if the last one is (nearly) spent. The token is added
    /// to `redactor`.
    pub async fn access_token(
        &self,
        secrets: &Secrets,
        name: &str,
        redactor: &Redactor,
    ) -> Result<Session, SignInError> {
        self.token(secrets, name, redactor, None).await
    }

    /// A new access token in place of `refused`, which the service turned
    /// down before it was due to expire (revoked, or the clock is off).
    /// If another step already renewed it, that token is used.
    pub async fn renew(
        &self,
        secrets: &Secrets,
        name: &str,
        redactor: &Redactor,
        refused: &str,
    ) -> Result<Session, SignInError> {
        self.token(secrets, name, redactor, Some(refused)).await
    }

    async fn token(
        &self,
        secrets: &Secrets,
        name: &str,
        redactor: &Redactor,
        refused: Option<&str>,
    ) -> Result<Session, SignInError> {
        let connection = secrets
            .connection(name)
            .map_err(|e| SignInError::Failed(e.0))?;
        if connection.kind != ConnectionKind::Microsoft {
            return Err(SignInError::Failed(format!(
                "connection `{name}` isn't an Outlook connection; use Connect Outlook in Settings → Connections"
            )));
        }
        for host in [host_of(&self.login), host_of(&self.graph)] {
            if !connection.allows(&host) {
                return Err(SignInError::Failed(format!(
                    "connection `{name}` may only be sent to {}, not `{host}`",
                    connection.host_allowlist.join(", ")
                )));
            }
        }
        let reauthorize = |message: String| SignInError::Reauthorize {
            connection: connection.id.clone(),
            message,
        };
        let read = || -> Result<Grant, SignInError> {
            let value = secrets
                .value(&connection.id)
                .map_err(|e| SignInError::Failed(e.0))?;
            value.as_deref().and_then(Grant::parse).ok_or_else(|| {
                reauthorize(format!(
                    "connection `{name}` isn't signed in; connect Outlook again in Settings → Connections"
                ))
            })
        };
        let now = chrono::Utc::now().timestamp();
        let fresh = |g: &Grant, now: i64| {
            !g.access_token.is_empty()
                && g.expires_at - EARLY > now
                && Some(g.access_token.as_str()) != refused
        };
        let grant = read()?;
        if fresh(&grant, now) {
            redactor.add(&grant.refresh_token);
            redactor.add(&grant.access_token);
            return Ok(Session {
                token: grant.access_token.clone(),
                connection,
                grant,
            });
        }
        let lock = turn(&connection.id);
        let _turn = lock.lock().await;
        // Another step may have refreshed while this one waited.
        let grant = read()?;
        redactor.add(&grant.refresh_token);
        let now = chrono::Utc::now().timestamp();
        if fresh(&grant, now) {
            redactor.add(&grant.access_token);
            return Ok(Session {
                token: grant.access_token.clone(),
                connection,
                grant,
            });
        }
        let body = form(&[
            ("client_id", &grant.client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", &grant.refresh_token),
            ("scope", &grant.scope),
        ]);
        let fresh = match self.token_request(&body, &grant).await {
            Ok(g) => g,
            Err((true, message)) => {
                return Err(reauthorize(format!(
                    "Microsoft refused connection `{name}`'s sign-in; connect Outlook again in Settings → Connections ({message})"
                )));
            }
            Err((false, message)) => return Err(SignInError::Failed(message)),
        };
        redactor.add(&fresh.refresh_token);
        redactor.add(&fresh.access_token);
        secrets
            .save_value(&connection.id, &fresh.to_value())
            .map_err(|e| SignInError::Failed(format!("couldn't save the renewed sign-in: {e}")))?;
        Ok(Session {
            token: fresh.access_token.clone(),
            connection,
            grant: fresh,
        })
    }
}
