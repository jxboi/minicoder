//! Executors for the built-in node types.

mod ai;
mod call;
mod code;
mod data;
mod dir;
pub mod form;
pub mod github;
pub mod gmail;
pub(crate) mod http;
pub mod issue_labels;
pub mod issue_summary;
pub mod lists;
mod logic;
pub mod mail;
mod mcp;
mod memory;
pub mod mini_app;
pub mod notion;
pub mod outlook;
mod output;
mod parse;
mod pause;
mod retrieval;
mod trigger;
mod web;

use serde_json::{Value, json};

pub use ai::{Agent, AgentConfig, Classify, Embed, EmbedConfig, Extract, Prompt, Summarize};
pub use call::{CallWorkflow, CallWorkflowConfig, input_schema as workflow_input_schema};
pub use code::{Code, CodeLimits};
pub use data::{JsonParse, ReadFile, ReadFileConfig, SetVariable, Transform};
pub use dir::{ListDir, ListDirConfig};
pub use form::Form;
pub use github::{GithubIssues, GithubIssuesConfig};
pub use http::{Http, HttpConfig, guarded_client};
pub use logic::{
    Delay, DelayConfig, If, Loop, LoopConfig, Merge, SWITCH_PORT_PREFIX, Switch, SwitchConfig,
};
pub use mcp::{McpCall, McpCallConfig, McpTools, McpToolsConfig};
pub use memory::{KvGet, KvGetConfig, KvSet, KvSetConfig};
pub use mini_app::{MiniAppSummary, MiniAppSummaryConfig};
pub use output::{Display, DisplayConfig, Notify, NotifyConfig, WriteFile, WriteFileConfig};
pub use parse::{Parse, ParseConfig};
pub use pause::{
    Approve, ApproveConfig, CHOICE_PORT_PREFIX, TIMEOUT_PORT, WaitForWebhook, WaitForWebhookConfig,
};
pub use retrieval::{Index, IndexConfig, Retrieve, RetrieveConfig, chunk_text};
pub use trigger::{
    FileChange, FileWatch, Manual, Schedule, Webhook, file_event, schedule_event, webhook_event,
};
pub use web::{FetchLimits, FetchPage, FetchPageConfig};

use crate::Ports;

/// Every built-in node type, in palette order.
pub(crate) fn builtins() -> Vec<crate::Builtin> {
    [
        trigger::builtins(),
        mini_app::builtins(),
        lists::builtins(),
        ai::builtins(),
        mcp::builtins(),
        logic::builtins(),
        call::builtins(),
        pause::builtins(),
        code::builtins(),
        http::builtins(),
        github::builtins(),
        outlook::builtins(),
        gmail::builtins(),
        notion::builtins(),
        notion::write::builtins(),
        issue_summary::builtins(),
        issue_labels::builtins(),
        data::builtins(),
        dir::builtins(),
        web::builtins(),
        memory::builtins(),
        parse::builtins(),
        retrieval::builtins(),
        output::builtins(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The node's main input (`in`), or null.
fn input(inputs: &Ports) -> Value {
    inputs.get("in").cloned().unwrap_or(Value::Null)
}

fn text<'a>(config: &'a Value, key: &str, default: &'a str) -> &'a str {
    config[key].as_str().unwrap_or(default)
}

fn out(port: &str, value: Value) -> Ports {
    let mut ports = Ports::new();
    ports.insert(port.into(), value);
    ports
}

/// The template scope with `input` set to this node's main input.
fn scope_with_input(scope: &Value, inputs: &Ports) -> Value {
    let mut scope = if scope.is_object() {
        scope.clone()
    } else {
        json!({})
    };
    scope["input"] = input(inputs);
    scope
}
