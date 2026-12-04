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
//!
//! With **Changes since the last digest** on (Phase 3), the list is
//! compared with the baseline the routine's last successful digest saved
//! ([`Baselines`]): issues new since then, closed (each confirmed with
//! GitHub before it's reported), reopened, and still open. The output
//! carries the next baseline as `checkpoint`; the app saves it with the run,
//! and only for a successful run of the published routine. An incomplete
//! fetch proposes nothing, so the last baseline stays.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use flow_core::Connection;
use reqwest::header::{ACCEPT, HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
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
    baselines: Arc<dyn Baselines>,
}

impl GithubIssues {
    pub fn new(secrets: Secrets, api: impl Into<String>) -> Self {
        Self {
            secrets,
            api: api.into().trim_end_matches('/').to_string(),
            baselines: Arc::new(NoBaselines),
        }
    }

    pub fn with_baselines(mut self, baselines: Arc<dyn Baselines>) -> Self {
        self.baselines = baselines;
        self
    }
}

/// What the last successful digest saw, by issue id: the issues open then,
/// and those since confirmed closed (so one that comes back reads as
/// reopened).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Baseline {
    pub repository: String,
    pub open: BTreeMap<String, Known>,
    pub closed: BTreeMap<String, Known>,
}

/// An issue as a baseline remembers it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    pub number: i64,
    pub title: String,
    pub url: String,
}

/// Where baselines are read: the routine's last successful digest. Calls
/// block; the node makes them off the async workers.
pub trait Baselines: Send + Sync {
    /// The baseline for a workflow's node and its version, if there is one.
    fn load(&self, workflow_id: &str, node_id: &str) -> Result<Option<(i64, Baseline)>, String>;
}

/// No baselines: every run is a first digest.
pub struct NoBaselines;

impl Baselines for NoBaselines {
    fn load(&self, _: &str, _: &str) -> Result<Option<(i64, Baseline)>, String> {
        Ok(None)
    }
}

/// Closed issues a baseline keeps at most (the newest ids), to spot
/// reopened ones.
const MAX_CLOSED_KEPT: usize = 5000;
/// Missing issues confirmed one by one per run, at most; the rest stay
/// open in the baseline until a later run confirms them.
const MAX_CONFIRMS: usize = 50;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GithubIssuesConfig {
    /// The connection to read with, by name.
    pub connection: String,
    /// `owner/name`.
    pub repository: String,
    /// Compare with the last successful digest (Phase 3).
    pub changes: bool,
}

impl Default for GithubIssuesConfig {
    fn default() -> Self {
        Self {
            connection: "github".into(),
            repository: String::new(),
            changes: false,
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
    let body: String = item["body"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(MAX_BODY_CHARS)
        .collect();
    json!({
        "id": item["id"],
        "number": item["number"],
        "title": item["title"],
        "state": item["state"],
        "labels": labels,
        "url": item["html_url"],
        "body": body,
    })
}

/// How much of an issue's description is kept: enough for a model to tell
/// what it's about (Phase 4's label suggestions), not the whole thread.
pub const MAX_BODY_CHARS: usize = 600;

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
    /// GitHub refused the connection's token (401): the author has to set
    /// it again, so the step fails rather than sending a partial list.
    refused: bool,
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
            refused: false,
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
                fetched.refused = status.as_u16() == 401;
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

/// What a single-issue read says about an issue missing from the list.
enum Confirmed {
    Closed(String),
    /// Deleted, transferred, or the number now names something else.
    Gone(String),
    /// Open after all (it was added or edited while the pages were read).
    Open,
    Unknown(String),
}

fn known(issue: &Value) -> Known {
    Known {
        number: issue["number"].as_i64().unwrap_or_default(),
        title: issue["title"].as_str().unwrap_or_default().to_string(),
        url: issue["url"].as_str().unwrap_or_default().to_string(),
    }
}

fn id_of(issue: &Value) -> String {
    match &issue["id"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn entry(k: &Known, reason: Option<&str>) -> Value {
    let mut v = json!({ "number": k.number, "title": k.title, "url": k.url });
    if let Some(r) = reason {
        v["reason"] = json!(r);
    }
    v
}

impl GithubIssues {
    async fn confirm(
        &self,
        client: &reqwest::Client,
        auth: &(HeaderName, HeaderValue),
        repository: &str,
        id: &str,
        k: &Known,
    ) -> Confirmed {
        let url = format!("{}/repos/{repository}/issues/{}", self.api, k.number);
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
            Err(e) => return Confirmed::Unknown(e.without_url().to_string()),
        };
        let status = response.status();
        if status.as_u16() == 404 || status.as_u16() == 410 {
            return Confirmed::Gone("deleted, or moved where this connection can't see it".into());
        }
        if !status.is_success() {
            return Confirmed::Unknown(format!("GitHub answered {status}"));
        }
        let Ok(v) = response.json::<Value>().await else {
            return Confirmed::Unknown("GitHub's answer wasn't JSON".into());
        };
        if id_of(&v) != id {
            return Confirmed::Gone(format!("#{} now names another issue", k.number));
        }
        let here = format!("/repos/{repository}");
        if let Some(repo) = v["repository_url"].as_str()
            && !repo.ends_with(&here)
        {
            let to = repo.rsplit("/repos/").next().unwrap_or(repo);
            return Confirmed::Gone(format!("moved to {to}"));
        }
        match v["state"].as_str() {
            Some("closed") => Confirmed::Closed(match v["state_reason"].as_str() {
                Some("not_planned") => "closed as not planned".into(),
                Some("duplicate") => "closed as a duplicate".into(),
                _ => "closed".into(),
            }),
            Some("open") => Confirmed::Open,
            _ => Confirmed::Unknown("GitHub didn't say its state".into()),
        }
    }

    /// Compares a complete list with the last baseline. Returns the
    /// `changes` output and the proposed next baseline (`checkpoint`).
    async fn compare(
        &self,
        ctx: &NodeContext,
        client: &reqwest::Client,
        auth: &(HeaderName, HeaderValue),
        repository: &str,
        issues: &[Value],
    ) -> (Value, Option<Value>) {
        let loaded = {
            let (baselines, wf, node) = (
                self.baselines.clone(),
                ctx.workflow_id.clone(),
                ctx.node_id.clone(),
            );
            tokio::task::spawn_blocking(move || baselines.load(&wf, &node))
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
        };
        let current: BTreeMap<String, Known> =
            issues.iter().map(|i| (id_of(i), known(i))).collect();
        let (based_on, previous) = match loaded {
            Ok(Some((version, b))) => (version, Some(b)),
            Ok(None) => (0, None),
            Err(e) => {
                ctx.log(format!("couldn't read the last baseline: {e}"));
                return (
                    json!({ "status": "kept", "reason": format!("the last digest's baseline couldn't be read ({e})") }),
                    None,
                );
            }
        };
        let fresh = |reason: &str| {
            let next = Baseline {
                repository: repository.to_string(),
                open: current.clone(),
                closed: BTreeMap::new(),
            };
            (
                json!({ "status": "baseline", "reason": reason, "open": current.len() }),
                Some(json!({ "basedOn": based_on, "baseline": next })),
            )
        };
        let previous = match previous {
            None => return fresh("first"),
            Some(p) if p.repository != repository => {
                return fresh(&format!("the repository changed from {}", p.repository));
            }
            Some(p) => p,
        };

        let mut next = Baseline {
            repository: repository.to_string(),
            open: current.clone(),
            closed: previous.closed.clone(),
        };
        let (mut new, mut reopened) = (Vec::new(), Vec::new());
        for (id, k) in &current {
            if previous.open.contains_key(id) {
                continue;
            }
            if next.closed.remove(id).is_some() {
                reopened.push(entry(k, None));
            } else {
                new.push(entry(k, None));
            }
        }
        let still_open = current
            .keys()
            .filter(|id| previous.open.contains_key(*id))
            .count();
        let (mut closed, mut gone, mut unconfirmed) = (Vec::new(), Vec::new(), Vec::new());
        let missing: Vec<(&String, &Known)> = previous
            .open
            .iter()
            .filter(|(id, _)| !current.contains_key(*id))
            .collect();
        for (n, (id, k)) in missing.into_iter().enumerate() {
            let confirmed = if n < MAX_CONFIRMS {
                self.confirm(client, auth, repository, id, k).await
            } else {
                Confirmed::Unknown(format!("not checked: over {MAX_CONFIRMS} at once"))
            };
            match confirmed {
                Confirmed::Closed(reason) => {
                    closed.push(entry(k, Some(&reason)));
                    next.closed.insert(id.clone(), k.clone());
                }
                Confirmed::Gone(reason) => gone.push(entry(k, Some(&reason))),
                // Kept as open: the next digest looks again.
                Confirmed::Open => {
                    next.open.insert(id.clone(), k.clone());
                }
                Confirmed::Unknown(reason) => {
                    ctx.log(format!("couldn't confirm #{}: {reason}", k.number));
                    unconfirmed.push(entry(k, Some(&reason)));
                    next.open.insert(id.clone(), k.clone());
                }
            }
        }
        while next.closed.len() > MAX_CLOSED_KEPT {
            let oldest = next
                .closed
                .keys()
                .min_by_key(|id| id.parse::<i64>().unwrap_or_default())
                .cloned();
            match oldest {
                Some(id) => next.closed.remove(&id),
                None => break,
            };
        }
        let changed =
            !(new.is_empty() && reopened.is_empty() && closed.is_empty() && gone.is_empty());
        (
            json!({
                "status": if changed { "changed" } else { "unchanged" },
                "new": new,
                "closed": closed,
                "reopened": reopened,
                "gone": gone,
                "unconfirmed": unconfirmed,
                "stillOpen": still_open,
            }),
            Some(json!({ "basedOn": based_on, "baseline": next })),
        )
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The changes, as Markdown ahead of the list.
pub fn changes_markdown(changes: &Value) -> String {
    let count = |key: &str| changes[key].as_array().map_or(0, Vec::len);
    let lines = |key: &str, label: &str| -> String {
        changes[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| {
                let title = i["title"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\n', " ")
                    .replace(['[', ']'], "");
                let reason = i["reason"]
                    .as_str()
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default();
                format!(
                    "- {label} [#{}]({}) {}{reason}\n",
                    i["number"],
                    i["url"].as_str().unwrap_or_default(),
                    title.trim()
                )
            })
            .collect()
    };
    match changes["status"].as_str() {
        Some("baseline") => {
            let n = changes["open"].as_u64().unwrap_or_default();
            let (these, starts) = match n {
                1 => ("this open issue".to_string(), "starts"),
                n => (format!("these {n} open issues"), "start"),
            };
            match changes["reason"].as_str() {
                Some("first") | None => format!(
                    "> **First digest.** {} the baseline the next digest compares with.\n\n",
                    capitalized(&format!("{these} {}", if n == 1 { "is" } else { "are" }))
                ),
                Some(why) => format!(
                    "> **New baseline:** {why}, so {these} {starts} a fresh comparison.\n\n"
                ),
            }
        }
        Some("kept") => format!(
            "> **Changes not compared:** {}. The last digest's baseline is kept.\n\n",
            changes["reason"]
                .as_str()
                .unwrap_or("the fetch was incomplete")
        ),
        Some("unchanged") => format!(
            "**Since the last digest:** no changes; {} still open.\n\n",
            changes["stillOpen"]
        ),
        Some("changed") => {
            let mut parts = Vec::new();
            for (key, word) in [
                ("new", "new"),
                ("closed", "closed"),
                ("reopened", "reopened"),
                ("gone", "gone"),
            ] {
                if count(key) > 0 {
                    parts.push(format!("{} {word}", count(key)));
                }
            }
            parts.push(format!("{} still open", changes["stillOpen"]));
            let mut text = format!("**Since the last digest:** {}\n\n", parts.join(" · "));
            text.push_str(&lines("new", "New:"));
            text.push_str(&lines("closed", "Closed:"));
            text.push_str(&lines("reopened", "Reopened:"));
            text.push_str(&lines("gone", "No longer here:"));
            text.push_str(&lines("unconfirmed", "Couldn't confirm, kept as open:"));
            text.push('\n');
            text
        }
        _ => String::new(),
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
        let resolved = match self.secrets.resolve(&connection, &ctx.redactor) {
            Ok(r) => r,
            Err(e) => {
                // No value saved: the author has to set it again. A missing
                // connection has nothing to fix yet, so no fault.
                if let Ok(c) = self.secrets.connection(&connection) {
                    ctx.fault(flow_core::Fault::reauthorize(c.id));
                }
                return Err(e);
            }
        };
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

        let auth = (header_name, header_value);
        let fetched = self
            .fetch(&resolved.connection, auth.clone(), &owner, &name)
            .await?;
        if fetched.refused {
            ctx.fault(flow_core::Fault::reauthorize(
                resolved.connection.id.clone(),
            ));
            return Err(NodeError(format!(
                "GitHub refused connection `{connection}`; set its token again in Settings → Connections ({})",
                fetched.error.as_deref().unwrap_or("401")
            )));
        }
        let complete = fetched.error.is_none();
        let mut markdown = markdown(
            &repository,
            &fetched.issues,
            complete,
            fetched.error.as_deref(),
        );
        let mut result = json!({
            "repository": repository,
            "complete": complete,
            "error": fetched.error,
            "count": fetched.issues.len(),
            "pages": fetched.pages,
            "issues": fetched.issues,
        });
        if config["changes"].as_bool() == Some(true) {
            let (changes, checkpoint) = if complete {
                let client = super::guarded_client(vec![resolved.connection.clone()])?;
                self.compare(ctx, &client, &auth, &repository, &fetched.issues)
                    .await
            } else {
                (
                    json!({ "status": "kept", "reason": "the fetch was incomplete" }),
                    None,
                )
            };
            markdown = format!("{}{markdown}", changes_markdown(&changes));
            result["changes"] = changes;
            result["checkpoint"] = checkpoint.unwrap_or(Value::Null);
        }
        result["markdown"] = json!(markdown);
        Ok(out("out", result))
    }
}

/// What [`Labeler::ensure`] found on GitHub, and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelResult {
    /// The label was added.
    Applied,
    /// The issue already has it: nothing to do.
    Already,
    /// The issue was closed since: left alone.
    Closed,
    /// The number no longer names this issue here (deleted, transferred,
    /// or reused): left alone.
    Gone(String),
    /// Only checking: the issue is open and lacks the label.
    Missing,
    /// GitHub couldn't be asked, or refused.
    Failed(String),
}

/// Adds one approved label to one issue (Phase 4), with the connection and
/// API the digest reads with. Every call rechecks the issue first, so an
/// approval acts on GitHub as it is now, and a repeated call changes
/// nothing once the label is there.
#[derive(Clone)]
pub struct Labeler {
    secrets: Secrets,
    api: String,
}

impl Labeler {
    pub fn new(secrets: Secrets, api: impl Into<String>) -> Self {
        Self {
            secrets,
            api: api.into(),
        }
    }

    /// Checks issue `number` in `repository` and, if it's still the issue
    /// with `issue_id`, still open and lacks `label`, adds it when `write`
    /// (else reports [`LabelResult::Missing`]).
    pub async fn ensure(
        &self,
        connection: &str,
        repository: &str,
        number: i64,
        issue_id: i64,
        label: &str,
        write: bool,
    ) -> LabelResult {
        match self
            .try_ensure(connection, repository, number, issue_id, label, write)
            .await
        {
            Ok(r) => r,
            Err(e) => LabelResult::Failed(e),
        }
    }

    async fn try_ensure(
        &self,
        connection: &str,
        repository: &str,
        number: i64,
        issue_id: i64,
        label: &str,
        write: bool,
    ) -> Result<LabelResult, String> {
        let (owner, name) = parse_repository(repository)?;
        let redactor = crate::Redactor::default();
        let resolved = self
            .secrets
            .resolve(connection, &redactor)
            .map_err(|e| e.0)?;
        let host = api_host(&self.api);
        if !resolved.connection.allows(&host) {
            return Err(format!(
                "connection `{connection}` may only be sent to {}, not `{host}`",
                resolved.connection.host_allowlist.join(", ")
            ));
        }
        let (header, value) =
            crate::secrets::auth_header(&resolved.connection, &resolved.value, &redactor);
        let header = HeaderName::try_from(header.as_str())
            .map_err(|_| format!("invalid header name `{header}`"))?;
        let mut value = HeaderValue::try_from(value.as_str())
            .map_err(|_| "invalid header value".to_string())?;
        value.set_sensitive(true);
        let client = super::guarded_client(vec![resolved.connection.clone()]).map_err(|e| e.0)?;
        let issue_url = format!("{}/repos/{owner}/{name}/issues/{number}", self.api);
        let got = client
            .get(&issue_url)
            .header(ACCEPT, "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .header(header.clone(), value.clone())
            .timeout(PAGE_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("GitHub couldn't be reached: {}", e.without_url()))?;
        let status = got.status();
        if status.as_u16() == 404 || status.as_u16() == 410 {
            return Ok(LabelResult::Gone(format!(
                "#{number} is gone, or this connection can't see it"
            )));
        }
        if !status.is_success() {
            return Err(format!(
                "GitHub answered {status} when rechecking #{number}"
            ));
        }
        let issue: Value = got
            .json()
            .await
            .map_err(|_| "GitHub's answer wasn't JSON".to_string())?;
        if issue["id"].as_i64() != Some(issue_id) {
            return Ok(LabelResult::Gone(format!(
                "#{number} now names another issue"
            )));
        }
        let here = format!("/repos/{owner}/{name}");
        if let Some(repo) = issue["repository_url"].as_str()
            && !repo.ends_with(&here)
        {
            let to = repo.rsplit("/repos/").next().unwrap_or(repo);
            return Ok(LabelResult::Gone(format!("#{number} moved to {to}")));
        }
        let has = |v: &Value| {
            v.as_array().into_iter().flatten().any(|l| {
                l["name"]
                    .as_str()
                    .or_else(|| l.as_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(label))
            })
        };
        if has(&issue["labels"]) {
            return Ok(LabelResult::Already);
        }
        if issue["state"].as_str() == Some("closed") {
            return Ok(LabelResult::Closed);
        }
        if !write {
            return Ok(LabelResult::Missing);
        }
        let added = client
            .post(format!("{issue_url}/labels"))
            .header(ACCEPT, "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .header(header, value)
            .json(&json!({ "labels": [label] }))
            .timeout(PAGE_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("GitHub couldn't be reached: {}", e.without_url()))?;
        let status = added.status();
        if !status.is_success() {
            return Err(format!(
                "GitHub answered {status} when adding `{label}`{}",
                match status.as_u16() {
                    401 => " (the connection's token was refused)",
                    403 | 404 => " (the connection may not write labels in this repository)",
                    _ => "",
                }
            ));
        }
        let labels: Value = added.json().await.unwrap_or(Value::Null);
        if has(&labels) {
            Ok(LabelResult::Applied)
        } else {
            Err(format!(
                "GitHub accepted the request but #{number} doesn't list `{label}`"
            ))
        }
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
                (
                    "changes",
                    about(
                        boolean("Changes since the last digest", false),
                        "Compare with the published routine's last successful digest: new, closed (confirmed with GitHub), reopened and still open. Preview compares without moving the baseline.",
                    ),
                ),
            ],
        )
        .summary("repository"),
        |deps| {
            Arc::new(
                GithubIssues::new(deps.secrets.clone(), deps.github_api.clone())
                    .with_baselines(deps.baselines.clone()),
            )
        },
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
            json!({ "id": 1012, "number": 12, "title": "Issue 12", "state": "open", "labels": ["bug"], "url": "https://github.com/octo/app/issues/12", "body": "" })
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
