use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use flow_core::{Connection, ConnectionKind};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{out, scope_with_input};
use crate::secrets::{SecretTemplates, Secrets};
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// Calls an HTTP API. The URL, header values and body are templates, and
/// may use `{{ secrets.<connection> }}`. `auth` names a connection whose
/// value goes in the request's auth header. A request that carries any
/// connection's value may only go to (and follow redirects to) that
/// connection's allowed hosts. The output is `{ status, ok, headers, body }`,
/// with a JSON body parsed.
pub struct Http {
    secrets: Secrets,
}

impl Http {
    pub fn new(secrets: Secrets) -> Self {
        Self { secrets }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HttpConfig {
    pub method: String,
    pub url: String,
    pub headers: Vec<HeaderPair>,
    pub body: String,
    pub timeout_seconds: f64,
    pub retries: u32,
    pub fail_on_error: bool,
    /// The connection to authenticate with, by name; empty for none.
    pub auth: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct HeaderPair {
    pub key: String,
    pub value: String,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            method: "GET".into(),
            url: "https://".into(),
            headers: Vec::new(),
            body: String::new(),
            timeout_seconds: 30.0,
            retries: 0,
            fail_on_error: true,
            auth: String::new(),
        }
    }
}

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| builder().build().expect("HTTP client"))
}

pub(super) fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().user_agent(concat!("minicoder/", env!("CARGO_PKG_VERSION")))
}

/// A client for a request carrying connection values: it follows a
/// redirect only to a host every one of those connections allows.
fn guarded_client(connections: Vec<Connection>) -> Result<reqwest::Client, NodeError> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        let host = attempt.url().host_str().unwrap_or_default().to_string();
        if attempt.previous().len() >= 10 {
            attempt.error("too many redirects")
        } else if connections.iter().all(|c| c.allows(&host)) {
            attempt.follow()
        } else {
            attempt.error(format!(
                "redirected to `{host}`, which a connection used here doesn't allow"
            ))
        }
    });
    builder()
        .redirect(policy)
        .build()
        .map_err(|e| NodeError(format!("HTTP client: {e}")))
}

fn header(key: &str, value: &str) -> Result<(HeaderName, HeaderValue), NodeError> {
    let name =
        HeaderName::try_from(key).map_err(|_| NodeError(format!("invalid header name `{key}`")))?;
    let mut value = HeaderValue::try_from(value)
        .map_err(|_| NodeError(format!("invalid value for header `{key}`")))?;
    value.set_sensitive(true);
    Ok((name, value))
}

fn headers(
    pairs: &[HeaderPair],
    scope: &Value,
    templates: &SecretTemplates,
) -> Result<HeaderMap, NodeError> {
    let mut map = HeaderMap::new();
    for pair in pairs {
        let key = pair.key.trim();
        if key.is_empty() {
            continue;
        }
        let (name, value) = header(key, &templates.render(&pair.value, scope)?)?;
        map.insert(name, value);
    }
    Ok(map)
}

/// The header that carries `value` for this connection.
fn auth_header(
    connection: &Connection,
    value: &str,
    ctx: &NodeContext,
) -> Result<(HeaderName, HeaderValue), NodeError> {
    match connection.kind {
        ConnectionKind::Bearer => header(AUTHORIZATION.as_str(), &format!("Bearer {value}")),
        ConnectionKind::Basic => {
            let encoded = base64(value.as_bytes());
            ctx.redactor.add(&encoded);
            header(AUTHORIZATION.as_str(), &format!("Basic {encoded}"))
        }
        ConnectionKind::Header => {
            let name = connection.header.as_deref().unwrap_or_default();
            header(name, value)
        }
    }
}

pub(super) fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[async_trait]
impl NodeExecutor for Http {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let config: HttpConfig = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let templates = SecretTemplates::new(self.secrets.clone(), ctx.redactor.clone());
        let url = templates.render(&config.url, &scope)?;
        let url = url.trim();
        if url.is_empty() || url == "https://" {
            return Err(NodeError::new("set a URL first"));
        }
        let parsed = reqwest::Url::parse(url).map_err(|e| {
            // The URL may hold a secret; the error mustn't echo it.
            NodeError(format!("invalid URL: {e}"))
        })?;
        let method = reqwest::Method::from_bytes(config.method.as_bytes())
            .map_err(|_| NodeError::new("invalid HTTP method"))?;
        let mut headers = headers(&config.headers, &scope, &templates)?;
        let body = templates.render(&config.body, &scope)?;

        let mut connections = templates.used();
        let auth = config.auth.trim();
        if !auth.is_empty() {
            let resolved = self.secrets.resolve(auth, &ctx.redactor)?;
            let (name, value) = auth_header(&resolved.connection, &resolved.value, ctx)?;
            headers.insert(name, value);
            if !connections.iter().any(|c| c.id == resolved.connection.id) {
                connections.push(resolved.connection);
            }
        }
        let host = parsed.host_str().unwrap_or_default();
        if let Some(c) = connections.iter().find(|c| !c.allows(host)) {
            return Err(NodeError(format!(
                "connection `{}` may only be sent to {}, not `{host}`",
                c.name,
                c.host_allowlist.join(", ")
            )));
        }

        let client = if connections.is_empty() {
            client().clone()
        } else {
            guarded_client(connections)?
        };
        let has_content_type = headers.contains_key(CONTENT_TYPE);
        let timeout = config.timeout_seconds.max(0.1);
        let mut request = client
            .request(method, parsed)
            .headers(headers)
            .timeout(Duration::from_secs_f64(timeout));
        if !body.trim().is_empty() {
            let json_body = serde_json::from_str::<Value>(&body).is_ok();
            if json_body && !has_content_type {
                request = request.header(CONTENT_TYPE, "application/json");
            }
            request = request.body(body);
        }

        let response = request.send().await.map_err(|e| {
            let e = e.without_url();
            NodeError(format!("request failed: {e}"))
        })?;
        let status = response.status();
        let mut response_headers = Map::new();
        for (name, value) in response.headers() {
            if let Ok(v) = value.to_str() {
                response_headers.insert(name.as_str().into(), json!(v));
            }
        }
        let is_json = response_headers
            .get("content-type")
            .and_then(Value::as_str)
            .is_some_and(|ct| ct.contains("json"));
        let text = response
            .text()
            .await
            .map_err(|e| NodeError(format!("reading the response failed: {e}")))?;
        let body = if is_json {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        } else {
            Value::String(text)
        };

        if config.fail_on_error && (status.is_client_error() || status.is_server_error()) {
            let detail = match &body {
                Value::String(s) => s.chars().take(200).collect(),
                other => other.to_string().chars().take(200).collect::<String>(),
            };
            return Err(NodeError(format!("HTTP {status}: {detail}")));
        }
        Ok(out(
            "out",
            json!({
                "status": status.as_u16(),
                "ok": status.is_success(),
                "headers": response_headers,
                "body": body,
            }),
        ))
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![Builtin::runs(
        cfg(
            io(
                def(
                    "data.http",
                    "HTTP request",
                    Data,
                    "Call any HTTP API",
                    "globe",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Response", Object)],
            ),
            vec![
                (
                    "method",
                    choice("Method", &["GET", "POST", "PUT", "PATCH", "DELETE"], "GET"),
                ),
                ("url", text("URL", "https://", Some("template"))),
                (
                    "auth",
                    about(
                        placeholder(text("Auth", "", Some("connection")), "None"),
                        "A connection from Settings → Connections. Its value is sent in the auth header, only to its allowed hosts.",
                    ),
                ),
                ("headers", key_values("Headers")),
                ("body", text("Body", "", Some("code"))),
                ("timeoutSeconds", integer("Timeout (s)", 1, 600, 30)),
                ("retries", integer("Retries", 0, 10, 0)),
                (
                    "failOnError",
                    about(
                        boolean("Fail on HTTP error", true),
                        "Treat 4xx and 5xx responses as a failed step.",
                    ),
                ),
            ],
        )
        .summary("url"),
        |deps| Arc::new(Http::new(deps.secrets.clone())),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A one-shot local server that records the request and answers with
    /// `response`.
    async fn serve(response: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            socket.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn sends_templated_requests_and_parses_json() {
        let (base, server) = serve(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 17\r\nconnection: close\r\n\r\n{\"stars\": [1, 2]}",
        )
        .await;
        let config = json!({
            "method": "POST",
            "url": format!("{base}/repos/{{{{ input.repo }}}}"),
            "headers": [{ "key": "X-Token", "value": "t-{{ input.repo }}" }],
            "body": "{\"q\": \"{{ input.repo }}\"}",
            "timeoutSeconds": 5,
        });
        let ctx = NodeContext::detached(json!({}));
        let ports = Http::new(Secrets::none())
            .execute(out("in", json!({ "repo": "flow" })), &config, &ctx)
            .await
            .unwrap();
        assert_eq!(ports["out"]["status"], json!(200));
        assert_eq!(ports["out"]["body"], json!({ "stars": [1, 2] }));
        let request = server.await.unwrap().to_ascii_lowercase();
        assert!(
            request.starts_with("post /repos/flow http/1.1"),
            "{request}"
        );
        assert!(request.contains("x-token: t-flow"));
        assert!(request.contains("content-type: application/json"));
        assert!(request.ends_with("{\"q\": \"flow\"}"));
    }

    #[tokio::test]
    async fn http_errors_fail_unless_disabled() {
        const NOT_FOUND: &str =
            "HTTP/1.1 404 Not Found\r\ncontent-length: 4\r\nconnection: close\r\n\r\nnope";
        let ctx = NodeContext::detached(json!({}));
        let (base, _) = serve(NOT_FOUND).await;
        let err = Http::new(Secrets::none())
            .execute(Ports::new(), &json!({ "url": base }), &ctx)
            .await
            .unwrap_err();
        assert_eq!(err.0, "HTTP 404 Not Found: nope");

        let (base, _) = serve(NOT_FOUND).await;
        let ports = Http::new(Secrets::none())
            .execute(
                Ports::new(),
                &json!({ "url": base, "failOnError": false }),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(ports["out"]["status"], json!(404));
        assert_eq!(ports["out"]["body"], json!("nope"));
    }

    fn local_secrets(kind: ConnectionKind, header: Option<&str>, hosts: &[&str]) -> Secrets {
        use std::sync::Arc;
        Secrets::new(
            Arc::new(vec![Connection {
                id: "c-local".into(),
                name: "local".into(),
                kind,
                header: header.map(Into::into),
                host_allowlist: hosts.iter().map(|h| h.to_string()).collect(),
            }]),
            Arc::new(flow_ai::MemoryKeys::default().with_secret("c-local", "user:hunter22")),
        )
    }

    const OK: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";

    #[tokio::test]
    async fn auth_connections_set_their_header() {
        let ctx = NodeContext::detached(json!({}));
        for (kind, header, expected) in [
            (
                ConnectionKind::Bearer,
                None,
                "authorization: bearer user:hunter22",
            ),
            (
                ConnectionKind::Basic,
                None,
                "authorization: basic dxnlcjpodw50zxiymg==",
            ),
            (
                ConnectionKind::Header,
                Some("X-Api-Key"),
                "x-api-key: user:hunter22",
            ),
        ] {
            let (base, server) = serve(OK).await;
            let http = Http::new(local_secrets(kind, header, &["127.0.0.1"]));
            http.execute(Ports::new(), &json!({ "url": base, "auth": "local" }), &ctx)
                .await
                .unwrap();
            let request = server.await.unwrap().to_ascii_lowercase();
            assert!(request.contains(expected), "{request}");
        }
        // Both forms of the basic secret are now masked.
        assert_eq!(
            ctx.redactor.mask("user:hunter22 dXNlcjpodW50ZXIyMg=="),
            format!("{0} {0}", crate::secrets::MASK)
        );
    }

    #[tokio::test]
    async fn template_secrets_resolve_inside_the_executor() {
        let (base, server) = serve(OK).await;
        let http = Http::new(local_secrets(ConnectionKind::Bearer, None, &["127.0.0.1"]));
        let config = json!({
            "url": format!("{base}/?key={{{{ secrets.local }}}}"),
            "headers": [{ "key": "X-Key", "value": "{{ secrets.local }}" }],
        });
        let ctx = NodeContext::detached(json!({}));
        http.execute(Ports::new(), &config, &ctx).await.unwrap();
        let request = server.await.unwrap();
        assert!(request.starts_with("GET /?key=user:hunter22 "), "{request}");
        assert!(request.contains("x-key: user:hunter22"), "{request}");
        assert!(!ctx.redactor.is_empty());
    }

    #[tokio::test]
    async fn connections_only_go_to_allowed_hosts() {
        let ctx = NodeContext::detached(json!({}));
        let http = Http::new(local_secrets(
            ConnectionKind::Bearer,
            None,
            &["api.example.com"],
        ));
        let err = http
            .execute(
                Ports::new(),
                &json!({ "url": "http://127.0.0.1:9/", "auth": "local" }),
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(
            err.0,
            "connection `local` may only be sent to api.example.com, not `127.0.0.1`"
        );
        // A secret in a template counts too.
        let err = http
            .execute(
                Ports::new(),
                &json!({ "url": "http://127.0.0.1:9/?k={{ secrets.local }}" }),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(err.0.starts_with("connection `local` may only"), "{err}");
        // Unknown connections fail before anything is sent.
        let err = Http::new(Secrets::none())
            .execute(
                Ports::new(),
                &json!({ "url": "http://127.0.0.1:9/", "auth": "nope" }),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(err.0.contains("no connection named `nope`"), "{err}");
    }

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"user:hunter22"), "dXNlcjpodW50ZXIyMg==");
    }
}
