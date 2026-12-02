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
use crate::{NodeContext, NodeError, NodeExecutor, Ports, RunPolicy};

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

fn resolve(ai: &Ai, config: &Value) -> Result<(Arc<dyn flow_ai::Provider>, String), NodeError> {
    let provider = ProviderKind::parse(text(config, "provider", "default"));
    ai.resolve(provider, text(config, "model", ""))
        .map_err(ai_error)
}

fn report_usage(ctx: &NodeContext, req: &ChatRequest, r: &ChatResponse) {
    let u = r.usage;
    if u.input_tokens + u.output_tokens > 0 {
        ctx.usage(&req.model, u.input_tokens, u.output_tokens);
    }
}

fn check_stop(r: &ChatResponse) -> Result<(), NodeError> {
    match r.stop {
        StopReason::Refusal => Err(NodeError::new("the model declined this request")),
        StopReason::MaxTokens if r.message.tool_calls().is_empty() && r.text().is_empty() => Err(
            NodeError::new("the reply hit the token limit before any text; raise Max tokens"),
        ),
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

/// Sends a prompt and streams the reply.
pub struct Prompt(pub Arc<Ai>);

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
        let r = complete(&self.0, config, ctx, |model| ChatRequest {
            system: Some(system),
            max_tokens: max_tokens(config, 4096),
            temperature: config["temperature"].as_f64(),
            ..ChatRequest::new(model, vec![Message::user(prompt)])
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
fn parse_json_reply(reply: &str) -> Result<Value, NodeError> {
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
/// Tools port, sees what they return, and answers when it's done.
pub struct Agent(pub Arc<Ai>);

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
        let (provider, model) = resolve(&self.0, config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let instructions = template::render(text(config, "instructions", ""), &scope)?;
        let max_steps = config["maxSteps"].as_u64().unwrap_or(8).clamp(1, 50);
        let tools: Vec<ToolSpec> = ctx
            .tools
            .iter()
            .map(|t| ToolSpec {
                name: t.name.clone(),
                description: t.description.clone(),
                input_schema: t.input_schema.clone().unwrap_or_else(tool_input_schema),
            })
            .collect();

        let mut messages = vec![Message::user(task)];
        let on_delta = |d: Delta| {
            if let Delta::Text(t) = d {
                ctx.token(t);
            }
        };
        for step in 1..=max_steps {
            let req = ChatRequest {
                system: Some(instructions.clone()).filter(|s| !s.trim().is_empty()),
                tools: tools.clone(),
                max_tokens: max_tokens(config, 4096),
                ..ChatRequest::new(model.clone(), messages.clone())
            };
            let r = provider.chat(&req, &on_delta).await.map_err(ai_error)?;
            report_usage(ctx, &req, &r);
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
                ctx.log(format!("step {step} → {name}({})", short(&arg)));
                async move {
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
            ],
        )
.summary("prompt"),
|deps| Arc::new(Prompt(deps.ai.clone())),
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
            ],
        )
.summary("model"),
|deps| Arc::new(Agent(deps.ai.clone())),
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
