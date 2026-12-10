//! AI nodes: Prompt, Summarize, Extract, Classify and Agent. Each streams
//! the model's text as tokens while it works.

use std::sync::Arc;

use async_trait::async_trait;
use flow_ai::{
    Ai, AiError, ChatRequest, ChatResponse, Delta, Message, Output, Part, ProviderKind, Role,
    StopReason, ToolSpec,
};
use serde_json::{Value, json};

use super::{input, out, scope_with_input, text};
use crate::template;
use crate::{FsPolicy, NodeContext, NodeError, NodeExecutor, Ports, RunPolicy};

/// Model calls can take a while; give them more room than the default.
pub(super) fn ai_policy(config: &Value) -> RunPolicy {
    let mut policy = RunPolicy::from_config(config);
    if config["timeoutSeconds"].is_null() {
        policy.timeout = Some(std::time::Duration::from_secs(600));
    }
    policy
}

fn max_tokens(config: &Value, default: u32) -> u32 {
    config["maxTokens"]
        .as_u64()
        .map(|n| n.clamp(1, 128_000) as u32)
        .unwrap_or(default)
}

/// A value as prompt text: strings as they are, anything else as JSON.
pub(super) fn as_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn ai_error(e: AiError) -> NodeError {
    NodeError(e.to_string())
}

/// Builds the request for the node's provider and model, streams the reply
/// as tokens, and returns it.
async fn complete(
    ai: &Ai,
    config: &Value,
    ctx: &NodeContext,
    build: impl FnOnce(String) -> ChatRequest,
) -> Result<ChatResponse, NodeError> {
    let (provider, model) = resolve(ai, config)?;
    let req = build(model);
    let on_delta = |d: Delta| {
        if let Delta::Text(t) = d {
            ctx.token(t);
        }
    };
    let response = provider.chat(&req, &on_delta).await.map_err(ai_error)?;
    report_usage(ctx, &req, &response);
    check_stop(&response)?;
    Ok(response)
}

pub(super) fn resolve(
    ai: &Ai,
    config: &Value,
) -> Result<(Arc<dyn flow_ai::Provider>, String), NodeError> {
    let provider = ProviderKind::parse(text(config, "provider", "default"));
    ai.resolve(provider, text(config, "model", ""))
        .map_err(ai_error)
}

pub(super) fn report_usage(ctx: &NodeContext, req: &ChatRequest, r: &ChatResponse) {
    let u = r.usage;
    if u.input_tokens + u.output_tokens > 0 {
        ctx.usage(&req.model, u.input_tokens, u.output_tokens);
    }
}

/// A reply cut off at the token limit fails the node rather than passing
/// on half an answer as if it were whole.
pub(super) fn check_stop(r: &ChatResponse) -> Result<(), NodeError> {
    match r.stop {
        StopReason::Refusal => Err(NodeError::new("the model declined this request")),
        StopReason::MaxTokens if r.text().trim().is_empty() => Err(NodeError::new(
            "the reply hit the token limit before any text; raise Max tokens",
        )),
        StopReason::MaxTokens => Err(NodeError(format!(
            "the reply was cut off at the token limit after {} characters; raise Max tokens",
            r.text().chars().count()
        ))),
        _ => Ok(()),
    }
}

/// Turns text into an embedding vector: `{ vector, model, dims }`.
pub struct Embed(pub Arc<Ai>);

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EmbedConfig {
    /// `default`, or a provider id; `default` goes by the model name.
    pub provider: String,
    pub model: String,
}

impl Default for EmbedConfig {
    fn default() -> Self {
        Self {
            provider: "default".into(),
            model: "text-embedding-3-small".into(),
        }
    }
}

/// Embeds `text` with the provider and model a node's config names, and
/// reports the tokens it used. `ai.embed`, `data.index` and
/// `data.retrieve` all embed through here.
pub(super) async fn embed(
    ai: &Ai,
    provider: &str,
    model: &str,
    text: &str,
    ctx: &NodeContext,
) -> Result<flow_ai::Embedding, NodeError> {
    let model = model.trim();
    if model.is_empty() {
        return Err(NodeError::new(
            "pick an embedding model, e.g. text-embedding-3-small (OpenAI) or nomic-embed-text (Ollama)",
        ));
    }
    // Model names like `nomic-embed-text` don't name their provider;
    // they're Ollama's.
    let provider = ProviderKind::parse(provider).or_else(|| {
        (ProviderKind::for_model(model).is_none() && model.contains("embed"))
            .then_some(ProviderKind::Ollama)
    });
    let (provider, model) = ai.resolve(provider, model).map_err(ai_error)?;
    let e = provider.embed(&model, text).await.map_err(ai_error)?;
    if e.usage.input_tokens > 0 {
        ctx.usage(&e.model, e.usage.input_tokens, 0);
    }
    Ok(e)
}

/// Inputs longer than this are refused; embedding models take a few
/// thousand tokens at most.
const MAX_EMBED_CHARS: usize = 100_000;

#[async_trait]
impl NodeExecutor for Embed {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let EmbedConfig { provider, model } = crate::config::parse(config)?;
        let text = as_text(&input(&inputs));
        if text.trim().is_empty() {
            return Err(NodeError::new("nothing to embed: the input is empty"));
        }
        if text.chars().count() > MAX_EMBED_CHARS {
            return Err(NodeError::new(
                "the input is too long to embed; split it into smaller pieces first",
            ));
        }
        let e = embed(&self.0, &provider, &model, &text, ctx).await?;
        let dims = e.vector.len();
        Ok(out(
            "out",
            json!({ "vector": e.vector, "model": e.model, "dims": dims }),
        ))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        ai_policy(config)
    }
}

/// Sends a prompt, with any attached files, and streams the reply.
pub struct Prompt {
    pub ai: Arc<Ai>,
    /// Where attachments may be read from.
    pub fs: FsPolicy,
}

impl Prompt {
    pub fn new(ai: Arc<Ai>) -> Self {
        Self {
            ai,
            fs: FsPolicy::default(),
        }
    }

    pub fn with_fs(mut self, fs: FsPolicy) -> Self {
        self.fs = fs;
        self
    }
}

/// The `attachments` setting `ai.prompt` and `ai.agent` share.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AttachmentsConfig {
    attachments: Vec<String>,
}

#[async_trait]
impl NodeExecutor for Prompt {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let scope = scope_with_input(&ctx.scope, &inputs);
        let prompt = template::render(text(config, "prompt", "{{ input }}"), &scope)?;
        if prompt.trim().is_empty() {
            return Err(NodeError::new("the prompt is empty"));
        }
        let system = template::render(text(config, "system", ""), &scope)?;
        let AttachmentsConfig { attachments } = crate::config::parse(config)?;
        let (prompt, files) = attach(&self.fs, &attachments, &scope, prompt, ctx).await?;
        let r = complete(&self.ai, config, ctx, |model| ChatRequest {
            system: Some(system),
            max_tokens: max_tokens(config, 4096),
            temperature: config["temperature"].as_f64(),
            ..ChatRequest::new(model, vec![Message::user_with(prompt, files)])
        })
        .await?;
        Ok(out("out", json!(r.text())))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        ai_policy(config)
    }
}

/// Condenses text.
pub struct Summarize(pub Arc<Ai>);

#[async_trait]
impl NodeExecutor for Summarize {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let source = as_text(&input(&inputs));
        if source.trim().is_empty() {
            return Err(NodeError::new("nothing to summarize: the input is empty"));
        }
        let length = match text(config, "length", "medium") {
            "short" => "in one or two sentences",
            "long" => "in a few paragraphs, keeping the important details",
            _ => "in one short paragraph",
        };
        let system = format!(
            "Summarize the user's text {length}. Reply with the summary only, in the text's language."
        );
        let r = complete(&self.0, config, ctx, |model| ChatRequest {
            system: Some(system),
            max_tokens: 2048,
            ..ChatRequest::new(model, vec![Message::user(source)])
        })
        .await?;
        Ok(out("out", json!(r.text().trim())))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        ai_policy(config)
    }
}

/// Makes a JSON Schema acceptable to strict structured output: every object
/// closes with `additionalProperties: false` and requires all its properties.
pub(crate) fn strict_schema(schema: &mut Value) {
    match schema {
        Value::Object(map) => {
            let is_object = map.get("type").and_then(Value::as_str) == Some("object")
                || map.contains_key("properties");
            if is_object {
                let keys: Vec<Value> = map
                    .get("properties")
                    .and_then(Value::as_object)
                    .map(|p| p.keys().map(|k| json!(k)).collect())
                    .unwrap_or_default();
                map.entry("additionalProperties").or_insert(json!(false));
                map.entry("required").or_insert(Value::Array(keys));
                map.entry("type").or_insert(json!("object"));
            }
            for (key, child) in map.iter_mut() {
                if key != "required" && key != "enum" && key != "const" {
                    strict_schema(child);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(strict_schema),
        _ => {}
    }
}

/// The JSON in a reply. Models honour the schema, but a local model may
/// wrap it in a code fence.
pub(super) fn parse_json_reply(reply: &str) -> Result<Value, NodeError> {
    let t = reply.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .map(|r| r.trim_end().trim_end_matches("```"))
        .unwrap_or(t);
    serde_json::from_str(t.trim())
        .map_err(|e| NodeError(format!("the model's reply isn't valid JSON ({e})")))
}

/// Pulls structured data out of text, shaped by a JSON Schema.
pub struct Extract(pub Arc<Ai>);

#[async_trait]
impl NodeExecutor for Extract {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let source = as_text(&input(&inputs));
        if source.trim().is_empty() {
            return Err(NodeError::new(
                "nothing to extract from: the input is empty",
            ));
        }
        let mut schema: Value = serde_json::from_str(text(config, "schema", "{}"))
            .map_err(|e| NodeError(format!("the output schema isn't valid JSON ({e})")))?;
        if !schema.is_object() {
            return Err(NodeError::new("the output schema must be a JSON object"));
        }
        strict_schema(&mut schema);
        let mut system = "Extract the requested data from the user's text. Reply with JSON that matches the schema. Use empty values for anything the text doesn't say.".to_string();
        let hints = text(config, "instructions", "").trim();
        if !hints.is_empty() {
            system = format!("{system}\n\n{hints}");
        }
        let r = complete(&self.0, config, ctx, |model| ChatRequest {
            system: Some(system),
            max_tokens: 8192,
            output: Output::Json(schema),
            ..ChatRequest::new(model, vec![Message::user(source)])
        })
        .await?;
        Ok(out("out", parse_json_reply(&r.text())?))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        ai_policy(config)
    }
}

/// Picks one label for the input.
pub struct Classify(pub Arc<Ai>);

#[async_trait]
impl NodeExecutor for Classify {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let labels: Vec<String> = config["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        if labels.len() < 2 {
            return Err(NodeError::new("add at least two labels"));
        }
        let source = as_text(&input(&inputs));
        let mut system = format!(
            "Classify the user's text with exactly one of these labels: {}. Reply with JSON: {{\"label\": \"...\"}}.",
            labels.join(", ")
        );
        let hints = text(config, "instructions", "").trim();
        if !hints.is_empty() {
            system = format!("{system}\n\n{hints}");
        }
        let schema = json!({
            "type": "object",
            "properties": { "label": { "type": "string", "enum": labels } },
            "required": ["label"],
            "additionalProperties": false,
        });
        let r = complete(&self.0, config, ctx, |model| ChatRequest {
            system: Some(system),
            max_tokens: 1024,
            output: Output::Json(schema),
            ..ChatRequest::new(model, vec![Message::user(source)])
        })
        .await?;
        let reply = r.text();
        let label = parse_json_reply(&reply)
            .ok()
            .and_then(|v| v["label"].as_str().map(str::to_string))
            .unwrap_or_else(|| reply.trim().trim_matches('"').to_string());
        let found = labels
            .iter()
            .find(|l| l.eq_ignore_ascii_case(&label))
            .ok_or_else(|| {
                NodeError(format!("the model answered “{label}”, which isn't a label"))
            })?;
        Ok(out("out", json!(found)))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        ai_policy(config)
    }
}

/// Works on a task in a loop: the model may call the nodes wired to the
/// Tools port, sees what they return, and answers when it's done. It stops
/// at its tool-call and cost limits, and won't call the tools it must ask
/// about first.
pub struct Agent {
    pub ai: Arc<Ai>,
    /// Where attachments may be read from.
    pub fs: FsPolicy,
}

impl Agent {
    pub fn new(ai: Arc<Ai>) -> Self {
        Self {
            ai,
            fs: FsPolicy::default(),
        }
    }

    pub fn with_fs(mut self, fs: FsPolicy) -> Self {
        self.fs = fs;
        self
    }
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentConfig {
    /// A template.
    pub instructions: String,
    pub provider: String,
    pub model: String,
    pub max_steps: u64,
    pub max_tokens: u64,
    /// Tool calls allowed in one run of the node; 0 for no limit.
    pub max_tool_calls: u64,
    /// Estimated USD the node may spend on model calls; 0 for no limit.
    pub max_cost: f64,
    /// Tools that need approval before each call. Until runs can pause
    /// for approval, a call to one fails and the model is told why.
    pub ask_before: Vec<String>,
    /// Files to send with the task: path templates.
    pub attachments: Vec<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            instructions: "Complete the task. Use the tools when they help.".into(),
            provider: "default".into(),
            model: String::new(),
            max_steps: 8,
            max_tokens: 4096,
            max_tool_calls: 20,
            max_cost: 0.0,
            ask_before: Vec::new(),
            attachments: Vec::new(),
        }
    }
}

/// A tool name as the agent sees it, for matching the Ask before list:
/// lowercase, with runs of other characters as one `_`.
fn tool_key(name: &str) -> String {
    let mut key = String::with_capacity(name.len());
    for c in name.trim().to_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() { c } else { '_' };
        if !(c == '_' && key.ends_with('_')) {
            key.push(c);
        }
    }
    key.trim_matches('_').to_string()
}

/// Asks before an agent calls a tool on its Ask before calling list:
/// pauses the agent until someone allows or denies the call. Returns the
/// tool error the model gets when it isn't allowed.
async fn ask(ctx: &NodeContext, name: &str, arg: &Value) -> Option<String> {
    const ALLOW: &str = "Allow";
    const DENY: &str = "Deny";
    let args = serde_json::to_string_pretty(arg).unwrap_or_default();
    // The same call asks with the same key, so an answer given before a
    // restart still applies when the agent makes it again.
    let key = ctx.wait_key(Some(&format!("tool:{name}:{:08x}", fnv(&args))));
    let wait = flow_core::Wait {
        key,
        node: String::new(),
        iteration: None,
        kind: flow_core::WaitKind::Approval,
        message: format!("The agent wants to call `{name}` with:\n\n{args}"),
        options: vec![ALLOW.into(), DENY.into()],
        correlation: None,
        fields: serde_json::Value::Null,
        since: crate::now_ms(),
        deadline: None,
        mini_app: None,
    };
    let answer = ctx.wait(wait).await?;
    if answer.choice.as_deref() == Some(ALLOW) {
        ctx.log(format!("`{name}` allowed (via {})", answer.via));
        return None;
    }
    let why = answer
        .comment
        .filter(|c| !c.trim().is_empty())
        .map(|c| format!(": {c}"))
        .unwrap_or_default();
    ctx.log(format!("`{name}` denied (via {}){why}", answer.via));
    Some(format!(
        "the user didn't allow this call to `{name}`{why}. Don't retry it; carry on without it or say what you need."
    ))
}

/// 32-bit FNV-1a: a hash that stays the same across builds.
fn fnv(s: &str) -> u32 {
    s.bytes()
        .fold(0x811c_9dc5, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// Model spend so far, against the node's limit.
struct Budget {
    limit: f64,
    spent: f64,
}

impl Budget {
    fn add(&mut self, model: &str, usage: flow_ai::Usage) -> Result<(), NodeError> {
        if self.limit <= 0.0 {
            return Ok(());
        }
        self.spent +=
            flow_ai::pricing::estimate_cost(model, usage.input_tokens, usage.output_tokens)
                .unwrap_or_default();
        if self.spent > self.limit {
            return Err(NodeError(format!(
                "stopped after spending about ${:.4}, over this agent's limit of ${} (Max cost)",
                self.spent, self.limit
            )));
        }
        Ok(())
    }
}

fn tool_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "input": {
                "description": "The value the node receives as its input: text, or a JSON object when the node reads fields from it."
            }
        },
        "required": ["input"],
    })
}

#[async_trait]
impl NodeExecutor for Agent {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let task = as_text(&input(&inputs));
        if task.trim().is_empty() {
            return Err(NodeError::new(
                "the task is empty: connect something to Task",
            ));
        }
        let cfg: AgentConfig = crate::config::parse(config)?;
        let (provider, model) = resolve(&self.ai, config)?;
        if cfg.max_cost > 0.0 && flow_ai::pricing::price_per_million(&model).is_none() {
            return Err(NodeError(format!(
                "Max cost is set, but the price of “{model}” isn't known; clear Max cost or pick a listed model"
            )));
        }
        let scope = scope_with_input(&ctx.scope, &inputs);
        let instructions = template::render(&cfg.instructions, &scope)?;
        let max_steps = cfg.max_steps.clamp(1, 50);
        let max_tokens = cfg.max_tokens.clamp(1, 128_000) as u32;
        let ask_before: Vec<String> = cfg.ask_before.iter().map(|t| tool_key(t)).collect();
        let tools: Vec<ToolSpec> = ctx
            .tools
            .iter()
            .map(|t| ToolSpec {
                name: t.name.clone(),
                description: t.description.clone(),
                input_schema: t.input_schema.clone().unwrap_or_else(tool_input_schema),
            })
            .collect();

        let (task, files) = attach(&self.fs, &cfg.attachments, &scope, task, ctx).await?;
        let mut messages = vec![Message::user_with(task, files)];
        let mut budget = Budget {
            limit: cfg.max_cost,
            spent: 0.0,
        };
        let mut calls_made = 0u64;
        let on_delta = |d: Delta| {
            if let Delta::Text(t) = d {
                ctx.token(t);
            }
        };
        for step in 1..=max_steps {
            let req = ChatRequest {
                system: Some(instructions.clone()).filter(|s| !s.trim().is_empty()),
                tools: tools.clone(),
                max_tokens,
                ..ChatRequest::new(model.clone(), messages.clone())
            };
            let r = provider.chat(&req, &on_delta).await.map_err(ai_error)?;
            report_usage(ctx, &req, &r);
            budget.add(&req.model, r.usage)?;
            check_stop(&r)?;
            let calls: Vec<(String, String, Value)> = r
                .message
                .tool_calls()
                .into_iter()
                .map(|(id, name, input)| (id.to_string(), name.to_string(), input.clone()))
                .collect();
            if calls.is_empty() || r.stop != StopReason::ToolUse {
                return Ok(out("out", json!(r.text().trim())));
            }
            calls_made += calls.len() as u64;
            if cfg.max_tool_calls > 0 && calls_made > cfg.max_tool_calls {
                return Err(NodeError(format!(
                    "stopped at {calls_made} tool calls, over this agent's limit of {} (Max tool calls)",
                    cfg.max_tool_calls
                )));
            }
            messages.push(r.message);
            if !r_text_ends_with_newline(&messages) {
                ctx.token("\n");
            }

            // Run this step's tool calls concurrently.
            let runs = calls.iter().map(|(_, name, input)| {
                let tool = ctx.tools.iter().find(|t| &t.name == name).cloned();
                // A tool with its own schema takes the arguments object.
                let arg = match tool.as_ref().map(|t| t.input_schema.is_some()) {
                    Some(true) => input.clone(),
                    _ => input.get("input").cloned().unwrap_or_else(|| input.clone()),
                };
                let needs_approval = ask_before.contains(&tool_key(name));
                ctx.log(format!("step {step} → {name}({})", short(&arg)));
                async move {
                    if needs_approval && let Some(no) = ask(ctx, name, &arg).await {
                        return Err(no);
                    }
                    match tool {
                        Some(t) => (t.call)(arg).await,
                        None => Err(format!("there is no tool named `{name}`")),
                    }
                }
            });
            let results = futures::future::join_all(runs).await;
            let mut parts = Vec::with_capacity(calls.len());
            for ((id, name, _), result) in calls.into_iter().zip(results) {
                let (content, is_error) = match result {
                    Ok(v) => (as_text(&v), false),
                    Err(e) => (e, true),
                };
                ctx.log(format!(
                    "step {step} ← {name}{}: {}",
                    if is_error { " failed" } else { "" },
                    short(&json!(content))
                ));
                parts.push(Part::ToolResult {
                    id,
                    content,
                    is_error,
                });
            }
            messages.push(Message {
                role: Role::User,
                parts,
            });
        }
        Err(NodeError(format!(
            "stopped after {max_steps} steps without a final answer; raise Max steps"
        )))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        ai_policy(config)
    }

    fn tools_port(&self) -> Option<&'static str> {
        Some("tools")
    }
}

/// Whether the last assistant text already ends a line, so streamed text
/// from the next step starts on a fresh one.
fn r_text_ends_with_newline(messages: &[Message]) -> bool {
    messages
        .last()
        .map(|m| m.text())
        .is_none_or(|t| t.is_empty() || t.ends_with('\n'))
}

fn short(v: &Value) -> String {
    let s = match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let s = s.replace('\n', " ");
    if s.chars().count() > 120 {
        format!("{}…", s.chars().take(120).collect::<String>())
    } else {
        s
    }
}

fn attachments_field() -> Value {
    crate::schema::about(
        crate::schema::string_list("Attachments", &[]),
        "Files sent with the prompt: images (PNG, JPEG, GIF, WebP), PDFs or text files. Paths may use templates, e.g. {{ input.path }}.",
    )
}

/// The largest file attached to a model call.
const MAX_ATTACHMENT_BYTES: u64 = 20 * 1024 * 1024;

/// Reads the files `paths` name (templates; empty ones are skipped).
/// Images and PDFs become parts of the message; text files are added to
/// `text` in `<file>` tags. Anything else is refused.
async fn attach(
    fs: &FsPolicy,
    paths: &[String],
    scope: &Value,
    mut text: String,
    ctx: &NodeContext,
) -> Result<(String, Vec<Part>), NodeError> {
    let mut parts = Vec::new();
    for raw in paths {
        let raw = template::render(raw, scope)?;
        if raw.trim().is_empty() {
            continue;
        }
        let path = fs.readable(&raw)?;
        let shown = path.display().to_string();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| shown.clone());
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| NodeError(format!("can't attach {shown}: {e}")))?;
        if !meta.is_file() {
            return Err(NodeError(format!("can't attach {shown}: it isn't a file")));
        }
        if meta.len() > MAX_ATTACHMENT_BYTES {
            return Err(NodeError(format!(
                "can't attach {shown}: it's {} MB, and attachments are limited to 20 MB",
                meta.len() / (1024 * 1024)
            )));
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|e| NodeError(format!("can't attach {shown}: {e}")))?;
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let media_type = match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            "pdf" => Some("application/pdf"),
            _ => None,
        };
        match media_type {
            Some("application/pdf") => parts.push(Part::Document {
                media_type: "application/pdf".into(),
                data: super::http::base64(&bytes),
                name: name.clone(),
            }),
            Some(image) => parts.push(Part::Image {
                media_type: image.into(),
                data: super::http::base64(&bytes),
            }),
            None => {
                let content = String::from_utf8(bytes).map_err(|_| {
                    NodeError(format!(
                        "can't attach {shown}: attach images (PNG, JPEG, GIF, WebP), PDFs or text files"
                    ))
                })?;
                text.push_str(&format!("\n\n<file name=\"{name}\">\n{content}\n</file>"));
            }
        }
        ctx.log(format!("attached {name}"));
    }
    Ok((text, parts))
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![
Builtin::runs(
cfg(
            io(
                def(
                    "ai.prompt",
                    "Prompt",
                    Ai,
                    "Send a prompt to an LLM and stream the reply",
                    "sparkles",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Reply", Text)],
            ),
            vec![
                (
                    "prompt",
                    about(
                        text("Prompt", "{{ input }}", Some("template")),
                        "Use {{ input }} for the incoming value.",
                    ),
                ),
                (
                    "system",
                    text(
                        "System prompt",
                        "You are a helpful assistant.",
                        Some("textarea"),
                    ),
                ),
                ("provider", provider()),
                ("model", model()),
                (
                    "temperature",
                    about(
                        number("Temperature", 0.0, 1.0, 0.7),
                        "OpenAI and Ollama only; Claude models sample at their defaults.",
                    ),
                ),
                ("maxTokens", integer("Max tokens", 1, 128000, 4096)),
                ("attachments", attachments_field()),
            ],
        )
.summary("prompt"),
|deps| Arc::new(Prompt::new(deps.ai.clone()).with_fs(deps.fs.clone())),
),
Builtin::runs(
cfg(
            io(
                def(
                    "ai.agent",
                    "Agent",
                    Ai,
                    "An LLM that can call other nodes as tools",
                    "bot",
                ),
                vec![port("in", "Task", Any)],
                vec![port("out", "Result", Text), port("tools", "Tools", Any)],
            ),
            vec![
                (
                    "instructions",
                    about(
                        text(
                            "Instructions",
                            "Complete the task. Use the tools when they help.",
                            Some("textarea"),
                        ),
                        "Connect nodes to the Tools port to let the agent call them.",
                    ),
                ),
                ("provider", provider()),
                ("model", model()),
                ("maxSteps", integer("Max steps", 1, 50, 8)),
                ("maxTokens", integer("Max tokens", 1, 128000, 4096)),
                (
                    "maxToolCalls",
                    about(
                        integer("Max tool calls", 0, 500, 20),
                        "The agent stops with an error past this many tool calls. 0 for no limit.",
                    ),
                ),
                (
                    "maxCost",
                    about(
                        number("Max cost (USD)", 0.0, 100.0, 0.0),
                        "The agent stops once its model calls cost about this much, by list prices. 0 for no limit.",
                    ),
                ),
                (
                    "askBefore",
                    about(
                        string_list("Ask before calling", &[]),
                        "Tools that need your approval before each call. The run pauses and asks (in Preview, a notification and an approval link); a denied call is reported to the agent as failed.",
                    ),
                ),
                ("attachments", attachments_field()),
            ],
        )
.summary("model"),
|deps| Arc::new(Agent::new(deps.ai.clone()).with_fs(deps.fs.clone())),
),
Builtin::runs(
cfg(
            io(
                def(
                    "ai.classify",
                    "Classify",
                    Ai,
                    "Sort input into one of several labels",
                    "tags",
                ),
                vec![port("in", "Text", Text)],
                vec![port("out", "Label", Text)],
            ),
            vec![
                (
                    "labels",
                    string_list("Labels", &["positive", "neutral", "negative"]),
                ),
                (
                    "instructions",
                    about(
                        text("Instructions", "", Some("textarea")),
                        "Optional: what each label means.",
                    ),
                ),
                ("provider", provider()),
                ("model", model()),
            ],
        )
.summary("model"),
|deps| Arc::new(Classify(deps.ai.clone())),
),
Builtin::runs(
cfg(
            io(
                def(
                    "ai.extract",
                    "Extract",
                    Ai,
                    "Pull structured JSON out of text",
                    "scan-text",
                ),
                vec![port("in", "Text", Text)],
                vec![port("out", "Data", Object)],
            ),
            vec![
                (
                    "schema",
                    about(
                        text(
                            "Output schema",
                            "{\n  \"type\": \"object\",\n  \"properties\": {\n    \"name\": { \"type\": \"string\" },\n    \"topics\": { \"type\": \"array\", \"items\": { \"type\": \"string\" } }\n  }\n}",
                            Some("code"),
                        ),
                        "JSON Schema the reply must match.",
                    ),
                ),
                (
                    "instructions",
                    about(
                        text("Instructions", "", Some("textarea")),
                        "Optional: hints on what to pull out.",
                    ),
                ),
                ("provider", provider()),
                ("model", model()),
            ],
        )
.summary("model"),
|deps| Arc::new(Extract(deps.ai.clone())),
),
Builtin::runs(
cfg(
            io(
                def(
                    "ai.summarize",
                    "Summarize",
                    Ai,
                    "Condense long text",
                    "align-left",
                ),
                vec![port("in", "Text", Text)],
                vec![port("out", "Summary", Text)],
            ),
            vec![
                (
                    "length",
                    choice("Length", &["short", "medium", "long"], "medium"),
                ),
                ("provider", provider()),
                ("model", model()),
            ],
        )
.summary("model"),
|deps| Arc::new(Summarize(deps.ai.clone())),
),
Builtin::runs(
            cfg(
                io(
                    def(
                        "ai.embed",
                        "Embed",
                        Ai,
                        "Turn text into a vector embedding",
                        "binary",
                    ),
                    vec![port("in", "Text", Text)],
                    vec![port("out", "Embedding", Object)],
                ),
                vec![
                    ("provider", about(
                        choice(
                            "Provider",
                            &["default", "openrouter", "anthropic", "openai", "ollama"],
                            "default",
                        ),
                        "“default” follows the model name. OpenAI and Ollama offer embeddings; Anthropic doesn't.",
                    )),
                    (
                        "model",
                        about(
                            suggest(
                                text("Model", "text-embedding-3-small", None),
                                &[
                                    "text-embedding-3-small",
                                    "text-embedding-3-large",
                                    "nomic-embed-text",
                                    "mxbai-embed-large",
                                ],
                            ),
                            "Outputs { vector, model, dims }.",
                        ),
                    ),
                ],
            )
            .summary("model"),
            |deps| Arc::new(Embed(deps.ai.clone())),
        ),
    ]
}

#[cfg(test)]
mod tests;
