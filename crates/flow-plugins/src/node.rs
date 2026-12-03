//! A plugin's node type as an executor, and `http-fetch`.

use std::time::Duration;

use async_trait::async_trait;
use flow_nodes::{FsPolicy, NodeContext, NodeError, NodeExecutor, Ports, Redactor, Secrets};
use serde_json::Value;

use crate::Limits;
use crate::host::{HostState, Plugin, RunAccess, wit};

/// Runs one of a plugin's node types.
pub(crate) struct PluginNode {
    pub plugin: Plugin,
    /// The kind as the plugin knows it, without `plugin.<id>.`.
    pub kind: String,
    /// The app's output ports for this kind.
    pub outputs: Vec<String>,
    pub secrets: Secrets,
    pub fs: FsPolicy,
}

#[async_trait]
impl NodeExecutor for PluginNode {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let plugin = self.plugin.clone();
        let limits = plugin.limits();
        let kind = self.kind.clone();
        let config = config.to_string();
        let inputs: Vec<wit::PortValue> = inputs
            .into_iter()
            .map(|(port, value)| wit::PortValue {
                port,
                value: value.to_string(),
            })
            .collect();
        let state = HostState::running(
            limits,
            RunAccess {
                secrets: self.secrets.clone(),
                fs: self.fs.clone(),
                ctx: ctx.clone(),
                runtime: tokio::runtime::Handle::current(),
            },
        );
        // Stops the plugin when the run is cancelled, or when the engine
        // drops this future (the node's timeout).
        let stop = ctx.cancel.child_token();
        let _guard = stop.clone().drop_guard();
        let task = tokio::task::spawn_blocking(move || {
            plugin.call(state, stop, |p, store| {
                p.call_execute(store, &kind, &config, &inputs)
            })
        });
        let reply = task
            .await
            .map_err(|e| NodeError(format!("the plugin failed: {e}")))?
            .map_err(NodeError)?
            .map_err(NodeError)?;
        let mut size = 0;
        let mut ports = Ports::new();
        for pv in reply {
            if !self.outputs.contains(&pv.port) {
                return Err(NodeError(format!(
                    "the plugin sent a value to `{}`, which isn't one of this node's outputs",
                    pv.port
                )));
            }
            size += pv.value.len();
            if size > limits.output {
                return Err(NodeError(format!(
                    "the plugin's outputs are larger than {} MiB",
                    limits.output >> 20
                )));
            }
            let value = serde_json::from_str(&pv.value).map_err(|e| {
                NodeError(format!(
                    "the plugin sent `{}` a value that isn't JSON: {e}",
                    pv.port
                ))
            })?;
            ports.insert(pv.port, value);
        }
        Ok(ports)
    }
}

/// `http-fetch`: the request goes through `request.connection`, whose
/// value the host adds and masks in the reply.
pub(crate) async fn fetch(
    secrets: &Secrets,
    redactor: &Redactor,
    request: wit::HttpRequest,
    remaining: Duration,
    limits: Limits,
) -> Result<wit::HttpResponse, String> {
    let name = request.connection.trim();
    if name.is_empty() {
        return Err("choose a connection: plugins reach the network only through one".into());
    }
    let resolved = secrets.resolve(name, redactor).map_err(|e| e.0)?;
    let connection = resolved.connection;
    let url = reqwest::Url::parse(request.url.trim()).map_err(|e| format!("invalid URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https URLs".into());
    }
    let host = url.host_str().unwrap_or_default();
    if !connection.allows(host) {
        return Err(format!(
            "connection `{}` may only be sent to {}, not `{host}`",
            connection.name,
            connection.host_allowlist.join(", ")
        ));
    }
    let method = reqwest::Method::from_bytes(request.method.trim().to_uppercase().as_bytes())
        .map_err(|_| format!("invalid HTTP method `{}`", request.method))?;
    if request.body.len() > limits.http_body {
        return Err(format!(
            "the request body is larger than {} MiB",
            limits.http_body >> 20
        ));
    }
    let client = flow_nodes::nodes::guarded_client(vec![connection.clone()]).map_err(|e| e.0)?;
    let mut builder = client.request(method, url);
    for (key, value) in &request.headers {
        builder = builder.header(key.as_str(), value.as_str());
    }
    let (auth_name, auth_value) =
        flow_nodes::secrets::auth_header(&connection, &resolved.value, redactor);
    let mut auth = reqwest::header::HeaderValue::try_from(auth_value)
        .map_err(|_| "the connection's value can't go in a header".to_string())?;
    auth.set_sensitive(true);
    // Set last, so the guest can't replace it.
    builder = builder.header(auth_name.as_str(), auth);
    if !request.body.is_empty() {
        builder = builder.body(request.body);
    }
    let timeout = remaining.min(Duration::from_secs(60));
    if timeout.is_zero() {
        return Err("out of time".into());
    }
    let mut response = builder
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| format!("request failed: {}", without_url(e)))?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(k, v)| {
            let v = String::from_utf8_lossy(v.as_bytes());
            (k.as_str().to_string(), redactor.mask(&v))
        })
        .collect();
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("reading the reply: {}", without_url(e)))?
    {
        if body.len() + chunk.len() > limits.http_body {
            return Err(format!(
                "the reply is larger than {} MiB",
                limits.http_body >> 20
            ));
        }
        body.extend_from_slice(&chunk);
    }
    let body = redactor.mask(&String::from_utf8_lossy(&body));
    Ok(wit::HttpResponse {
        status,
        headers,
        body,
    })
}

/// A request error without its URL, which may carry a secret.
fn without_url(e: reqwest::Error) -> String {
    e.without_url().to_string()
}
