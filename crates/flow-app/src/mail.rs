//! **Connect Outlook** and **Connect Gmail**, the folder picker and the
//! label picker (docs/EMAIL-CONNECTOR-PLAN.md, Phases 1 and 6).
//!
//! Connecting signs the user in to Microsoft or Google with delegated
//! OAuth: the authorization code flow with PKCE, as a public (desktop)
//! client, redirecting to a loopback port this process listens on for the
//! one answer. The code is traded for a renewable grant, the account is
//! read from Graph's `/me` or Gmail's profile, and the grant is saved in
//! the [`Vault`] as the connection's value, so the runner can renew it with
//! the editor closed. The service grants the whole mailbox; the routine's
//! step keeps to its folder or label.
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
use flow_nodes::oauth::{self, Google, Grant, Microsoft, Provider, SignInError};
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
    /// The Google Cloud Desktop app client's ID Gmail sign-ins use.
    /// `MINICODER_GOOGLE_CLIENT_ID` wins when set.
    pub google_client_id: String,
    /// That client's secret, which Google expects in token requests but
    /// says a desktop app can't keep secret.
    /// `MINICODER_GOOGLE_CLIENT_SECRET` wins when set.
    pub google_client_secret: String,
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
    /// The permission a sign-in adds when it may also send mail (Phase 5:
    /// **Also send mail**).
    pub send_scope: String,
}

/// What Settings shows before connecting Gmail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GmailSetup {
    /// The client ID sign-ins will use, if one is known.
    pub client_id: String,
    /// Whether a client secret is known.
    pub has_client_secret: bool,
    /// Whether the client comes from `MINICODER_GOOGLE_CLIENT_ID` (and
    /// can't be changed here).
    pub from_env: bool,
    /// The scopes a sign-in asks for.
    pub scopes: String,
    /// The scopes a sign-in asks for when it may also read message text
    /// (for **What needs a reply?**).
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

/// Outlook and Gmail sign-ins, and folder and label listings.
#[derive(Clone)]
pub struct Mail {
    db: Db,
    vault: Arc<dyn flow_ai::SecretStore>,
    microsoft: Microsoft,
    google: Google,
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

/// A connection name for `account` that isn't taken: `outlook` (or
/// `gmail`), else `outlook_<mailbox>`, else with a number.
fn free_name_for(prefix: &str, taken: &[String], account: &str) -> String {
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
    let mut candidates = vec![prefix.to_string()];
    if !local.trim_matches('_').is_empty() {
        candidates.push(format!("{prefix}_{}", local.trim_matches('_')));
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

fn done_page(service: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><title>MiniCoder</title>\
<body style=\"font:15px system-ui;margin:4em auto;max-width:28em;color:#222\">\
<h2>{service} is connected</h2><p>You can close this tab and go back to MiniCoder.</p>"
    )
}

fn failed_page(service: &str, why: &str) -> String {
    let why = why
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html><meta charset=utf-8><title>MiniCoder</title>\
<body style=\"font:15px system-ui;margin:4em auto;max-width:28em;color:#222\">\
<h2>{service} wasn't connected</h2><p>{why}</p><p>Close this tab and try again in MiniCoder.</p>"
    )
}

impl Mail {
    pub fn new(db: Db, vault: &Vault, microsoft: Microsoft, data_dir: Option<PathBuf>) -> Self {
        Self {
            db,
            vault: vault.0.clone(),
            microsoft,
            google: Google::default(),
            settings_path: data_dir.map(|d| d.join(MailSettings::FILE)),
            pending: Arc::default(),
            remembered: Arc::default(),
        }
    }

    /// Reaches Google at `google` (local stand-ins in tests and demos).
    pub fn with_google(mut self, google: Google) -> Self {
        self.google = google;
        self
    }

    pub fn microsoft(&self) -> &Microsoft {
        &self.microsoft
    }

    pub fn google(&self) -> &Google {
        &self.google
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
            send_scope: oauth::MAIL_SEND.into(),
        }
    }

    /// The Gmail client and scopes a sign-in will use.
    pub fn gmail_setup(&self) -> GmailSetup {
        let env = oauth::google_client_id_from_env();
        let settings = self.settings();
        let secret = oauth::google_client_secret_from_env()
            .unwrap_or_else(|| settings.google_client_secret.clone());
        GmailSetup {
            from_env: env.is_some(),
            client_id: env.unwrap_or(settings.google_client_id),
            has_client_secret: !secret.is_empty(),
            scopes: oauth::GOOGLE_SCOPES_BASIC.into(),
            text_scopes: oauth::GOOGLE_SCOPES_TEXT.into(),
        }
    }

    /// Starts an Outlook sign-in. `client_id` (if given and not set by the
    /// environment) is remembered for next time. `reconnect` names the
    /// connection to sign in again for. With `read_text` the sign-in also
    /// asks for Mail.Read, so **What needs a reply?** can read message text;
    /// with `send` (**Also send mail**) it also asks for Mail.Send, so
    /// replies the user approves can be sent. Neither is asked for
    /// otherwise.
    pub fn start(
        &self,
        client_id: Option<String>,
        reconnect: Option<String>,
        read_text: bool,
        send: bool,
    ) -> AppResult<SignIn> {
        let scopes = oauth::outlook_scopes(read_text, send);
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
        self.begin(
            Service::Outlook,
            setup.client_id,
            String::new(),
            reconnect,
            scopes,
        )
    }

    /// Starts a Gmail sign-in, like [`Self::start`]: `gmail.metadata`, or
    /// `gmail.readonly` with `read_text`. Never a scope that sends or
    /// changes mail. `client_id` and `client_secret` (if given and not set
    /// by the environment) are remembered for next time.
    pub fn start_gmail(
        &self,
        client_id: Option<String>,
        client_secret: Option<String>,
        reconnect: Option<String>,
        read_text: bool,
    ) -> AppResult<SignIn> {
        let scopes = if read_text {
            oauth::GOOGLE_SCOPES_TEXT
        } else {
            oauth::GOOGLE_SCOPES_BASIC
        }
        .to_string();
        let setup = self.gmail_setup();
        let mut settings = self.settings();
        let mut changed = false;
        let mut id = setup.client_id.clone();
        if let Some(given) = client_id
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            && !setup.from_env
        {
            if !given
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
            {
                return Err("that isn't an OAuth client ID".into());
            }
            if given != settings.google_client_id {
                settings.google_client_id = given.clone();
                changed = true;
            }
            id = given;
        }
        let mut secret = oauth::google_client_secret_from_env()
            .unwrap_or_else(|| settings.google_client_secret.clone());
        if let Some(given) = client_secret
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            && oauth::google_client_secret_from_env().is_none()
        {
            if given.chars().any(char::is_whitespace) {
                return Err("that isn't an OAuth client secret".into());
            }
            if given != settings.google_client_secret {
                settings.google_client_secret = given.clone();
                changed = true;
            }
            secret = given;
        }
        if changed {
            self.save_settings(settings)?;
        }
        self.begin(Service::Gmail, id, secret, reconnect, scopes)
    }

    fn begin(
        &self,
        service: Service,
        mut client_id: String,
        mut client_secret: String,
        reconnect: Option<String>,
        scopes: String,
    ) -> AppResult<SignIn> {
        let name = service.name();
        let existing = match &reconnect {
            Some(id) => {
                let c = self.db.with(|s| s.connection(id))?;
                if c.kind != service.kind() {
                    return Err(format!(
                        "`{}` isn't a{} {name} connection",
                        c.name,
                        if name == "Outlook" { "n" } else { "" }
                    ));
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
        if client_id.is_empty()
            && let Some(g) = before
        {
            // Reconnecting signs in with the app the grant came from.
            client_id = g.client_id;
            if client_secret.is_empty() {
                client_secret = g.client_secret;
            }
        }
        if client_id.is_empty() {
            return Err(match service {
                Service::Outlook => {
                    "enter the application (client) ID of your Azure app registration".into()
                }
                Service::Gmail => {
                    "enter the client ID of your Google Cloud OAuth client (Desktop app)".into()
                }
            });
        }

        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| e.to_string())?;
        let port = std_listener.local_addr().map_err(|e| e.to_string())?.port();
        // Google asks desktop apps to use the loopback IP literal.
        let redirect = match service {
            Service::Outlook => format!("http://localhost:{port}/"),
            Service::Gmail => format!("http://127.0.0.1:{port}/"),
        };
        let verifier = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let challenge = base64url(&sha2::Sha256::digest(verifier.as_bytes()));
        let state = uuid::Uuid::new_v4().simple().to_string();
        let mut params = vec![
            ("client_id", client_id.as_str()),
            ("response_type", "code"),
            ("redirect_uri", redirect.as_str()),
            ("scope", scopes.as_str()),
            ("state", state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ];
        match service {
            Service::Outlook => {
                params.push(("response_mode", "query"));
                params.push(("prompt", "select_account"));
            }
            Service::Gmail => {
                // A refresh token, every time: the runner needs one.
                params.push(("access_type", "offline"));
                params.push(("prompt", "select_account consent"));
                params.push(("include_granted_scopes", "false"));
            }
        }
        if let Some(h) = &hint {
            params.push(("login_hint", h.as_str()));
        }
        let authorize = match service {
            Service::Outlook => self.microsoft.authorize_url(),
            Service::Gmail => self.google.authorize.clone(),
        };
        let url = format!("{authorize}?{}", oauth::form(&params));

        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = watch::channel(None);
        let cancel = CancellationToken::new();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), (rx, cancel.clone()));
        let this = self.clone();
        let flow = Flow {
            service,
            client_id,
            client_secret,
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
            let company = flow.service.company();
            let result = match (params.get("code"), params.get("error")) {
                (Some(code), _) => self.complete(&flow, code).await,
                (None, Some(error)) => Err(format!(
                    "{company} didn't sign you in ({error}){}",
                    params
                        .get("error_description")
                        .and_then(|d| d.lines().next())
                        .map(|d| format!(": {d}"))
                        .unwrap_or_default()
                )),
                (None, None) => Err(format!("{company}'s answer had no code")),
            };
            let page = match &result {
                Ok(_) => done_page(flow.service.name()),
                Err(e) => failed_page(flow.service.name(), e),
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
        let mut pairs = vec![
            ("client_id", flow.client_id.as_str()),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", flow.redirect.as_str()),
            ("code_verifier", flow.verifier.as_str()),
        ];
        match flow.service {
            Service::Outlook => pairs.push(("scope", flow.scopes.as_str())),
            Service::Gmail if !flow.client_secret.is_empty() => {
                pairs.push(("client_secret", flow.client_secret.as_str()));
            }
            Service::Gmail => {}
        }
        let body = oauth::form(&pairs);
        let previous = Grant {
            client_id: flow.client_id.clone(),
            client_secret: flow.client_secret.clone(),
            ..Grant::default()
        };
        let provider: &dyn Provider = match flow.service {
            Service::Outlook => &self.microsoft,
            Service::Gmail => &self.google,
        };
        let company = flow.service.company();
        let mut grant = provider
            .token_request(&body, &previous)
            .await
            .map_err(|(_, e)| e)?;
        if grant.refresh_token.is_empty() {
            return Err(format!(
                "{company} didn't grant offline access, so routines couldn't read mail later"
            ));
        }
        if flow.service == Service::Gmail {
            // Never more than read access, whatever the answer says.
            if let Some(extra) = grant
                .scope
                .split_whitespace()
                .find(|s| *s != oauth::GMAIL_METADATA && *s != oauth::GMAIL_READONLY)
            {
                return Err(format!(
                    "Google granted `{extra}`, which MiniCoder doesn't ask for; connect again and allow only what's listed"
                ));
            }
            if grant.scope.trim().is_empty() {
                grant.scope = flow.scopes.clone();
            }
        }
        grant.account = match flow.service {
            Service::Outlook => self.account(&grant.access_token).await?,
            Service::Gmail => self.gmail_account(&grant.access_token).await?,
        };
        let service = flow.service;
        let name = service.name();
        let vault = Vault(self.vault.clone());
        // Signing in again as an account that already has a connection
        // renews that one rather than adding a second.
        let existing = flow.existing.clone().or_else(|| {
            self.db
                .with(|s| s.list_connections())
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.kind == service.kind())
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
                        "you signed in as {}, but `{}` is {before}'s connection; sign in as {before}, or use Connect {name} to add {} as another connection",
                        grant.account, c.name, grant.account
                    ));
                }
                let mut connection = c.clone();
                connection.host_allowlist = provider.hosts();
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
                    name: free_name_for(service.prefix(), &taken, &grant.account),
                    kind: service.kind(),
                    header: None,
                    host_allowlist: provider.hosts(),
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

    /// The signed-in Google account's address, from Gmail's profile (which
    /// `gmail.metadata` may read).
    async fn gmail_account(&self, token: &str) -> Result<String, String> {
        let response = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?
            .get(format!(
                "{}/users/me/profile",
                self.google.gmail.trim_end_matches('/')
            ))
            .bearer_auth(token)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("couldn't read the account from Gmail: {}", e.without_url()))?;
        if !response.status().is_success() {
            return Err(format!(
                "couldn't read the account from Gmail ({})",
                response.status()
            ));
        }
        let me: Value = response.json().await.unwrap_or(Value::Null);
        me["emailAddress"]
            .as_str()
            .filter(|a| !a.is_empty())
            .map(String::from)
            .ok_or_else(|| "Google didn't say which account signed in".into())
    }

    /// The labels of the Gmail connection `connection`, for the picker.
    pub async fn labels(&self, connection: &str) -> AppResult<Folders> {
        let secrets = connections::secrets(&self.db, &Vault(self.vault.clone()));
        flow_nodes::nodes::gmail::labels(&self.google, &secrets, connection)
            .await
            .map_err(|e| match e {
                SignInError::Reauthorize { message, .. } => message,
                SignInError::Failed(message) => message,
            })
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

    /// Supplies an Inbox default only when there's one signed-in mailbox.
    pub(crate) async fn default_inbox(&self) -> Option<(String, outlook::InboxFolder)> {
        let mut connected = self
            .db
            .with(|s| s.list_connections())
            .ok()?
            .into_iter()
            .filter(|c| c.kind == ConnectionKind::Microsoft)
            .filter(|c| {
                self.vault
                    .get_secret(&c.id)
                    .ok()
                    .flatten()
                    .and_then(|value| oauth::account_of(&value))
                    .is_some()
            });
        let name = connected.next()?.name;
        if connected.next().is_some() {
            return None;
        }
        let secrets = connections::secrets(&self.db, &Vault(self.vault.clone()));
        let inbox = outlook::inbox(&self.microsoft, &secrets, &name)
            .await
            .ok()?;
        Some((name, inbox))
    }
}

/// The mail service a sign-in is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Service {
    Outlook,
    Gmail,
}

impl Service {
    fn name(self) -> &'static str {
        match self {
            Self::Outlook => "Outlook",
            Self::Gmail => "Gmail",
        }
    }
    fn company(self) -> &'static str {
        match self {
            Self::Outlook => "Microsoft",
            Self::Gmail => "Google",
        }
    }
    fn kind(self) -> ConnectionKind {
        match self {
            Self::Outlook => ConnectionKind::Microsoft,
            Self::Gmail => ConnectionKind::Google,
        }
    }
    /// A new connection's name starts with this.
    fn prefix(self) -> &'static str {
        match self {
            Self::Outlook => "outlook",
            Self::Gmail => "gmail",
        }
    }
}

struct Flow {
    service: Service,
    client_id: String,
    /// Google's Desktop app client secret, if any.
    client_secret: String,
    redirect: String,
    verifier: String,
    state: String,
    existing: Option<Connection>,
    /// The permissions asked for.
    scopes: String,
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

    fn free_name(taken: &[String], account: &str) -> String {
        free_name_for("outlook", taken, account)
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
        assert_eq!(free_name_for("gmail", &[], "sam@example.com"), "gmail");
    }
}
