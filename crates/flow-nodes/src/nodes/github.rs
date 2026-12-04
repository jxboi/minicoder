//! **List GitHub issues** (docs/GITHUB-ISSUES-DIGEST-PLAN.md, Phase 1).
//!
//! Reads one repository's open issues with a connection from Settings →
//! Connections. The repository and connection are fixed in the node's
//! config, never templates: the request is derived from them alone, so
//! nothing a run receives (a webhook body, a manual input) can point the
//! read at another repository. Pages are requested by number from the
//! configured repository, not by following the URLs a response names.
//!
//! The output says whether the fetch is complete. A page that fails ends
//! the fetch: what came before it is kept, `complete` is `false` and
//! `error` says why, so a digest can still show what it got.

use std::time::Duration;

use async_trait::async_trait;
use flow_core::Connection;
use reqwest::header::{ACCEPT, HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};

use super::out;
use crate::secrets::Secrets;
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// The node kind.
pub const KIND: &str = "data.github_issues";

/// The GitHub REST API.
pub const GITHUB_API: &str = "https://api.github.com";

/// The API this machine reads GitHub from: `MINICODER_GITHUB_API` if set
/// (a local stand-in for demos and tests), else [`GITHUB_API`]. A
/// connection's allowed hosts still decide whether its token may go there.
pub fn api_from_env() -> String {
    std::env::var("MINICODER_GITHUB_API")
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| GITHUB_API.into())
}

/// The host of an API base URL.
pub fn api_host(api: &str) -> String {
    reqwest::Url::parse(api)
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_default()
}

/// Issues asked for per page (GitHub's most).
pub const PER_PAGE: usize = 100;

/// Pages read at most (10 000 issues); past that the fetch is incomplete.
pub const MAX_PAGES: usize = 100;

const PAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Lists a repository's open issues (pull requests left out).
pub struct GithubIssues {
    secrets: Secrets,
    /// The API's base URL: [`GITHUB_API`], or a local stand-in in tests.
    api: String,
}

impl GithubIssues {
    pub fn new(secrets: Secrets, api: impl Into<String>) -> Self {
        Self {
            secrets,
            api: api.into().trim_end_matches('/').to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GithubIssuesConfig {
    /// The connection to read with, by name.
    pub connection: String,
    /// `owner/name`.
    pub repository: String,
}

impl Default for GithubIssuesConfig {
    fn default() -> Self {
        Self {
            connection: "github".into(),
            repository: String::new(),
        }
    }
}

/// `owner/name`, checked: letters, digits, `-`, `_` and `.` only, so it
/// can't carry a template, a path or a query.
pub fn parse_repository(repository: &str) -> Result<(String, String), String> {
    let repository = repository.trim();
    if repository.is_empty() {
        return Err("choose a repository (owner/name)".into());
    }
    if repository.contains("{{") {
        return Err(
            "the repository is fixed when the routine is published; it can't be a template".into(),
        );
    }
    let ok = |part: &str, dots: bool| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || (dots && c == '.'))
    };
    match repository.split_once('/') {
        Some((owner, name)) if ok(owner, false) && ok(name, true) => {
            Ok((owner.to_string(), name.to_string()))
        }
        _ => Err(format!(
            "`{repository}` isn't a repository; write it as owner/name"
        )),
    }
}

/// What a config binds a run to, checked: the connection's name and the
/// repository. Shared with publishing, which shows the same.
pub fn binding(config: &Value) -> Result<(String, String), String> {
    let config: GithubIssuesConfig =
        serde_json::from_value(config.clone()).map_err(|e| e.to_string())?;
    let connection = config.connection.trim();
    if connection.is_empty() {
        return Err("choose the connection to read GitHub with".into());
    }
    if connection.contains("{{") {
        return Err("the connection is fixed when the routine is published".into());
    }
    let (owner, name) = parse_repository(&config.repository)?;
    Ok((connection.to_string(), format!("{owner}/{name}")))
}

/// One issue, as the node reports it.
fn issue(item: &Value) -> Value {
    let labels: Vec<Value> = item["labels"]
        .as_array()
        .map(|ls| {
            ls.iter()
                .filter_map(|l| l["name"].as_str().or_else(|| l.as_str()))
                .map(|n| Value::String(n.to_string()))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "id": item["id"],
        "number": item["number"],
        "title": item["title"],
        "state": item["state"],
        "labels": labels,
        "url": item["html_url"],
    })
}

/// Whether a `Link` header names a next page.
fn has_next(headers: &HeaderMap) -> bool {
    headers
        .get_all("link")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|part| part.contains("rel=\"next\""))
}

/// The list as Markdown, for a Display node.
pub fn markdown(repository: &str, issues: &[Value], complete: bool, error: Option<&str>) -> String {
    let mut text = String::new();
    if !complete {
        text.push_str(&format!(
            "> **Incomplete fetch.** {}\n\n",
            error.unwrap_or("The fetch stopped early.")
        ));
    }
    let n = issues.len();
    text.push_str(&format!(
        "**{n} open issue{}** in [{repository}](https://github.com/{repository}){}\n",
        if n == 1 { "" } else { "s" },
        if complete { "" } else { " (so far)" },
    ));
    if !issues.is_empty() {
        text.push('\n');
    }
    for i in issues {
        let labels: Vec<String> = i["labels"]
            .as_array()
            .map(|ls| {
                ls.iter()
                    .filter_map(Value::as_str)
                    .map(|l| format!("`{l}`"))
                    .collect()
            })
            .unwrap_or_default();
        let title = i["title"]
            .as_str()
            .unwrap_or_default()
            .replace('\n', " ")
            .replace(['[', ']'], "");
        text.push_str(&format!(
            "- [#{}]({}) {}{}\n",
            i["number"],
            i["url"].as_str().unwrap_or_default(),
            title.trim(),
            if labels.is_empty() {
                String::new()
            } else {
                format!(" · {}", labels.join(" "))
            }
        ));
    }
    text
}

struct Fetched {
    issues: Vec<Value>,
    pages: usize,
    error: Option<String>,
}

impl GithubIssues {
    async fn fetch(
        &self,
        connection: &Connection,
        auth: (HeaderName, HeaderValue),
        owner: &str,
        name: &str,
    ) -> Result<Fetched, NodeError> {
        let client = super::guarded_client(vec![connection.clone()])?;
        let mut fetched = Fetched {
            issues: Vec::new(),
            pages: 0,
            error: None,
        };
        for page in 1..=MAX_PAGES {
            let url = format!(
                "{}/repos/{owner}/{name}/issues?state=open&per_page={PER_PAGE}&page={page}",
                self.api
            );
            let response = client
                .get(&url)
                .header(ACCEPT, "application/vnd.github+json")
                .header("x-github-api-version", "2022-11-28")
                .header(auth.0.clone(), auth.1.clone())
                .timeout(PAGE_TIMEOUT)
                .send()
                .await;
            let response = match response {
                Ok(r) => r,
                Err(e) => {
                    fetched.error = Some(format!(
                        "Page {page} failed: {}",
                        e.without_url().to_string().trim()
                    ));
                    return Ok(fetched);
                }
            };
            let status = response.status();
            let next = has_next(response.headers());
            let text = match response.text().await {
                Ok(t) => t,
                Err(e) => {
                    fetched.error = Some(format!(
                        "Page {page} failed while reading: {}",
                        e.without_url()
                    ));
                    return Ok(fetched);
                }
            };
            if !status.is_success() {
                let message = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v["message"].as_str().map(String::from))
                    .unwrap_or_else(|| text.chars().take(160).collect());
                let hint = match status.as_u16() {
                    401 => " (the connection's token was refused)",
                    403 | 429 => " (rate-limited, or the token can't read this repository)",
                    404 => " (no such repository, or the connection can't read it)",
                    _ => "",
                };
                fetched.error = Some(format!(
                    "Page {page} failed: GitHub answered {status}{hint}{}",
                    if message.trim().is_empty() {
                        String::new()
                    } else {
                        format!(": {}", message.trim())
                    }
                ));
                return Ok(fetched);
            }
            let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&text) else {
                fetched.error = Some(format!("Page {page} failed: GitHub's answer wasn't a list"));
                return Ok(fetched);
            };
            fetched.pages = page;
            fetched.issues.extend(
                items
                    .iter()
                    .filter(|i| i.get("pull_request").is_none())
                    .map(issue),
            );
            if !next {
                return Ok(fetched);
            }
        }
        fetched.error = Some(format!(
            "Stopped after {MAX_PAGES} pages ({} issues); the repository has more",
            fetched.issues.len()
        ));
        Ok(fetched)
    }
}

#[async_trait]
impl NodeExecutor for GithubIssues {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        // The input is never read: the request comes from the config alone.
        let (connection, repository) = binding(config).map_err(NodeError)?;
        let (owner, name) = parse_repository(&repository).map_err(NodeError)?;
        let resolved = self.secrets.resolve(&connection, &ctx.redactor)?;
        let host = api_host(&self.api);
        if !resolved.connection.allows(&host) {
            return Err(NodeError(format!(
                "connection `{connection}` may only be sent to {}, not `{host}`",
                resolved.connection.host_allowlist.join(", ")
            )));
        }
        let (header, value) =
            crate::secrets::auth_header(&resolved.connection, &resolved.value, &ctx.redactor);
        let header_name = HeaderName::try_from(header.as_str())
            .map_err(|_| NodeError(format!("invalid header name `{header}`")))?;
        let mut header_value = HeaderValue::try_from(value.as_str())
            .map_err(|_| NodeError(format!("invalid value for header `{header}`")))?;
        header_value.set_sensitive(true);

        let fetched = self
            .fetch(
                &resolved.connection,
                (header_name, header_value),
                &owner,
                &name,
            )
            .await?;
        let complete = fetched.error.is_none();
        let markdown = markdown(
            &repository,
            &fetched.issues,
            complete,
            fetched.error.as_deref(),
        );
        Ok(out(
            "out",
            json!({
                "repository": repository,
                "complete": complete,
                "error": fetched.error,
                "count": fetched.issues.len(),
                "pages": fetched.pages,
                "issues": fetched.issues,
                "markdown": markdown,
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
                    KIND,
                    "List GitHub issues",
                    Data,
                    "Read a repository's open issues",
                    "circle-dot",
                ),
                vec![port("in", "Start", Any)],
                vec![port("out", "Issues", Object)],
            ),
            vec![
                (
                    "connection",
                    about(
                        placeholder(text("Connection", "github", Some("connection")), "Choose"),
                        "A connection from Settings → Connections that may be sent to api.github.com. Read access only: this node never writes.",
                    ),
                ),
                (
                    "repository",
                    about(
                        placeholder(text("Repository", "", None), "owner/name"),
                        "Fixed when the routine is published: nothing a run receives can change which repository is read.",
                    ),
                ),
            ],
        )
        .summary("repository"),
        |deps| Arc::new(GithubIssues::new(deps.secrets.clone(), deps.github_api.clone())),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_core::ConnectionKind;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn repositories_are_plain_owner_and_name() {
        assert_eq!(
            parse_repository(" octo/hello.world ").unwrap(),
            ("octo".into(), "hello.world".into())
        );
        for bad in [
            "",
            "octo",
            "octo/",
            "/x",
            "a/b/c",
            "{{ input.repo }}",
            "octo/{{ input.repo }}",
            "octo/x?y=1",
            "octo/..",
            "oc.to/x",
            "octo/x#y",
        ] {
            assert!(parse_repository(bad).is_err(), "{bad}");
        }
        assert!(binding(&json!({ "connection": "", "repository": "a/b" })).is_err());
        assert_eq!(
            binding(&json!({ "connection": "github", "repository": "a/b" })).unwrap(),
            ("github".into(), "a/b".into())
        );
    }

    /// A local stand-in for GitHub: answers each request with the next of
    /// `pages` (status, Link-next?, body) and records the request lines.
    async fn fake(pages: Vec<(u16, bool, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            for (status, next, body) in pages {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = vec![0; 8192];
                let n = socket.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                log.lock().unwrap().push(request);
                let link = if next {
                    "link: <https://api.github.com/repositories/1/issues?page=9>; rel=\"next\"\r\n"
                } else {
                    ""
                };
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{link}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        (base, seen)
    }

    fn secrets() -> Secrets {
        Secrets::new(
            Arc::new(vec![Connection {
                id: "c-gh".into(),
                name: "github".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["127.0.0.1".into()],
            }]),
            Arc::new(flow_ai::MemoryKeys::default().with_secret("c-gh", "ghp_secret")),
        )
    }

    fn page(numbers: &[u64]) -> String {
        let items: Vec<Value> = numbers
            .iter()
            .map(|n| {
                let mut item = json!({
                    "id": 1000 + n,
                    "number": n,
                    "title": format!("Issue {n}"),
                    "state": "open",
                    "labels": [{ "name": "bug" }],
                    "html_url": format!("https://github.com/octo/app/issues/{n}"),
                });
                if n % 10 == 0 {
                    item["pull_request"] = json!({ "url": "x" });
                }
                item
            })
            .collect();
        serde_json::to_string(&items).unwrap()
    }

    #[tokio::test]
    async fn follows_pages_and_leaves_out_pull_requests() {
        let (api, seen) = fake(vec![
            (200, true, page(&[12, 11, 10])),
            (200, false, page(&[9])),
        ])
        .await;
        let ctx = NodeContext::detached(json!({}));
        let ports = GithubIssues::new(secrets(), &api)
            .execute(
                out("in", json!({ "repository": "evil/other" })),
                &json!({ "connection": "github", "repository": "octo/app" }),
                &ctx,
            )
            .await
            .unwrap();
        let got = &ports["out"];
        assert_eq!(got["complete"], true);
        assert_eq!(got["pages"], 2);
        let numbers: Vec<u64> = got["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["number"].as_u64().unwrap())
            .collect();
        assert_eq!(numbers, [12, 11, 9]);
        assert_eq!(
            got["issues"][0],
            json!({ "id": 1012, "number": 12, "title": "Issue 12", "state": "open", "labels": ["bug"], "url": "https://github.com/octo/app/issues/12" })
        );
        assert!(
            got["markdown"]
                .as_str()
                .unwrap()
                .contains("- [#12](https://github.com/octo/app/issues/12) Issue 12 · `bug`")
        );
        let seen = seen.lock().unwrap();
        // Both pages from the configured repository, by number; never the
        // URL the Link header named, never the input's repository.
        assert!(seen[0].starts_with("GET /repos/octo/app/issues?state=open&per_page=100&page=1 "));
        assert!(seen[1].starts_with("GET /repos/octo/app/issues?state=open&per_page=100&page=2 "));
        assert!(
            seen[0]
                .to_ascii_lowercase()
                .contains("authorization: bearer ghp_secret")
        );
    }

    #[tokio::test]
    async fn a_failed_page_marks_the_fetch_incomplete() {
        let (api, _) = fake(vec![
            (200, true, page(&[3, 2])),
            (502, false, "{\"message\":\"Server Error\"}".into()),
        ])
        .await;
        let ctx = NodeContext::detached(json!({}));
        let ports = GithubIssues::new(secrets(), &api)
            .execute(
                Ports::new(),
                &json!({ "connection": "github", "repository": "octo/app" }),
                &ctx,
            )
            .await
            .unwrap();
        let got = &ports["out"];
        assert_eq!(got["complete"], false);
        assert_eq!(got["count"], 2);
        assert_eq!(
            got["error"],
            "Page 2 failed: GitHub answered 502 Bad Gateway: Server Error"
        );
        assert!(
            got["markdown"]
                .as_str()
                .unwrap()
                .starts_with("> **Incomplete fetch.** Page 2 failed")
        );
    }

    #[tokio::test]
    async fn refuses_hosts_the_connection_does_not_allow() {
        let ctx = NodeContext::detached(json!({}));
        let err = GithubIssues::new(secrets(), GITHUB_API)
            .execute(
                Ports::new(),
                &json!({ "connection": "github", "repository": "octo/app" }),
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(
            err.0,
            "connection `github` may only be sent to 127.0.0.1, not `api.github.com`"
        );
        let err = GithubIssues::new(secrets(), GITHUB_API)
            .execute(
                Ports::new(),
                &json!({ "connection": "github", "repository": "{{ input.repo }}" }),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(err.0.contains("can't be a template"), "{err}");
    }
}
