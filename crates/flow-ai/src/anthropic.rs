//! Claude through the Messages API (`POST /v1/messages`, streamed as SSE).

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::stream::{SseDecoder, SseEvent, post, read_body};
use crate::{
    AiError, ChatRequest, ChatResponse, Delta, Message, OnDelta, Output, Part, Provider,
    ProviderKind, Role, StopReason, Usage,
};

pub const DEFAULT_URL: &str = "https://api.anthropic.com";
const VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const NAME: &str = "Anthropic";

pub struct Anthropic {
    http: reqwest::Client,
    base_url: String,
    key: String,
}

impl Anthropic {
    pub fn new(http: reqwest::Client, base_url: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            http,
            base_url: base_url.into(),
            key: key.into(),
        }
    }
}

/// Models that take the server-side refusal fallback (`fallbacks: "default"`).
fn takes_fallbacks(model: &str) -> bool {
    model.starts_with("claude-opus-5-5")
        || model.starts_with("claude-sonnet-5-5")
        || model.starts_with("claude-fable-5")
}

pub(crate) fn body(req: &ChatRequest) -> Value {
    let messages: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            let content: Vec<Value> = m
                .parts
                .iter()
                .map(|p| match p {
                    Part::Text(text) => json!({ "type": "text", "text": text }),
                    Part::ToolUse { id, name, input } => {
                        json!({ "type": "tool_use", "id": id, "name": name, "input": input })
                    }
                    Part::ToolResult {
                        id,
                        content,
                        is_error,
                    } => json!({
                        "type": "tool_result",
                        "tool_use_id": id,
                        "content": content,
                        "is_error": is_error,
                    }),
                    Part::Opaque(block) => block.clone(),
                    Part::Image { media_type, data } => json!({
                        "type": "image",
                        "source": { "type": "base64", "media_type": media_type, "data": data },
                    }),
                    Part::Document {
                        media_type,
                        data,
                        name,
                    } => json!({
                        "type": "document",
                        "source": { "type": "base64", "media_type": media_type, "data": data },
                        "title": name,
                    }),
                })
                .collect();
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            json!({ "role": role, "content": content })
        })
        .collect();
    let mut body = json!({
        "model": req.model,
        "max_tokens": req.max_tokens,
        "stream": true,
        "messages": messages,
    });
    if let Some(system) = req.system.as_deref().filter(|s| !s.trim().is_empty()) {
        body["system"] = json!(system);
    }
    if !req.tools.is_empty() {
        body["tools"] = req
            .tools
            .iter()
            .map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema }))
            .collect();
    }
    if let Output::Json(schema) = &req.output {
        body["output_config"] = json!({ "format": { "type": "json_schema", "schema": schema } });
    }
    if takes_fallbacks(&req.model) {
        body["fallbacks"] = json!("default");
    }
    body
}

enum Block {
    Text(String),
    Tool {
        id: String,
        name: String,
        json: String,
    },
    Other(Value),
}

/// Builds the reply from the event stream, block by block.
#[derive(Default)]
pub(crate) struct Decoder {
    blocks: Vec<(usize, Block)>,
    stop: Option<String>,
    usage: Usage,
}

impl Decoder {
    fn block(&mut self, index: usize) -> Option<&mut Block> {
        self.blocks
            .iter_mut()
            .find(|(i, _)| *i == index)
            .map(|(_, b)| b)
    }

    pub fn event(&mut self, ev: &SseEvent, on_delta: OnDelta) -> Result<(), AiError> {
        let v: Value = serde_json::from_str(&ev.data)
            .map_err(|e| AiError::Protocol(format!("Anthropic sent bad JSON: {e}")))?;
        let index = v["index"].as_u64().unwrap_or(0) as usize;
        match v["type"].as_str().unwrap_or_default() {
            "message_start" => {
                let u = &v["message"]["usage"];
                self.usage.input_tokens = u["input_tokens"].as_u64().unwrap_or(0)
                    + u["cache_read_input_tokens"].as_u64().unwrap_or(0)
                    + u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
            }
            "content_block_start" => {
                let b = &v["content_block"];
                let block = match b["type"].as_str() {
                    Some("text") => Block::Text(b["text"].as_str().unwrap_or("").into()),
                    Some("tool_use") => {
                        let name = b["name"].as_str().unwrap_or("").to_string();
                        on_delta(Delta::ToolCall(name.clone()));
                        Block::Tool {
                            id: b["id"].as_str().unwrap_or("").into(),
                            name,
                            json: String::new(),
                        }
                    }
                    // Thinking and anything newer: replayed as received.
                    _ => Block::Other(b.clone()),
                };
                self.blocks.push((index, block));
            }
            "content_block_delta" => {
                let d = &v["delta"];
                match (self.block(index), d["type"].as_str()) {
                    (Some(Block::Text(text)), Some("text_delta")) => {
                        let chunk = d["text"].as_str().unwrap_or("");
                        text.push_str(chunk);
                        on_delta(Delta::Text(chunk.into()));
                    }
                    (Some(Block::Tool { json, .. }), Some("input_json_delta")) => {
                        json.push_str(d["partial_json"].as_str().unwrap_or(""));
                    }
                    (Some(Block::Other(raw)), Some("thinking_delta")) => {
                        append(raw, "thinking", d["thinking"].as_str());
                    }
                    (Some(Block::Other(raw)), Some("signature_delta")) => {
                        append(raw, "signature", d["signature"].as_str());
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(s) = v["delta"]["stop_reason"].as_str() {
                    self.stop = Some(s.into());
                }
                if let Some(n) = v["usage"]["output_tokens"].as_u64() {
                    self.usage.output_tokens = n;
                }
            }
            "error" => {
                return Err(AiError::Http {
                    provider: NAME,
                    status: 500,
                    message: v["error"]["message"]
                        .as_str()
                        .unwrap_or("stream error")
                        .into(),
                });
            }
            _ => {}
        }
        Ok(())
    }

    pub fn finish(self) -> Result<ChatResponse, AiError> {
        let mut parts = Vec::with_capacity(self.blocks.len());
        for (_, b) in self.blocks {
            parts.push(match b {
                Block::Text(t) => Part::Text(t),
                Block::Tool { id, name, json } => Part::ToolUse {
                    input: if json.trim().is_empty() {
                        json!({})
                    } else {
                        serde_json::from_str(&json).map_err(|e| {
                            AiError::Protocol(format!("bad input for tool `{name}`: {e}"))
                        })?
                    },
                    id,
                    name,
                },
                Block::Other(raw) => Part::Opaque(raw),
            });
        }
        let Some(stop) = self.stop else {
            return Err(AiError::Protocol("Anthropic's reply ended early".into()));
        };
        Ok(ChatResponse {
            message: Message {
                role: Role::Assistant,
                parts,
            },
            stop: StopReason::parse(&stop),
            cost: None,
            usage: self.usage,
        })
    }
}

fn append(raw: &mut Value, key: &str, chunk: Option<&str>) {
    if let Some(chunk) = chunk {
        let prev = raw[key].as_str().unwrap_or("").to_string();
        raw[key] = json!(prev + chunk);
    }
}

#[async_trait]
impl Provider for Anthropic {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
    }

    async fn chat(
        &self,
        req: &ChatRequest,
        on_delta: OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        req.check_attachments(ProviderKind::Anthropic)?;
        let body = body(req);
        let mut request = self
            .http
            .post(format!(
                "{}/v1/messages",
                self.base_url.trim_end_matches('/')
            ))
            .header("x-api-key", &self.key)
            .header("anthropic-version", VERSION);
        if body.get("fallbacks").is_some() {
            request = request.header("anthropic-beta", FALLBACK_BETA);
        }
        let response = post(NAME, request, &body).await?;
        let mut sse = SseDecoder::default();
        let mut decoder = Decoder::default();
        read_body(NAME, response, |chunk| {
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
