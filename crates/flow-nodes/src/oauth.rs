//! Delegated sign-in for mail connections (docs/EMAIL-CONNECTOR-PLAN.md).
//!
//! **Connect Outlook** and **Connect Gmail** sign the user in to Microsoft
//! or Google with OAuth (the app does that part) and save a [`Grant`] as
//! the connection's value: the renewable refresh token, the last access
//! token and when it expires, the client it was issued to, and the account.
//! Mail steps call [`Provider::access_token`], which hands out the saved
//! access token while it's fresh and otherwise trades the refresh token for
//! a new pair, saving it back. [`Microsoft`] and [`Google`] differ only in
//! their endpoints, hosts and refresh request; the turn-taking, rereading
//! and saving are shared. Refreshes of one connection take turns within a process,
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

/// The permission that sends mail as the signed-in account
/// ([Mail.Send](https://learn.microsoft.com/en-us/graph/permissions-reference#mailsend)),
/// asked for only when the user ticks **Also send mail** (Phase 5).
pub const MAIL_SEND: &str = "Mail.Send";

/// What an Outlook sign-in asks for: [`SCOPES_BASIC`], plus Mail.Read with
/// `read_text` and Mail.Send with `send`.
pub fn outlook_scopes(read_text: bool, send: bool) -> String {
    let mut scopes = if read_text { SCOPES_TEXT } else { SCOPES_BASIC }.to_string();
    if send {
        scopes.push(' ');
        scopes.push_str(MAIL_SEND);
    }
    scopes
}

/// Google's sign-in page (the authorization endpoint).
pub const GOOGLE_AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// Google's token endpoint.
pub const GOOGLE_TOKEN: &str = "https://oauth2.googleapis.com/token";
/// The Gmail API.
pub const GMAIL_API: &str = "https://gmail.googleapis.com/gmail/v1";

/// What **Connect Gmail** asks for by default: message metadata (labels,
/// sender, subject, time, thread), never bodies.
/// [gmail.metadata](https://developers.google.com/workspace/gmail/api/auth/scopes)
pub const GMAIL_METADATA: &str = "https://www.googleapis.com/auth/gmail.metadata";
/// What it asks for when the user also lets MiniCoder read message text,
/// for **What needs a reply?**. Asked for alone: Gmail applies the
/// metadata scope's limits to any request a token with it makes.
pub const GMAIL_READONLY: &str = "https://www.googleapis.com/auth/gmail.readonly";
/// The Google scopes a sign-in asks for, by default and with text.
pub const GOOGLE_SCOPES_BASIC: &str = GMAIL_METADATA;
pub const GOOGLE_SCOPES_TEXT: &str = GMAIL_READONLY;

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

/// The OAuth client ID of a Google Cloud "Desktop app" client, from
/// `MINICODER_GOOGLE_CLIENT_ID`, if set.
pub fn google_client_id_from_env() -> Option<String> {
    env("MINICODER_GOOGLE_CLIENT_ID")
}

/// The Desktop app client's secret, from `MINICODER_GOOGLE_CLIENT_SECRET`.
/// Google issues one to installed apps and expects it in token requests,
/// but says it can't be kept secret in a desktop app, so it isn't treated
/// as one: PKCE protects the sign-in.
pub fn google_client_secret_from_env() -> Option<String> {
    env("MINICODER_GOOGLE_CLIENT_SECRET")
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
    /// The Desktop app client's secret, for Google (not confidential; see
    /// [`google_client_secret_from_env`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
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
    /// The user has to connect again: nothing saved, or the service refused
    /// the saved sign-in (revoked, expired, password changed). Carries the
    /// connection's id.
    Reauthorize { connection: String, message: String },
    /// Anything else: no such connection, the network, the service down.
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

/// A sign-in service a mail connection renews its tokens with.
#[async_trait::async_trait]
pub trait Provider: Send + Sync {
    /// The connection kind it signs in.
    fn kind(&self) -> ConnectionKind;
    /// `Microsoft` or `Google`, for messages.
    fn company(&self) -> &'static str;
    /// `Outlook` or `Gmail`, for messages.
    fn service(&self) -> &'static str;
    fn token_url(&self) -> String;
    /// The hosts its connections may be sent to.
    fn hosts(&self) -> Vec<String>;
    /// The body of a refresh request for `grant`.
    fn refresh_body(&self, grant: &Grant) -> String;

    /// Posts a token request; on success, the grant it makes, keeping
    /// `previous`'s refresh token, client and account if the answer leaves
    /// them out.
    async fn token_request(&self, body: &str, previous: &Grant) -> Result<Grant, (bool, String)> {
        let company = self.company();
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
                    format!("{company} sign-in couldn't be reached: {}", e.without_url()),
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
                    "{company} sign-in answered {status}{}{}",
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
            client_secret: previous.client_secret.clone(),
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

    /// A fresh access token for the connection `name`, refreshed and saved
    /// back if the last one is (nearly) spent. The token is added to
    /// `redactor`.
    async fn access_token(
        &self,
        secrets: &Secrets,
        name: &str,
        redactor: &Redactor,
    ) -> Result<Session, SignInError> {
        token(self, secrets, name, redactor, None).await
    }

    /// A new access token in place of `refused`, which the service turned
    /// down before it was due to expire (revoked, or the clock is off).
    /// If another step already renewed it, that token is used.
    async fn renew(
        &self,
        secrets: &Secrets,
        name: &str,
        redactor: &Redactor,
        refused: &str,
    ) -> Result<Session, SignInError> {
        token(self, secrets, name, redactor, Some(refused)).await
    }
}

async fn token<P: Provider + ?Sized>(
    provider: &P,
    secrets: &Secrets,
    name: &str,
    redactor: &Redactor,
    refused: Option<&str>,
) -> Result<Session, SignInError> {
    let (company, service) = (provider.company(), provider.service());
    let connection = secrets
        .connection(name)
        .map_err(|e| SignInError::Failed(e.0))?;
    if connection.kind != provider.kind() {
        return Err(SignInError::Failed(format!(
            "connection `{name}` isn't a{} {service} connection; use Connect {service} in Settings → Connections",
            if service.starts_with(['A', 'E', 'I', 'O', 'U']) {
                "n"
            } else {
                ""
            }
        )));
    }
    for host in provider.hosts() {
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
                "connection `{name}` isn't signed in; connect {service} again in Settings → Connections"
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
    let body = provider.refresh_body(&grant);
    let fresh = match provider.token_request(&body, &grant).await {
        Ok(g) => g,
        Err((true, message)) => {
            return Err(reauthorize(format!(
                "{company} refused connection `{name}`'s sign-in; connect {service} again in Settings → Connections ({message})"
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
}

#[async_trait::async_trait]
impl Provider for Microsoft {
    fn kind(&self) -> ConnectionKind {
        ConnectionKind::Microsoft
    }
    fn company(&self) -> &'static str {
        "Microsoft"
    }
    fn service(&self) -> &'static str {
        "Outlook"
    }
    fn token_url(&self) -> String {
        format!("{}/oauth2/v2.0/token", self.login)
    }

    /// Sign-in and Graph.
    fn hosts(&self) -> Vec<String> {
        let mut hosts = vec![host_of(&self.login), host_of(&self.graph)];
        hosts.dedup();
        hosts.retain(|h| !h.is_empty());
        hosts
    }

    fn refresh_body(&self, grant: &Grant) -> String {
        form(&[
            ("client_id", &grant.client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", &grant.refresh_token),
            ("scope", &grant.scope),
        ])
    }
}

/// Where Google is reached: the real services, or local stand-ins for
/// demos and tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Google {
    /// The sign-in page: `https://accounts.google.com/o/oauth2/v2/auth`.
    pub authorize: String,
    /// The token endpoint: `https://oauth2.googleapis.com/token`.
    pub token: String,
    /// The Gmail API's base URL: `https://gmail.googleapis.com/gmail/v1`.
    pub gmail: String,
}

impl Default for Google {
    fn default() -> Self {
        Self {
            authorize: GOOGLE_AUTHORIZE.into(),
            token: GOOGLE_TOKEN.into(),
            gmail: GMAIL_API.into(),
        }
    }
}

impl Google {
    /// `MINICODER_GOOGLE_LOGIN` (a stand-in serving both `/auth` and
    /// `/token`) and `MINICODER_GMAIL_API` if set, else the real services.
    pub fn from_env() -> Self {
        let mut google = Self::default();
        if let Some(login) = env("MINICODER_GOOGLE_LOGIN") {
            google.authorize = format!("{login}/auth");
            google.token = format!("{login}/token");
        }
        if let Some(api) = env("MINICODER_GMAIL_API") {
            google.gmail = api;
        }
        google
    }

    /// A stand-in at `base`: `{base}/auth`, `{base}/token` and
    /// `{base}/gmail/v1`.
    pub fn local(base: &str) -> Self {
        let base = base.trim_end_matches('/');
        Self {
            authorize: format!("{base}/auth"),
            token: format!("{base}/token"),
            gmail: format!("{base}/gmail/v1"),
        }
    }
}

#[async_trait::async_trait]
impl Provider for Google {
    fn kind(&self) -> ConnectionKind {
        ConnectionKind::Google
    }
    fn company(&self) -> &'static str {
        "Google"
    }
    fn service(&self) -> &'static str {
        "Gmail"
    }
    fn token_url(&self) -> String {
        self.token.clone()
    }

    /// The token endpoint and the Gmail API. The sign-in page only ever
    /// sees the browser, never a token.
    fn hosts(&self) -> Vec<String> {
        let mut hosts = vec![host_of(&self.token), host_of(&self.gmail)];
        hosts.dedup();
        hosts.retain(|h| !h.is_empty());
        hosts
    }

    fn refresh_body(&self, grant: &Grant) -> String {
        let mut pairs = vec![
            ("client_id", grant.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", grant.refresh_token.as_str()),
        ];
        if !grant.client_secret.is_empty() {
            pairs.push(("client_secret", grant.client_secret.as_str()));
        }
        form(&pairs)
    }
}
