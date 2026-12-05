//! **Connect Outlook** and the folder picker (docs/EMAIL-CONNECTOR-PLAN.md,
//! Phase 1).
//!
//! Connecting signs the user in to Microsoft with delegated OAuth: the
//! authorization code flow with PKCE, as a public client, redirecting to a
//! loopback port this process listens on for the one answer. The code is
//! traded for a renewable grant, the account is read from Graph's `/me`,
//! and the grant is saved in the [`Vault`] as a Microsoft connection's
//! value, so the runner can renew it with the editor closed. Microsoft
//! grants the whole mailbox; the routine's step keeps to its folder.
//!
//! **Reconnect** signs in again for an existing connection (after access
//! was revoked, say). It must be the same account: a routine published for
//! one mailbox never starts reading another.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flow_core::{Connection, ConnectionKind, ConnectionStatus};
use flow_nodes::nodes::outlook::{self, Folders};
use flow_nodes::oauth::{self, Grant, Microsoft, SignInError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::connections::{self, Vault};
use crate::db::{AppResult, Db};

/// How long a sign-in may take before it's given up.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Mail settings, in the data folder (`mail-settings.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MailSettings {
    /// The Azure app registration's application (client) ID Outlook
    /// sign-ins use. `MINICODER_MICROSOFT_CLIENT_ID` wins when set.
    pub microsoft_client_id: String,
}

impl MailSettings {
    pub const FILE: &'static str = "mail-settings.json";
}

/// What Settings shows before connecting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OutlookSetup {
    /// The client ID sign-ins will use, if one is known.
    pub client_id: String,
    /// Whether it comes from `MINICODER_MICROSOFT_CLIENT_ID` (and can't be
    /// changed here).
    pub from_env: bool,
    /// The permissions a sign-in asks for.
    pub scopes: String,
    /// The permissions a sign-in asks for when it may also read message
    /// text (for **What needs a reply?**).
    pub text_scopes: String,
}

/// A sign-in under way: open `url` in a browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignIn {
    pub id: String,
    pub url: String,
}

type Outcome = Option<Result<String, String>>;

/// Sign-ins under way, by id.
type Pending = HashMap<String, (watch::Receiver<Outcome>, CancellationToken)>;

/// Outlook sign-ins and folder listings.
#[derive(Clone)]
pub struct Mail {
    db: Db,
    vault: Arc<dyn flow_ai::SecretStore>,
    microsoft: Microsoft,
    settings_path: Option<PathBuf>,
    pending: Arc<Mutex<Pending>>,
    /// The settings, when there's no data folder to keep them in.
    remembered: Arc<Mutex<MailSettings>>,
}

fn base64url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// A connection name for `account` that isn't taken: `outlook`, else
/// `outlook_<mailbox>`, else with a number.
fn free_name(taken: &[String], account: &str) -> String {
    let local: String = account
        .split('@')
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let mut candidates = vec!["outlook".to_string()];
    if !local.trim_matches('_').is_empty() {
        candidates.push(format!("outlook_{}", local.trim_matches('_')));
    }
    if let Some(name) = candidates.iter().find(|c| !taken.contains(c)) {
        return name.clone();
    }
    (2..)
        .map(|n| format!("{}_{n}", candidates.last().unwrap()))
        .find(|c| !taken.contains(c))
        .unwrap_or_default()
}

/// The query of a request line `GET /?a=b HTTP/1.1`, as pairs.
fn query(request: &str) -> HashMap<String, String> {
    let target = request.split_whitespace().nth(1).unwrap_or("/");
    reqwest_url(target)
        .map(|u| u.query_pairs().into_owned().collect())
        .unwrap_or_default()
}

fn reqwest_url(target: &str) -> Option<url::Url> {
    url::Url::parse(&format!("http://localhost{target}")).ok()
}

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>MiniCoder</title>\
<body style=\"font:15px system-ui;margin:4em auto;max-width:28em;color:#222\">\
<h2>Outlook is connected</h2><p>You can close this tab and go back to MiniCoder.</p>";

fn failed_page(why: &str) -> String {
    let why = why
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html><meta charset=utf-8><title>MiniCoder</title>\
<body style=\"font:15px system-ui;margin:4em auto;max-width:28em;color:#222\">\
<h2>Outlook wasn't connected</h2><p>{why}</p><p>Close this tab and try again in MiniCoder.</p>"
    )
}

impl Mail {
    pub fn new(db: Db, vault: &Vault, microsoft: Microsoft, data_dir: Option<PathBuf>) -> Self {
        Self {
            db,
            vault: vault.0.clone(),
            microsoft,
            settings_path: data_dir.map(|d| d.join(MailSettings::FILE)),
            pending: Arc::default(),
            remembered: Arc::default(),
        }
    }

    pub fn microsoft(&self) -> &Microsoft {
        &self.microsoft
    }

    fn settings(&self) -> MailSettings {
        match &self.settings_path {
            Some(path) => crate::read_settings(Some(path)),
            None => self
                .remembered
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }

    fn save_settings(&self, settings: MailSettings) -> AppResult<()> {
        crate::write_settings(self.settings_path.as_deref(), &settings)?;
        *self.remembered.lock().unwrap_or_else(|e| e.into_inner()) = settings;
        Ok(())
    }

    /// The client ID and permissions a sign-in will use.
    pub fn setup(&self) -> OutlookSetup {
        let env = oauth::client_id_from_env();
        OutlookSetup {
            from_env: env.is_some(),
            client_id: env.unwrap_or_else(|| self.settings().microsoft_client_id),
            scopes: oauth::SCOPES_BASIC.into(),
            text_scopes: oauth::SCOPES_TEXT.into(),
        }
    }

    /// Starts a sign-in. `client_id` (if given and not set by the
    /// environment) is remembered for next time. `reconnect` names the
    /// connection to sign in again for. With `read_text` the sign-in also
    /// asks for Mail.Read, so **What needs a reply?** can read message text.
    pub fn start(
        &self,
        client_id: Option<String>,
        reconnect: Option<String>,
        read_text: bool,
    ) -> AppResult<SignIn> {
        let scopes = if read_text {
            oauth::SCOPES_TEXT
        } else {
            oauth::SCOPES_BASIC
        };
        let mut setup = self.setup();
        if let Some(id) = client_id
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            && !setup.from_env
        {
            if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err("that isn't an application (client) ID".into());
            }
            if id != setup.client_id {
                let mut settings = self.settings();
                settings.microsoft_client_id = id.clone();
                self.save_settings(settings)?;
            }
            setup.client_id = id;
        }
        let existing = match &reconnect {
            Some(id) => {
                let c = self.db.with(|s| s.connection(id))?;
                if c.kind != ConnectionKind::Microsoft {
                    return Err(format!("`{}` isn't an Outlook connection", c.name));
                }
                Some(c)
            }
            None => None,
        };
        let before = existing
            .as_ref()
            .and_then(|c| self.vault.get_secret(&c.id).ok().flatten())
            .and_then(|v| Grant::parse(&v));
        let hint = before
            .as_ref()
            .map(|g| g.account.clone())
            .filter(|a| !a.is_empty());
        if setup.client_id.is_empty() {
            // Reconnecting signs in with the app the grant came from.
            setup.client_id = before.map(|g| g.client_id).unwrap_or_default();
        }
        if setup.client_id.is_empty() {
            return Err("enter the application (client) ID of your Azure app registration".into());
        }

        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| e.to_string())?;
        let port = std_listener.local_addr().map_err(|e| e.to_string())?.port();
        let redirect = format!("http://localhost:{port}/");
        let verifier = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let challenge = base64url(&sha2::Sha256::digest(verifier.as_bytes()));
        let state = uuid::Uuid::new_v4().simple().to_string();
        let mut params = vec![
            ("client_id", setup.client_id.as_str()),
            ("response_type", "code"),
            ("redirect_uri", redirect.as_str()),
            ("response_mode", "query"),
            ("scope", scopes),
            ("state", state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("prompt", "select_account"),
        ];
        if let Some(h) = &hint {
            params.push(("login_hint", h.as_str()));
        }
        let url = format!(
            "{}?{}",
            self.microsoft.authorize_url(),
            oauth::form(&params)
        );

        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = watch::channel(None);
        let cancel = CancellationToken::new();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), (rx, cancel.clone()));
        let this = self.clone();
        let flow = Flow {
            client_id: setup.client_id,
            redirect,
            verifier,
            state,
            existing,
            scopes,
        };
        tokio::spawn(async move {
            let listener = match tokio::net::TcpListener::from_std(std_listener) {
                Ok(l) => l,
                Err(e) => {
                    let _ = tx.send(Some(Err(e.to_string())));
                    return;
                }
            };
            let outcome = tokio::select! {
                r = this.finish(listener, flow) => r,
                _ = cancel.cancelled() => Err("the sign-in was cancelled".into()),
                _ = tokio::time::sleep(SIGN_IN_TIMEOUT) => Err("the sign-in took too long; try again".into()),
            };
            let _ = tx.send(Some(outcome));
        });
        Ok(SignIn { id, url })
    }

    /// Waits for sign-in `id` to finish, and returns the connections.
    pub async fn wait(&self, id: &str) -> AppResult<Vec<ConnectionStatus>> {
        let mut rx = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|(rx, _)| rx.clone())
            .ok_or("that sign-in isn't under way")?;
        let outcome = loop {
            if let Some(o) = rx.borrow().clone() {
                break o;
            }
            if rx.changed().await.is_err() {
                break Err("the sign-in stopped".into());
            }
        };
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        outcome?;
        connections::statuses(&self.db, &Vault(self.vault.clone()))
    }

    /// Gives up sign-in `id`.
    pub fn cancel(&self, id: &str) {
        if let Some((_, cancel)) = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
        {
            cancel.cancel();
        }
    }

    /// Takes the browser's redirect, trades its code and saves the
    /// connection. Returns the connection's id.
    async fn finish(
        &self,
        listener: tokio::net::TcpListener,
        flow: Flow,
    ) -> Result<String, String> {
        loop {
            let (mut socket, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let mut buf = vec![0; 16 * 1024];
            let n = tokio::time::timeout(Duration::from_secs(10), socket.read(&mut buf))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let params = query(request.lines().next().unwrap_or_default());
            // Browsers also ask for a favicon, and anything else on this
            // port isn't the answer: only a request carrying our state is.
            if params.get("state") != Some(&flow.state) {
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    )
                    .await;
                continue;
            }
            let result = match (params.get("code"), params.get("error")) {
                (Some(code), _) => self.complete(&flow, code).await,
                (None, Some(error)) => Err(format!(
                    "Microsoft didn't sign you in ({error}){}",
                    params
                        .get("error_description")
                        .and_then(|d| d.lines().next())
                        .map(|d| format!(": {d}"))
                        .unwrap_or_default()
                )),
                (None, None) => Err("Microsoft's answer had no code".into()),
            };
            let page = match &result {
                Ok(_) => DONE_PAGE.to_string(),
                Err(e) => failed_page(e),
            };
            let _ = socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
                        page.len()
                    )
                    .as_bytes(),
                )
                .await;
            return result;
        }
    }

    async fn complete(&self, flow: &Flow, code: &str) -> Result<String, String> {
        let body = oauth::form(&[
            ("client_id", &flow.client_id),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &flow.redirect),
            ("code_verifier", &flow.verifier),
            ("scope", flow.scopes),
        ]);
        let previous = Grant {
            client_id: flow.client_id.clone(),
            ..Grant::default()
        };
        let mut grant = self
            .microsoft
            .token_request(&body, &previous)
            .await
            .map_err(|(_, e)| e)?;
        if grant.refresh_token.is_empty() {
            return Err(
                "Microsoft didn't grant offline access, so routines couldn't read mail later"
                    .into(),
            );
        }
        grant.account = self.account(&grant.access_token).await?;
        let vault = Vault(self.vault.clone());
        // Signing in again as an account that already has a connection
        // renews that one rather than adding a second.
        let existing = flow.existing.clone().or_else(|| {
            self.db
                .with(|s| s.list_connections())
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.kind == ConnectionKind::Microsoft)
                .find(|c| {
                    self.vault
                        .get_secret(&c.id)
                        .ok()
                        .flatten()
                        .and_then(|v| oauth::account_of(&v))
                        .is_some_and(|a| a.eq_ignore_ascii_case(&grant.account))
                })
        });
        match &existing {
            Some(c) => {
                let before = self
                    .vault
                    .get_secret(&c.id)
                    .ok()
                    .flatten()
                    .and_then(|v| oauth::account_of(&v));
                if let Some(before) = before
                    && !before.eq_ignore_ascii_case(&grant.account)
                {
                    return Err(format!(
                        "you signed in as {}, but `{}` is {before}'s connection; sign in as {before}, or use Connect Outlook to add {} as another connection",
                        grant.account, c.name, grant.account
                    ));
                }
                let mut connection = c.clone();
                connection.host_allowlist = self.microsoft.hosts();
                self.db.with(|s| s.save_connection(&connection))?;
                self.vault
                    .set_secret(&c.id, &grant.to_value())
                    .map_err(|e| e.to_string())?;
                Ok(c.id.clone())
            }
            None => {
                let taken = connections::names(&self.db);
                let connection = Connection {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: free_name(&taken, &grant.account),
                    kind: ConnectionKind::Microsoft,
                    header: None,
                    host_allowlist: self.microsoft.hosts(),
                };
                connection.check()?;
                self.db.with(|s| s.save_connection(&connection))?;
                if let Err(e) = vault.0.set_secret(&connection.id, &grant.to_value()) {
                    let _ = self.db.with(|s| s.delete_connection(&connection.id));
                    return Err(e.to_string());
                }
                Ok(connection.id)
            }
        }
    }

    /// The signed-in account's address, from Graph.
    async fn account(&self, token: &str) -> Result<String, String> {
        let response = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?
            .get(format!(
                "{}/me?$select=mail,userPrincipalName,displayName",
                self.microsoft.graph
            ))
            .bearer_auth(token)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| {
                format!(
                    "couldn't read the account from Microsoft: {}",
                    e.without_url()
                )
            })?;
        if !response.status().is_success() {
            return Err(format!(
                "couldn't read the account from Microsoft ({})",
                response.status()
            ));
        }
        let me: Value = response.json().await.unwrap_or(Value::Null);
        me["mail"]
            .as_str()
            .or_else(|| me["userPrincipalName"].as_str())
            .filter(|a| !a.is_empty())
            .map(String::from)
            .ok_or_else(|| "Microsoft didn't say which account signed in".into())
    }

    /// The folders of the Outlook connection `connection`, for the picker.
    pub async fn folders(&self, connection: &str) -> AppResult<Folders> {
        let secrets = connections::secrets(&self.db, &Vault(self.vault.clone()));
        outlook::folders(&self.microsoft, &secrets, connection)
            .await
            .map_err(|e| match e {
                SignInError::Reauthorize { message, .. } => message,
                SignInError::Failed(message) => message,
            })
    }
}

struct Flow {
    client_id: String,
    redirect: String,
    verifier: String,
    state: String,
    existing: Option<Connection>,
    /// The permissions asked for.
    scopes: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_base64url_sha256() {
        // RFC 7636, appendix B.
        let challenge = base64url(&sha2::Sha256::digest(
            b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        ));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn names_are_free() {
        assert_eq!(free_name(&[], "sam@contoso.com"), "outlook");
        assert_eq!(
            free_name(&["outlook".into()], "Sam.Lee@contoso.com"),
            "outlook_sam_lee"
        );
        assert_eq!(
            free_name(&["outlook".into(), "outlook_sam".into()], "sam@x.com"),
            "outlook_sam_2"
        );
    }
}
