//! Executors for the built-in node types.

mod ai;
mod code;
mod data;
mod http;
mod logic;
mod output;
mod trigger;

use std::sync::Arc;

use serde_json::{Value, json};

pub use ai::{Agent, Classify, Extract, Prompt, Summarize};
pub use code::{Code, CodeLimits};
pub use data::{JsonParse, SetVariable, Transform};
pub use http::Http;
pub use logic::{Delay, If, Loop, Merge};
pub use output::{Display, Notify, WriteFile};
pub use trigger::{
    FileChange, FileWatch, Manual, Schedule, Webhook, file_event, schedule_event, webhook_event,
};

use crate::{NodeExecutor, Ports};

/// The executor for a built-in kind, if it can run yet.
pub fn executor(kind: &str, ai: &Arc<flow_ai::Ai>) -> Option<Arc<dyn NodeExecutor>> {
    let ai = ai.clone();
    Some(match kind {
        "ai.prompt" => Arc::new(Prompt(ai)),
        "ai.summarize" => Arc::new(Summarize(ai)),
        "ai.extract" => Arc::new(Extract(ai)),
        "ai.classify" => Arc::new(Classify(ai)),
        "ai.agent" => Arc::new(Agent(ai)),
        "trigger.manual" => Arc::new(Manual),
        "trigger.schedule" => Arc::new(Schedule),
        "trigger.webhook" => Arc::new(Webhook),
        "trigger.file_watch" => Arc::new(FileWatch),
        "data.http" => Arc::new(Http),
        "data.transform" => Arc::new(Transform),
        "data.set" => Arc::new(SetVariable),
        "data.json_parse" => Arc::new(JsonParse),
        "logic.if" => Arc::new(If),
        "logic.loop" => Arc::new(Loop),
        "logic.merge" => Arc::new(Merge),
        "logic.delay" => Arc::new(Delay),
        "logic.code" => Arc::new(Code::default()),
        "output.display" => Arc::new(Display),
        "output.write_file" => Arc::new(WriteFile::default()),
        _ => return None,
    })
}

/// The node's main input (`in`), or null.
fn input(inputs: &Ports) -> Value {
    inputs.get("in").cloned().unwrap_or(Value::Null)
}

fn text<'a>(config: &'a Value, key: &str, default: &'a str) -> &'a str {
    config[key].as_str().unwrap_or(default)
}

fn as_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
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
