//! Fetch page: a URL in, the page's readable text out, within size and
//! time limits. Safe to hand an agent: it only reads public http(s) pages.

use std::net::IpAddr;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{out, scope_with_input};
use crate::template;
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// How much `data.fetch_page` may download, and for how long.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FetchLimits {
    /// Bytes read from the response; the rest is cut off.
    pub max_bytes: usize,
    pub timeout: Duration,
    /// Whether `localhost` and private addresses may be fetched. Off in
    /// the app, so an agent can't be talked into probing the local
    /// network; tests turn it on to fetch from a local server.
    pub allow_private: bool,
}

impl Default for FetchLimits {
    fn default() -> Self {
        Self {
            max_bytes: 2 * 1024 * 1024,
            timeout: Duration::from_secs(20),
            allow_private: false,
        }
    }
}

pub struct FetchPage(pub FetchLimits);

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FetchPageConfig {
    /// A template.
    pub url: String,
    /// The text is cut to this many characters.
    pub max_chars: u64,
}

impl Default for FetchPageConfig {
    fn default() -> Self {
        Self {
            url: "{{ input }}".into(),
            max_chars: 20_000,
        }
    }
}

/// Whether `host` (a name or an IP literal) is this machine or a private
/// network. Names are checked as written; one that resolves to a private
/// address isn't caught here.
fn is_private(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.octets()[0] == 100 && (ip.octets()[1] & 0xc0) == 64
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_private(&v4.to_string()))
        }
        Err(_) => false,
    }
}

/// The page's `<title>`, if it has one.
fn title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = start + lower[start..].find('>')? + 1;
    let close = open_end + lower[open_end..].find("</title")?;
    let t = html[open_end..close]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!t.is_empty()).then_some(t)
}

#[async_trait]
impl NodeExecutor for FetchPage {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: FetchPageConfig = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let raw = template::render(&cfg.url, &scope)?;
        let raw = raw.trim();
        let url = reqwest::Url::parse(raw)
            .map_err(|e| NodeError(format!("“{raw}” isn't a URL ({e})")))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(NodeError(format!(
                "only http and https pages can be fetched, not {}:",
                url.scheme()
            )));
        }
        let limits = self.0;
        let guard = move |u: &reqwest::Url| -> Result<(), String> {
            let host = u.host_str().unwrap_or_default();
            if !limits.allow_private && is_private(host) {
                return Err(format!(
                    "{host} is this computer or a private network; Fetch page reads public pages only"
                ));
            }
            Ok(())
        };
        guard(&url).map_err(NodeError)?;
        let client = super::http::builder()
            .timeout(limits.timeout)
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 5 {
                    return attempt.error("too many redirects");
                }
                match guard(attempt.url()) {
                    Ok(()) => attempt.follow(),
                    Err(e) => attempt.error(e),
                }
            }))
            .build()
            .map_err(|e| NodeError(e.to_string()))?;
        let mut response = client
            .get(url.clone())
            .header(
                reqwest::header::ACCEPT,
                "text/html, text/plain;q=0.9, */*;q=0.5",
            )
            .send()
            .await
            .map_err(|e| NodeError(format!("couldn't fetch {url}: {}", error_chain(&e))))?;
        let status = response.status();
        let final_url = response.url().to_string();
        if !status.is_success() {
            return Err(NodeError(format!("{final_url} answered {status}")));
        }
        let kind = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let textual = kind.is_empty()
            || kind.starts_with("text/")
            || kind.contains("json")
            || kind.contains("xml");
        if !textual {
            return Err(NodeError(format!(
                "{final_url} is {kind}, not a page; use an HTTP node, or Read file and Parse for documents"
            )));
        }
        let mut body = Vec::new();
        let mut cut = false;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| NodeError(format!("couldn't read {final_url}: {e}")))?
        {
            let room = limits.max_bytes.saturating_sub(body.len());
            if chunk.len() > room {
                body.extend_from_slice(&chunk[..room]);
                cut = true;
                break;
            }
            body.extend_from_slice(&chunk);
        }
        let html = kind.is_empty() || kind.contains("html");
        let raw_text = String::from_utf8_lossy(&body);
        let page_title = if html { title(&raw_text) } else { None };
        let mut text = if html {
            super::parse::html_text(&body).map_err(NodeError)?
        } else {
            raw_text.into_owned()
        };
        let max = cfg.max_chars.clamp(100, 1_000_000) as usize;
        if text.chars().count() > max {
            text = text.chars().take(max).collect();
            cut = true;
        }
        if cut {
            ctx.log("the page was longer than the limit; its text is cut short");
        }
        Ok(out(
            "out",
            json!({ "url": final_url, "title": page_title, "text": text, "truncated": cut }),
        ))
    }

    fn policy(&self, config: &Value) -> crate::RunPolicy {
        let mut policy = crate::RunPolicy::from_config(config);
        if config["timeoutSeconds"].is_null() {
            policy.timeout = Some(self.0.timeout + Duration::from_secs(5));
        }
        policy
    }
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        text.push_str(&format!(": {s}"));
        source = s.source();
    }
    text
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
                    "data.fetch_page",
                    "Fetch page",
                    Data,
                    "Read a web page as text",
                    "newspaper",
                ),
                vec![port("in", "URL", Any)],
                vec![port("out", "Page", Object)],
            ),
            vec![
                (
                    "url",
                    about(
                        text("URL", "{{ input }}", Some("template")),
                        "A public http(s) page. Outputs { url, title, text, truncated }.",
                    ),
                ),
                (
                    "maxChars",
                    about(
                        integer("Max characters", 100, 1_000_000, 20_000),
                        "Longer text is cut, so a big page doesn't flood an agent.",
                    ),
                ),
            ],
        )
        .summary("url"),
        |deps| Arc::new(FetchPage(deps.fetch)),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Answers every request with `body` as `kind`, and returns its URL.
    async fn serve(kind: &'static str, body: String) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(body.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}/page")
    }

    fn local() -> FetchPage {
        FetchPage(FetchLimits {
            allow_private: true,
            ..FetchLimits::default()
        })
    }

    #[tokio::test]
    async fn fetch_page_returns_readable_text_and_its_title() {
        let url = serve(
            "text/html; charset=utf-8",
            "<html><head><title>Field  notes</title><style>p{}</style></head><body><h1>Hello</h1><p>Plain words.</p><script>x()</script></body></html>".into(),
        )
        .await;
        let ctx = NodeContext::detached(json!({}));
        let got = local()
            .execute(out("in", json!(url.clone())), &json!({}), &ctx)
            .await
            .unwrap();
        let page = &got["out"];
        assert_eq!(page["title"], "Field notes");
        assert_eq!(page["url"], json!(url));
        let text = page["text"].as_str().unwrap();
        assert!(
            text.contains("Hello") && text.contains("Plain words."),
            "{text}"
        );
        assert!(!text.contains("x()"), "{text}");
        assert_eq!(page["truncated"], false);
    }

    #[tokio::test]
    async fn fetch_page_cuts_long_pages_and_refuses_what_it_shouldnt_read() {
        let url = serve("text/plain", "word ".repeat(1000)).await;
        let ctx = NodeContext::detached(json!({}));
        let got = local()
            .execute(out("in", json!(url)), &json!({ "maxChars": 100 }), &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"]["text"].as_str().unwrap().chars().count(), 100);
        assert_eq!(got["out"]["truncated"], true);

        let tight = FetchPage(FetchLimits {
            max_bytes: 50,
            allow_private: true,
            ..FetchLimits::default()
        });
        let url = serve("text/plain", "x".repeat(500)).await;
        let got = tight
            .execute(out("in", json!(url)), &json!({}), &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"]["text"].as_str().unwrap().len(), 50);

        let png = serve("image/png", "PNG".into()).await;
        let err = local()
            .execute(out("in", json!(png)), &json!({}), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("is image/png, not a page"), "{err}");

        let safe = FetchPage(FetchLimits::default());
        for url in [
            "http://127.0.0.1:9/",
            "http://localhost/",
            "http://192.168.1.10/",
            "http://[::1]/",
            "http://10.0.0.1/",
        ] {
            let err = safe
                .execute(out("in", json!(url)), &json!({}), &ctx)
                .await
                .unwrap_err();
            assert!(err.0.contains("private network"), "{url}: {err}");
        }
        let err = safe
            .execute(out("in", json!("file:///etc/passwd")), &json!({}), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("only http and https"), "{err}");
        assert!(!is_private("example.com"));
        assert!(!is_private("8.8.8.8"));
    }
}
