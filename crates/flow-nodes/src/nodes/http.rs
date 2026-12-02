use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};

use super::{out, scope_with_input, text};
use crate::template;
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// Calls an HTTP API. The URL, header values and body are templates. The
/// output is `{ status, ok, headers, body }`, with a JSON body parsed.
pub struct Http;

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("minicoder/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("HTTP client")
    })
}

fn headers(config: &Value, scope: &Value) -> Result<HeaderMap, NodeError> {
    let mut map = HeaderMap::new();
    for pair in config["headers"].as_array().into_iter().flatten() {
        let key = pair["key"].as_str().unwrap_or("").trim();
        if key.is_empty() {
            continue;
        }
        let value = template::render(pair["value"].as_str().unwrap_or(""), scope)?;
        let name = HeaderName::try_from(key)
            .map_err(|_| NodeError(format!("invalid header name `{key}`")))?;
        let value = HeaderValue::try_from(value)
            .map_err(|_| NodeError(format!("invalid value for header `{key}`")))?;
        map.insert(name, value);
    }
    Ok(map)
}

#[async_trait]
impl NodeExecutor for Http {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let scope = scope_with_input(&ctx.scope, &inputs);
        let url = template::render(text(config, "url", ""), &scope)?;
        let url = url.trim();
        if url.is_empty() || url == "https://" {
            return Err(NodeError::new("set a URL first"));
        }
        let method = reqwest::Method::from_bytes(text(config, "method", "GET").as_bytes())
            .map_err(|_| NodeError::new("invalid HTTP method"))?;
        let timeout = config["timeoutSeconds"].as_f64().unwrap_or(30.0).max(0.1);
        let mut request = client()
            .request(method, url)
            .headers(headers(config, &scope)?)
            .timeout(Duration::from_secs_f64(timeout));
        let body = template::render(text(config, "body", ""), &scope)?;
        if !body.trim().is_empty() {
            let json_body = serde_json::from_str::<Value>(&body).is_ok();
            if json_body && !config_has_content_type(config) {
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

        let fail = config["failOnError"].as_bool().unwrap_or(true);
        if fail && (status.is_client_error() || status.is_server_error()) {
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

fn config_has_content_type(config: &Value) -> bool {
    config["headers"].as_array().into_iter().flatten().any(|p| {
        p["key"]
            .as_str()
            .is_some_and(|k| k.trim().eq_ignore_ascii_case("content-type"))
    })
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
        |_| Arc::new(Http),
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
        let ports = Http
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
        let err = Http
            .execute(Ports::new(), &json!({ "url": base }), &ctx)
            .await
            .unwrap_err();
        assert_eq!(err.0, "HTTP 404 Not Found: nope");

        let (base, _) = serve(NOT_FOUND).await;
        let ports = Http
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
}
