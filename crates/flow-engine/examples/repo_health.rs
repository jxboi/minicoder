//! "Repo Health Check": should I adopt this GitHub project? Exercises an AI
//! Agent calling HTTP nodes as tools, Extract with a strict schema, two
//! parallel branches joined by Merge, and a final Prompt.
//!
//! ```sh
//! cargo run -p flow-engine --example repo_health -- --fake             # canned AI, live GitHub
//! cargo run -p flow-engine --example repo_health -- --repo atom/atom   # real AI
//! cargo run -p flow-engine --example repo_health -- --save             # also add it to the app
//! ```
//!
//! Real AI uses the app's provider settings and keys from the environment
//! (see `common`). GitHub needs no key; unauthenticated calls are limited to
//! 60 an hour, and one run makes 2 to 6. With `GITHUB_TOKEN` set, the HTTP
//! nodes authenticate through a `github` connection (`auth: "github"`), so
//! the saved graph names the connection and never holds the token.

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use common::{Args, edge, node, real_ai, run, save_to_app};
use flow_ai::{
    Ai, AiError, ChatRequest, ChatResponse, Delta, Message, OnDelta, Output, Part, Provider,
    ProviderKind, Role, StopReason, Usage,
};
use flow_core::Workflow;
use serde_json::{Value, json};

const GITHUB: &str = "https://api.github.com/repos";

/// Whether `common` sets up a `github` connection: set `GITHUB_TOKEN`. In
/// the app, add a `github` connection in Settings → Connections instead.
fn has_github() -> bool {
    std::env::var("GITHUB_TOKEN").is_ok_and(|t| !t.is_empty())
}

fn github(id: &str, label: &str, at: (f64, f64), path: &str, url_input: &str) -> flow_core::Node {
    let mut n = node(
        id,
        "data.http",
        label,
        at,
        json!({
            "method": "GET",
            "url": format!("{GITHUB}/{{{{ {url_input} }}}}{path}"),
            "headers": [
                { "key": "Accept", "value": "application/vnd.github+json" },
                { "key": "X-GitHub-Api-Version", "value": "2022-11-28" },
            ],
            "timeoutSeconds": 20,
        }),
    );
    if has_github() {
        n.config["auth"] = json!("github");
    }
    n
}

fn workflow(repo: &str, question: &str) -> Workflow {
    Workflow {
        id: "repo-health".into(),
        name: "Repo Health Check".into(),
        frames: Vec::new(),
        nodes: vec![
            node(
                "start",
                "trigger.manual",
                "Start",
                (0.0, 220.0),
                json!({ "fields": [
                    { "name": "repo", "type": "text", "value": repo },
                    { "name": "question", "type": "text", "value": question },
                ] }),
            ),
            // ── branch 1: the agent investigates ──
            node(
                "task",
                "data.transform",
                "Task",
                (260.0, 60.0),
                json!({ "template": "Investigate the GitHub repo {{ input.repo }}.\nQuestion: {{ input.question }}" }),
            ),
            node(
                "agent",
                "ai.agent",
                "Investigator",
                (520.0, 60.0),
                json!({
                    "instructions": "You assess open-source GitHub repositories for engineers deciding whether to depend on them. Each tool takes the repo as `owner/name` for `input`. Call tools in parallel when you can, and stop once you can answer; four calls is usually enough. If a tool fails or the repo doesn't exist, say so plainly instead of guessing.\n\nReply with 4 to 6 terse markdown bullets covering activity, releases, issue triage and maintenance risk. Cite concrete numbers and dates.",
                    "maxSteps": 6,
                }),
            ),
            github("repo_info", "Repo info", (820.0, -120.0), "", "input"),
            github(
                "releases",
                "Recent releases",
                (820.0, 0.0),
                "/releases?per_page=2",
                "input",
            ),
            github(
                "issues",
                "Open issues",
                (820.0, 120.0),
                "/issues?state=open&per_page=4",
                "input",
            ),
            github(
                "commits",
                "Recent commits",
                (820.0, 240.0),
                "/commits?per_page=4",
                "input",
            ),
            // ── branch 2: fixed facts ──
            {
                // A 404 should reach the verdict, not stop the run.
                let mut n = github("info", "Fetch repo", (260.0, 400.0), "", "input.repo");
                n.config["failOnError"] = json!(false);
                n
            },
            node(
                "facts",
                "ai.extract",
                "Fact sheet",
                (520.0, 400.0),
                json!({
                    "schema": serde_json::to_string_pretty(&json!({
                        "type": "object",
                        "properties": {
                            "full_name": { "type": "string" },
                            "found": { "type": "boolean", "description": "false if the API said Not Found" },
                            "license": { "type": "string", "description": "SPDX id, or \"none\"" },
                            "stars": { "type": "integer" },
                            "forks": { "type": "integer" },
                            "open_issues": { "type": "integer" },
                            "archived": { "type": "boolean" },
                            "last_push": { "type": "string", "description": "date of pushed_at, YYYY-MM-DD" },
                            "language": { "type": "string" },
                        },
                    })).unwrap(),
                    "instructions": "The text is a GitHub API response: {status, headers, body}. Read the fields from `body`. Use 0, false or \"\" for anything missing.",
                }),
            ),
            // ── join ──
            node(
                "join",
                "logic.merge",
                "Join",
                (1100.0, 220.0),
                json!({ "mode": "wait for all" }),
            ),
            node(
                "verdict",
                "ai.prompt",
                "Verdict",
                (1360.0, 220.0),
                json!({
                    "system": "You write short, decisive adoption verdicts for engineers.",
                    "prompt": "Question: {{ nodes.start.output.out.question }}\nRepo: {{ nodes.start.output.out.repo }}\n\nInvestigator's findings:\n{{ input[0] }}\n\nFacts:\n{{ input[1] | tojson }}\n\nWrite a verdict card in markdown: a first line of 🟢, 🟡 or 🔴 with a bold 3–6 word verdict, then exactly 3 bullets of reasons, then one line starting \"⚠️ Risk:\". If the repo wasn't found, say so with 🔴 and skip the bullets.",
                }),
            ),
            node(
                "show",
                "output.display",
                "Verdict card",
                (1620.0, 220.0),
                json!({ "title": "Repo Health", "format": "markdown" }),
            ),
        ],
        edges: vec![
            edge("start", "out", "task"),
            edge("task", "out", "agent"),
            edge("agent", "tools", "repo_info"),
            edge("agent", "tools", "releases"),
            edge("agent", "tools", "issues"),
            edge("agent", "tools", "commits"),
            edge("start", "out", "info"),
            edge("info", "out", "facts"),
            edge("agent", "out", "join"),
            edge("facts", "out", "join"),
            edge("join", "out", "verdict"),
            edge("verdict", "out", "show"),
        ],
    }
}

/// Answers by request shape, since the agent and Extract run concurrently:
/// the agent calls two pairs of tools then answers, Extract reads the real
/// API response, and the verdict echoes what it was given.
struct Fake {
    repo: String,
}

fn tool_rounds(req: &ChatRequest) -> usize {
    req.messages
        .iter()
        .filter(|m| m.parts.iter().any(|p| matches!(p, Part::ToolResult { .. })))
        .count()
}

fn use_tool(id: &str, name: &str, repo: &str) -> Part {
    Part::ToolUse {
        id: id.into(),
        name: name.into(),
        input: json!({ "input": repo }),
    }
}

#[async_trait]
impl Provider for Fake {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
    }

    async fn chat(
        &self,
        req: &ChatRequest,
        on_delta: OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        let r = self.repo.as_str();
        let parts = if !req.tools.is_empty() {
            match tool_rounds(req) {
                0 => vec![
                    use_tool("t1", "repo_info", r),
                    use_tool("t2", "recent_releases", r),
                ],
                1 => vec![
                    use_tool("t3", "open_issues", r),
                    use_tool("t4", "recent_commits", r),
                ],
                _ => {
                    let results: Vec<String> = req
                        .messages
                        .iter()
                        .flat_map(|m| &m.parts)
                        .filter_map(|p| match p {
                            Part::ToolResult {
                                content, is_error, ..
                            } => Some(format!(
                                "- (fake) a tool {} {} chars",
                                if *is_error {
                                    "failed after"
                                } else {
                                    "returned"
                                },
                                content.len()
                            )),
                            _ => None,
                        })
                        .collect();
                    vec![Part::Text(results.join("\n"))]
                }
            }
        } else if let Output::Json(_) = req.output {
            let response: Value =
                serde_json::from_str(&req.messages[0].text()).unwrap_or(Value::Null);
            let b = &response["body"];
            let facts = json!({
                "full_name": b["full_name"].as_str().unwrap_or(""),
                "found": response["status"] == 200,
                "license": b["license"]["spdx_id"].as_str().unwrap_or("none"),
                "stars": b["stargazers_count"].as_i64().unwrap_or(0),
                "forks": b["forks_count"].as_i64().unwrap_or(0),
                "open_issues": b["open_issues_count"].as_i64().unwrap_or(0),
                "archived": b["archived"].as_bool().unwrap_or(false),
                "last_push": b["pushed_at"].as_str().unwrap_or("").get(..10).unwrap_or(""),
                "language": b["language"].as_str().unwrap_or(""),
            });
            vec![Part::Text(facts.to_string())]
        } else {
            let prompt = req.messages[0].text();
            vec![Part::Text(format!(
                "🟡 **Fake verdict (`--fake`)**\n\nThe prompt the model would see:\n\n```\n{prompt}\n```"
            ))]
        };
        let message = Message {
            role: Role::Assistant,
            parts,
        };
        let text = message.text();
        if !text.is_empty() {
            on_delta(Delta::Text(text));
        }
        let stop = if message.tool_calls().is_empty() {
            StopReason::EndTurn
        } else {
            StopReason::ToolUse
        };
        Ok(ChatResponse {
            message,
            stop,
            cost: None,
            usage: Usage::default(),
        })
    }
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let repo = args.value("--repo").unwrap_or("tauri-apps/tauri");
    let question = args
        .value("--question")
        .unwrap_or("Is this safe to adopt for a production app?");
    let wf = workflow(repo, question);
    if args.flag("--save") {
        save_to_app(&wf);
    }
    let ai = if args.flag("--fake") {
        Ai::with_provider(Arc::new(Fake { repo: repo.into() }))
    } else {
        real_ai()
    };
    run(&wf, ai, &["agent", "facts", "join", "show"]).await;
}
