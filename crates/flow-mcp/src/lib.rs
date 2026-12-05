//! The MCP client. [`McpHub`] holds the MCP servers Settings lists and
//! implements [`flow_nodes::McpServers`] for the MCP nodes. It starts a
//! server the first time a run needs it, shares it with every run after
//! that, and stops it when its settings change or the app quits.
//!
//! Local servers are programs speaking MCP over stdin and stdout; remote
//! ones are reached over streamable HTTP. Secrets come from connections:
//! a remote server's auth names one, and a local server's environment may
//! use `{{ secrets.<name> }}`. Every secret a server was started with is
//! masked in the runs that call it.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use flow_core::{McpServer, McpToolInfo, McpTransport};
use flow_nodes::{McpServers, Redactor, Secrets, secrets::SecretTemplates};
use rmcp::model::{CallToolRequestParams, ProtocolVersion};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RunningService};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{Peer, RoleClient};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};

/// How long a server may take to start and answer the handshake. `npx`
/// may download the server first.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// How long listing a server's tools may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
/// Lines of a local server's stderr kept to explain a failed start.
const STDERR_LINES: usize = 20;

/// A server that is up: its connection, and what it was started with.
struct Live {
    peer: Peer<RoleClient>,
    service: tokio::sync::Mutex<Option<RunningService<RoleClient, ()>>>,
    /// Secret values the server was started or authenticated with.
    secrets: Vec<String>,
    /// Its tools, listed once.
    tools: tokio::sync::Mutex<Option<Vec<McpToolInfo>>>,
}

impl Live {
    async fn close(&self) {
        if let Some(mut service) = self.service.lock().await.take() {
            let _ = service.close_with_timeout(Duration::from_secs(3)).await;
        }
    }

    fn mask(&self, redactor: &Redactor) {
        for s in &self.secrets {
            redactor.add(s);
        }
    }
}

/// One configured server, started on demand. Callers that arrive while it
/// starts wait for that start instead of starting it again.
struct Slot {
    config: McpServer,
    live: tokio::sync::Mutex<Option<Arc<Live>>>,
}

/// The app's MCP servers. Cheap to clone; clones share the servers.
#[derive(Clone)]
pub struct McpHub {
    inner: Arc<Inner>,
}

struct Inner {
    slots: RwLock<HashMap<String, Arc<Slot>>>,
    secrets: Secrets,
    /// Folder local servers start in; the process's own when unset.
    cwd: Option<std::path::PathBuf>,
}

impl McpHub {
    /// No servers yet; see [`McpHub::set_servers`].
    pub fn new(secrets: Secrets) -> Self {
        Self {
            inner: Arc::new(Inner {
                slots: RwLock::default(),
                secrets,
                cwd: None,
            }),
        }
    }

    /// Starts local servers in `cwd`, so relative paths in their
    /// arguments resolve there.
    pub fn with_cwd(secrets: Secrets, cwd: impl Into<std::path::PathBuf>) -> Self {
        Self {
            inner: Arc::new(Inner {
                slots: RwLock::default(),
                secrets,
                cwd: Some(cwd.into()),
            }),
        }
    }

    /// This hub with `servers` configured; none is started yet.
    pub fn with_servers(self, servers: Vec<McpServer>) -> Self {
        {
            let mut slots = self.inner.slots.write().unwrap_or_else(|e| e.into_inner());
            for config in servers {
                slots.insert(
                    config.name.trim().to_string(),
                    Arc::new(Slot {
                        config,
                        live: tokio::sync::Mutex::new(None),
                    }),
                );
            }
        }
        self
    }

    /// Replaces the configured servers. Servers whose settings changed or
    /// that are gone are stopped; the rest keep running.
    pub async fn set_servers(&self, servers: Vec<McpServer>) {
        let stale: Vec<Arc<Slot>> = {
            let mut slots = self.inner.slots.write().unwrap_or_else(|e| e.into_inner());
            let mut next = HashMap::new();
            let mut stale = Vec::new();
            for config in servers {
                let name = config.name.trim().to_string();
                match slots.remove(&name) {
                    Some(slot) if slot.config == config => {
                        next.insert(name, slot);
                    }
                    old => {
                        stale.extend(old);
                        next.insert(
                            name,
                            Arc::new(Slot {
                                config,
                                live: tokio::sync::Mutex::new(None),
                            }),
                        );
                    }
                }
            }
            stale.extend(slots.drain().map(|(_, s)| s));
            *slots = next;
            stale
        };
        for slot in stale {
            stop(&slot).await;
        }
    }

    /// Whether `server` is running now.
    pub async fn is_running(&self, server: &str) -> bool {
        match self.slot(server) {
            Ok(slot) => slot.live.lock().await.is_some(),
            Err(_) => false,
        }
    }

    /// Stops every running server; for when the app quits.
    pub async fn shutdown(&self) {
        let slots: Vec<Arc<Slot>> = self
            .inner
            .slots
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        for slot in slots {
            stop(&slot).await;
        }
    }

    fn slot(&self, server: &str) -> Result<Arc<Slot>, String> {
        self.inner
            .slots
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(server.trim())
            .cloned()
            .ok_or_else(|| {
                format!("there's no MCP server named “{server}”; add it in Settings → MCP servers")
            })
    }

    /// The running server, starting it if it isn't.
    async fn live(&self, server: &str) -> Result<Arc<Live>, String> {
        let slot = self.slot(server)?;
        let mut live = slot.live.lock().await;
        if let Some(l) = live.as_ref()
            && !l.peer.is_transport_closed()
        {
            return Ok(l.clone());
        }
        let started = tokio::time::timeout(START_TIMEOUT, start(&slot.config, &self.inner))
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "“{}” didn't start within {}s",
                    slot.config.name,
                    START_TIMEOUT.as_secs()
                ))
            })?;
        let started = Arc::new(started);
        *live = Some(started.clone());
        Ok(started)
    }

    /// Forgets a server whose connection broke, so the next call restarts it.
    async fn drop_live(&self, server: &str, broken: &Arc<Live>) {
        if let Ok(slot) = self.slot(server) {
            let mut live = slot.live.lock().await;
            if live.as_ref().is_some_and(|l| Arc::ptr_eq(l, broken)) {
                *live = None;
            }
        }
        broken.close().await;
    }
}

async fn stop(slot: &Slot) {
    if let Some(live) = slot.live.lock().await.take() {
        live.close().await;
    }
}

/// `{{ secrets.* }}` rendered in `text`; the values used go to `found`.
fn render_secret(text: &str, secrets: &Secrets, found: &mut Vec<String>) -> Result<String, String> {
    if !text.contains("secrets") {
        return Ok(text.to_string());
    }
    let templates = SecretTemplates::new(secrets.clone(), Redactor::default());
    let out = templates.render(text, &json!({})).map_err(|e| e.0)?;
    for c in templates.used() {
        let resolved = secrets
            .resolve(&c.name, &Redactor::default())
            .map_err(|e| e.0)?;
        found.push(resolved.value);
    }
    Ok(out)
}

fn lifecycle() -> ClientLifecycleMode {
    // Servers on the 2026 protocol answer `server/discover`; older ones
    // refuse it and get the `initialize` handshake.
    ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::LATEST],
        legacy_version: None,
    }
}

async fn start(config: &McpServer, inner: &Inner) -> Result<Live, String> {
    let name = &config.name;
    let mut secrets = Vec::new();
    let service = match &config.transport {
        McpTransport::Stdio { command, args, env } => {
            let mut cmd = tokio::process::Command::new(command.trim());
            cmd.args(args).kill_on_drop(true);
            if let Some(dir) = &inner.cwd {
                cmd.current_dir(dir);
            }
            for (key, value) in env {
                cmd.env(key, render_secret(value, &inner.secrets, &mut secrets)?);
            }
            let (transport, stderr) = TokioChildProcess::builder(cmd)
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("couldn't start “{name}” ({command}): {e}"))?;
            let tail = Arc::new(Mutex::new(Vec::<String>::new()));
            if let Some(stderr) = stderr {
                let tail = tail.clone();
                tokio::spawn(async move {
                    let mut lines = BufReader::new(stderr).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let mut t = tail.lock().unwrap_or_else(|e| e.into_inner());
                        if t.len() == STDERR_LINES {
                            t.remove(0);
                        }
                        t.push(line);
                    }
                });
            }
            ().serve_with_lifecycle(transport, lifecycle())
                .await
                .map_err(|e| {
                    let said = tail.lock().unwrap_or_else(|e| e.into_inner()).join("\n");
                    let said = said.trim();
                    if said.is_empty() {
                        format!("“{name}” didn't start: {e}")
                    } else {
                        format!("“{name}” didn't start: {e}. It said: {said}")
                    }
                })?
        }
        McpTransport::Http { url, connection } => {
            let parsed = reqwest::Url::parse(url.trim())
                .map_err(|e| format!("“{name}”: {url} isn't a URL ({e})"))?;
            let host = parsed.host_str().unwrap_or_default().to_string();
            let mut headers = reqwest::header::HeaderMap::new();
            if let Some(conn) = connection.as_deref().filter(|c| !c.trim().is_empty()) {
                let redactor = Redactor::default();
                let resolved = inner
                    .secrets
                    .resolve(conn.trim(), &redactor)
                    .map_err(|e| e.0)?;
                if !resolved.connection.allows(&host) {
                    return Err(format!(
                        "the connection “{conn}” isn't allowed to send its secret to {host}; add the host to its allowlist in Settings → Connections"
                    ));
                }
                let (header, value) = flow_nodes::secrets::auth_header(
                    &resolved.connection,
                    &resolved.value,
                    &redactor,
                );
                let mut value = reqwest::header::HeaderValue::from_str(&value).map_err(|_| {
                    format!("the connection “{conn}” has a value that can't go in a header")
                })?;
                value.set_sensitive(true);
                let header = reqwest::header::HeaderName::from_bytes(header.as_bytes())
                    .map_err(|_| format!("the connection “{conn}” names a bad header"))?;
                headers.insert(header, value.clone());
                secrets.push(resolved.value);
                if let Ok(v) = value.to_str()
                    && let Some(encoded) = v.strip_prefix("Basic ")
                {
                    secrets.push(encoded.to_string());
                }
            }
            // Auth headers stay on the server's own host.
            let policy = reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.url().host_str() == Some(host.as_str()) && attempt.previous().len() < 5 {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            });
            let client = reqwest::Client::builder()
                .user_agent(concat!("minicoder/", env!("CARGO_PKG_VERSION")))
                .default_headers(headers)
                .redirect(policy)
                .build()
                .map_err(|e| e.to_string())?;
            let transport = StreamableHttpClientTransport::with_client(
                client,
                StreamableHttpClientTransportConfig::with_uri(url.trim()),
            );
            ().serve_with_lifecycle(transport, lifecycle())
                .await
                .map_err(|e| format!("couldn't connect to “{name}” at {url}: {e}"))?
        }
    };
    Ok(Live {
        peer: service.peer().clone(),
        service: tokio::sync::Mutex::new(Some(service)),
        secrets,
        tools: tokio::sync::Mutex::new(None),
    })
}

/// A tool's reply as a value: its structured content if it has some, else
/// its text (parsed when it's a JSON object or list).
fn reply_value(result: &Value) -> Value {
    if let Some(structured) = result.get("structuredContent").filter(|v| !v.is_null()) {
        return structured.clone();
    }
    let parts: Vec<String> = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| match block["type"].as_str()? {
            "text" => block["text"].as_str().map(str::to_string),
            "image" => Some(format!(
                "[image: {}]",
                block["mimeType"].as_str().unwrap_or("image")
            )),
            "audio" => Some("[audio]".into()),
            "resource" => block["resource"]["text"]
                .as_str()
                .map(str::to_string)
                .or_else(|| {
                    block["resource"]["uri"]
                        .as_str()
                        .map(|u| format!("[resource: {u}]"))
                }),
            "resource_link" => block["uri"].as_str().map(|u| format!("[link: {u}]")),
            _ => None,
        })
        .collect();
    let text = parts.join("\n");
    let t = text.trim_start();
    if t.starts_with('{') || t.starts_with('[') {
        if let Ok(v) = serde_json::from_str(&text) {
            return v;
        }
    }
    Value::String(text)
}

fn tool_info(tool: &rmcp::model::Tool) -> McpToolInfo {
    McpToolInfo {
        name: tool.name.to_string(),
        description: tool
            .description
            .as_deref()
            .or(tool.title.as_deref())
            .unwrap_or_default()
            .to_string(),
        input_schema: Value::Object((*tool.input_schema).clone()),
    }
}

#[async_trait]
impl McpServers for McpHub {
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .inner
            .slots
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        names.sort();
        names
    }

    async fn tools(&self, server: &str) -> Result<Vec<McpToolInfo>, String> {
        let live = self.live(server).await?;
        let mut cached = live.tools.lock().await;
        if let Some(tools) = cached.as_ref() {
            return Ok(tools.clone());
        }
        let listed = tokio::time::timeout(LIST_TIMEOUT, live.peer.list_all_tools()).await;
        let tools: Vec<McpToolInfo> = match listed {
            Ok(Ok(tools)) => tools.iter().map(tool_info).collect(),
            Ok(Err(e)) => {
                drop(cached);
                self.drop_live(server, &live).await;
                return Err(format!("“{server}” couldn't list its tools: {e}"));
            }
            Err(_) => return Err(format!("“{server}” didn't list its tools in time")),
        };
        *cached = Some(tools.clone());
        Ok(tools)
    }

    async fn call(
        &self,
        server: &str,
        tool: &str,
        arguments: Value,
        redactor: &Redactor,
    ) -> Result<Value, String> {
        let Value::Object(arguments) = arguments else {
            return Err("a tool's arguments must be a JSON object".into());
        };
        let mut retried = false;
        loop {
            let live = self.live(server).await?;
            live.mask(redactor);
            let params =
                CallToolRequestParams::new(tool.to_string()).with_arguments(arguments.clone());
            match live.peer.call_tool(params).await {
                Ok(result) => {
                    let result = serde_json::to_value(&result).map_err(|e| e.to_string())?;
                    let value = reply_value(&result);
                    if result["isError"].as_bool() == Some(true) {
                        let message = match value {
                            Value::String(s) if !s.trim().is_empty() => s,
                            Value::String(_) => format!("`{tool}` failed"),
                            other => other.to_string(),
                        };
                        return Err(message);
                    }
                    return Ok(value);
                }
                // The process died or the connection dropped: start it
                // again and retry once.
                Err(_) if live.peer.is_transport_closed() && !retried => {
                    retried = true;
                    self.drop_live(server, &live).await;
                }
                Err(e) => return Err(format!("“{server}” couldn't run `{tool}`: {e}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_become_values() {
        assert_eq!(
            reply_value(&json!({ "content": [{ "type": "text", "text": "Oslo" }] })),
            json!("Oslo")
        );
        assert_eq!(
            reply_value(&json!({
                "content": [{ "type": "text", "text": "x" }],
                "structuredContent": { "n": 1 }
            })),
            json!({ "n": 1 })
        );
        assert_eq!(
            reply_value(&json!({ "content": [{ "type": "text", "text": "[1, 2]" }] })),
            json!([1, 2])
        );
        assert_eq!(
            reply_value(&json!({ "content": [
                { "type": "text", "text": "see" },
                { "type": "image", "data": "..", "mimeType": "image/png" }
            ] })),
            json!("see\n[image: image/png]")
        );
    }
}
