//! OpenAI, and OpenRouter (which speaks the same protocol), through Chat
//! Completions (`POST /v1/chat/completions`, SSE).

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::stream::{SseDecoder, SseEvent, post, read_body};
use crate::{
    AiError, ChatRequest, ChatResponse, Delta, Embedding, Message, OnDelta, Output, Part, Provider,
    ProviderKind, Role, StopReason, Usage,
};

pub const DEFAULT_URL: &str = "https://api.openai.com";
pub const OPENROUTER_URL: &str = "https://openrouter.ai/api";

pub struct OpenAi {
    kind: ProviderKind,
    http: reqwest::Client,
    base_url: String,
    key: String,
    price_ceiling: Option<(f64, f64)>,
}

impl OpenAi {
    pub fn new(http: reqwest::Client, base_url: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            kind: ProviderKind::Openai,
            http,
            base_url: base_url.into(),
            key: key.into(),
            price_ceiling: None,
        }
    }

    /// OpenRouter: one key for many vendors' models (`vendor/model` ids).
    pub fn openrouter(
        http: reqwest::Client,
        base_url: impl Into<String>,
        key: impl Into<String>,
    ) -> Self {
        Self {
            kind: ProviderKind::Openrouter,
            ..Self::new(http, base_url, key)
        }
    }

    /// Limit OpenRouter routing to these USD-per-million-token rates and
    /// providers without flat request fees.
    pub fn with_price_ceiling(mut self, prompt: f64, completion: f64) -> Self {
        self.price_ceiling = Some((prompt, completion));
        self
    }
}

/// A user message's content in the Chat Completions shape: its text, or
/// with attachments a list of text, image and file parts. Ollama takes
/// images as a separate `images` list instead, and no files.
fn user_message(m: &Message, ollama: bool) -> Option<Value> {
    let text = m.text();
    let attachments: Vec<&Part> = m.parts.iter().filter(|p| p.is_attachment()).collect();
    if attachments.is_empty() {
        return (!text.is_empty()).then(|| json!({ "role": "user", "content": text }));
    }
    if ollama {
        let images: Vec<&str> = attachments
            .iter()
            .filter_map(|p| match p {
                Part::Image { data, .. } => Some(data.as_str()),
                _ => None,
            })
            .collect();
        return Some(json!({ "role": "user", "content": text, "images": images }));
    }
    let mut content = Vec::new();
    if !text.is_empty() {
        content.push(json!({ "type": "text", "text": text }));
    }
    for p in attachments {
        match p {
            Part::Image { media_type, data } => content.push(json!({
                "type": "image_url",
                "image_url": { "url": format!("data:{media_type};base64,{data}") },
            })),
            Part::Document {
                media_type,
                data,
                name,
            } => content.push(json!({
                "type": "file",
                "file": { "filename": name, "file_data": format!("data:{media_type};base64,{data}") },
            })),
            _ => {}
        }
    }
    Some(json!({ "role": "user", "content": content }))
}

/// Messages in the Chat Completions shape, shared with Ollama (which
/// takes tool arguments as objects rather than strings).
pub(crate) fn messages(req: &ChatRequest, arguments_as_string: bool) -> Vec<Value> {
    let ollama = !arguments_as_string;
    let mut out = Vec::new();
    if let Some(system) = req.system.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push(json!({ "role": "system", "content": system }));
    }
    for m in &req.messages {
        let text = m.text();
        match m.role {
            Role::User => {
                for p in &m.parts {
                    if let Part::ToolResult { id, content, .. } = p {
                        let name = tool_name_for(req, id);
                        out.push(json!({ "role": "tool", "tool_call_id": id, "tool_name": name, "content": content }));
                    }
                }
                out.extend(user_message(m, ollama));
            }
            Role::Assistant => {
                let calls: Vec<Value> = m
                    .tool_calls()
                    .into_iter()
                    .map(|(id, name, input)| {
                        let arguments = if arguments_as_string {
                            json!(input.to_string())
                        } else {
                            input.clone()
                        };
                        json!({ "id": id, "type": "function", "function": { "name": name, "arguments": arguments } })
                    })
                    .collect();
                let mut msg = json!({ "role": "assistant", "content": text });
                if !calls.is_empty() {
                    msg["tool_calls"] = json!(calls);
                }
                out.push(msg);
            }
        }
    }
    out
}

fn tool_name_for<'a>(req: &'a ChatRequest, id: &str) -> &'a str {
    req.messages
        .iter()
        .flat_map(|m| m.tool_calls())
        .find(|(call, ..)| *call == id)
        .map(|(_, name, _)| name)
        .unwrap_or("")
}

pub(crate) fn tools(req: &ChatRequest) -> Vec<Value> {
    req.tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": { "name": t.name, "description": t.description, "parameters": t.input_schema },
            })
        })
        .collect()
}

pub(crate) fn body(req: &ChatRequest, kind: ProviderKind) -> Value {
    let mut body = json!({
        "model": req.model,
        "stream": true,
        "stream_options": { "include_usage": true },
        "messages": messages(req, true),
    });
    // OpenAI renamed the limit; OpenRouter takes the original name.
    let limit = if kind == ProviderKind::Openrouter {
        "max_tokens"
    } else {
        "max_completion_tokens"
    };
    body[limit] = json!(req.max_tokens);
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if !req.tools.is_empty() {
        body["tools"] = json!(tools(req));
    }
    if let Output::Json(schema) = &req.output {
        body["response_format"] = json!({
            "type": "json_schema",
            "json_schema": { "name": "output", "schema": schema, "strict": true },
        });
    }
    body
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
}

pub(crate) struct Decoder {
    provider: &'static str,
    text: String,
    calls: Vec<(u64, Call)>,
    stop: Option<String>,
    usage: Usage,
    cost: Option<f64>,
}

impl Decoder {
    pub fn new(kind: ProviderKind) -> Self {
        Self {
            provider: kind.label(),
            text: String::new(),
            calls: Vec::new(),
            stop: None,
            usage: Usage::default(),
            cost: None,
        }
    }

    pub fn event(&mut self, ev: &SseEvent, on_delta: OnDelta) -> Result<(), AiError> {
        if ev.data.trim() == "[DONE]" {
            return Ok(());
        }
        let v: Value = serde_json::from_str(&ev.data)
            .map_err(|e| AiError::Protocol(format!("{} sent bad JSON: {e}", self.provider)))?;
        if let Some(message) = v["error"]["message"].as_str() {
            return Err(AiError::Http {
                provider: self.provider,
                status: 500,
                message: message.into(),
            });
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage.input_tokens = u["prompt_tokens"].as_u64().unwrap_or(0);
            self.usage.output_tokens = u["completion_tokens"].as_u64().unwrap_or(0);
            if let Some(cost) = u["cost"].as_f64().filter(|c| c.is_finite() && *c >= 0.0) {
                self.cost = Some(cost);
            }
        }
        for choice in v["choices"].as_array().into_iter().flatten() {
            let d = &choice["delta"];
            if let Some(chunk) = d["content"].as_str().filter(|c| !c.is_empty()) {
                self.text.push_str(chunk);
                on_delta(Delta::Text(chunk.into()));
            }
            if let Some(refusal) = d["refusal"].as_str().filter(|c| !c.is_empty()) {
                self.text.push_str(refusal);
                self.stop = Some("refusal".into());
            }
            for tc in d["tool_calls"].as_array().into_iter().flatten() {
                let index = tc["index"].as_u64().unwrap_or(0);
                if !self.calls.iter().any(|(i, _)| *i == index) {
                    self.calls.push((index, Call::default()));
                }
                let call = &mut self
                    .calls
                    .iter_mut()
                    .find(|(i, _)| *i == index)
                    .expect("inserted")
                    .1;
                if let Some(id) = tc["id"].as_str() {
                    call.id = id.into();
                }
                if let Some(name) = tc["function"]["name"].as_str() {
                    call.name.push_str(name);
                    on_delta(Delta::ToolCall(call.name.clone()));
                }
                if let Some(args) = tc["function"]["arguments"].as_str() {
                    call.arguments.push_str(args);
                }
            }
            if let Some(reason) = choice["finish_reason"].as_str() {
                if self.stop.as_deref() != Some("refusal") {
                    self.stop = Some(reason.into());
                }
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Result<ChatResponse, AiError> {
        let Some(stop) = self.stop else {
            return Err(AiError::Protocol(format!(
                "{}'s reply ended early",
                self.provider
            )));
        };
        let mut parts = Vec::new();
        if !self.text.is_empty() {
            parts.push(Part::Text(self.text));
        }
        for (_, c) in self.calls {
            let input = if c.arguments.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&c.arguments).map_err(|e| {
                    AiError::Protocol(format!("bad arguments for tool `{}`: {e}", c.name))
                })?
            };
            parts.push(Part::ToolUse {
                id: c.id,
                name: c.name,
                input,
            });
        }
        Ok(ChatResponse {
            message: Message {
                role: Role::Assistant,
                parts,
            },
            stop: StopReason::parse(&stop),
            usage: self.usage,
            cost: self.cost,
        })
    }
}

#[async_trait]
impl Provider for OpenAi {
    fn kind(&self) -> ProviderKind {
        self.kind
    }

    /// `POST /v1/embeddings`, one input.
    async fn embed(&self, model: &str, input: &str) -> Result<Embedding, AiError> {
        let name = self.kind.label();
        let request = self
            .http
            .post(format!(
                "{}/v1/embeddings",
                self.base_url.trim_end_matches('/')
            ))
            .bearer_auth(&self.key);
        let body = json!({ "model": model, "input": input });
        let response = post(name, request, &body).await?;
        let reply: Value = response
            .json()
            .await
            .map_err(|e| AiError::Protocol(format!("{name} sent bad JSON: {e}")))?;
        Embedding::parse(
            name,
            &reply["data"][0]["embedding"],
            reply["model"].as_str().unwrap_or(model),
            Usage {
                input_tokens: reply["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
                output_tokens: 0,
            },
        )
    }

    async fn chat(
        &self,
        req: &ChatRequest,
        on_delta: OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        req.check_attachments(self.kind)?;
        let name = self.kind.label();
        let mut request = self
            .http
            .post(format!(
                "{}/v1/chat/completions",
                self.base_url.trim_end_matches('/')
            ))
            .bearer_auth(&self.key);
        let mut body = body(req, self.kind);
        if self.kind == ProviderKind::Openrouter {
            if let Some((prompt, completion)) = self.price_ceiling {
                body["provider"] = json!({
                    "require_parameters": true,
                    "max_price": { "prompt": prompt, "completion": completion, "request": 0 },
                });
            }
            // App attribution on OpenRouter's dashboard.
            request = request.header("X-Title", "Minicoder");
        }
        let response = post(name, request, &body).await?;
        let mut sse = SseDecoder::default();
        let mut decoder = Decoder::new(self.kind);
        read_body(name, response, |chunk| {
            for ev in sse.push(chunk) {
                decoder.event(&ev, on_delta)?;
            }
            Ok(())
        })
        .await?;
        for ev in sse.finish() {
            decoder.event(&ev, on_delta)?;
        }
        decoder.finish()
    }
}
