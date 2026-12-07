//! Local models through Ollama (`POST /api/chat`, newline-delimited JSON).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::stream::{LineDecoder, post, read_body};
use crate::{
    AiError, ChatRequest, ChatResponse, Delta, Embedding, Message, OnDelta, Output, Part, Provider,
    ProviderKind, Role, StopReason, Usage,
};

pub const DEFAULT_URL: &str = "http://localhost:11434";
const NAME: &str = "Ollama";

/// The smallest context window Ollama gives a model by default (its log
/// says `limit=2048`). A request that fits runs as the server is set up;
/// a bigger one asks for a window that holds it, or Ollama silently drops
/// the start of the prompt.
const DEFAULT_CONTEXT: u64 = 2048;

/// Each model's longest context, from `/api/show`, by server and model.
static MODEL_CONTEXT: LazyLock<Mutex<HashMap<(String, String), u64>>> =
    LazyLock::new(Default::default);

/// A generous count of the request's prompt tokens: about one per three
/// bytes of text (so one per CJK character), tool and reply schemas
/// included, and a flat amount per picture.
pub(crate) fn prompt_tokens(req: &ChatRequest) -> u64 {
    let mut bytes = req.system.as_ref().map_or(0, String::len);
    let mut images = 0;
    for part in req.messages.iter().flat_map(|m| &m.parts) {
        bytes += match part {
            Part::Text(t) => t.len(),
            Part::ToolUse { name, input, .. } => name.len() + input.to_string().len(),
            Part::ToolResult { content, .. } => content.len(),
            Part::Image { .. } => {
                images += 1;
                0
            }
            _ => 0,
        } + 8;
    }
    if !req.tools.is_empty() {
        bytes += json!(crate::openai::tools(req)).to_string().len();
    }
    if let Output::Json(schema) = &req.output {
        bytes += schema.to_string().len();
    }
    (bytes as u64).div_ceil(3) + images * 1024
}

/// The context window to ask for: `None` when the default holds the prompt
/// and a usual reply, else the next power of two that does, at most the
/// model's own limit. A request too big for the model is refused before
/// anything is generated.
pub(crate) fn context_window(
    req: &ChatRequest,
    model_limit: Option<u64>,
) -> Result<Option<u64>, AiError> {
    let prompt = prompt_tokens(req);
    let reply = u64::from(req.max_tokens);
    // A short chat with the usual reply cap keeps the server's own window
    // (and the loaded model): most replies end well before the cap.
    if prompt + reply.min(1024) <= DEFAULT_CONTEXT {
        return Ok(None);
    }
    let want = (prompt + reply).next_power_of_two();
    match model_limit {
        Some(limit) if prompt >= limit => Err(AiError::Protocol(format!(
            "This request is about {prompt} tokens, but {} reads at most {limit}, so Ollama would cut most of it off. Pick a model with a longer context in Settings → AI providers, or use another provider",
            req.model
        ))),
        Some(limit) => Ok(Some(want.min(limit))),
        None => Ok(Some(want)),
    }
}

/// `model_info.<arch>.context_length` from an `/api/show` reply.
pub(crate) fn context_length(show: &Value) -> Option<u64> {
    show["model_info"]
        .as_object()?
        .iter()
        .find(|(k, _)| k.ends_with(".context_length"))
        .and_then(|(_, v)| v.as_u64())
}

pub struct Ollama {
    http: reqwest::Client,
    base_url: String,
}

impl Ollama {
    pub fn new(http: reqwest::Client, base_url: impl Into<String>) -> Self {
        Self {
            http,
            base_url: base_url.into(),
        }
    }

    async fn post(&self, path: &str, body: &Value) -> Result<reqwest::Response, AiError> {
        let request = self
            .http
            .post(format!("{}{path}", self.base_url.trim_end_matches('/')));
        post(NAME, request, body).await.map_err(|e| match e {
            AiError::Network { provider, message } => AiError::Network {
                provider,
                message: format!("{message}. Is Ollama running at {}?", self.base_url),
            },
            other => other,
        })
    }

    /// The model's longest context, asked once per server and model. `None`
    /// when Ollama doesn't say (the chat then reports any real failure).
    async fn model_context(&self, model: &str) -> Option<u64> {
        let key = (self.base_url.clone(), model.to_string());
        if let Some(n) = MODEL_CONTEXT.lock().ok()?.get(&key) {
            return Some(*n);
        }
        let show: Value = self
            .post("/api/show", &json!({ "model": model }))
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let n = context_length(&show)?;
        MODEL_CONTEXT.lock().ok()?.insert(key, n);
        Some(n)
    }
}

pub(crate) fn body(req: &ChatRequest, num_ctx: Option<u64>) -> Value {
    let mut options = json!({ "num_predict": req.max_tokens });
    if let Some(n) = num_ctx {
        options["num_ctx"] = json!(n);
    }
    if let Some(t) = req.temperature {
        options["temperature"] = json!(t);
    }
    let mut body = json!({
        "model": req.model,
        "stream": true,
        "messages": crate::openai::messages(req, false),
        "options": options,
    });
    if !req.tools.is_empty() {
        body["tools"] = json!(crate::openai::tools(req));
    }
    if let Output::Json(schema) = &req.output {
        body["format"] = schema.clone();
    }
    body
}

#[derive(Default)]
pub(crate) struct Decoder {
    text: String,
    calls: Vec<Part>,
    stop: Option<String>,
    usage: Usage,
}

impl Decoder {
    pub fn line(&mut self, line: &str, on_delta: OnDelta) -> Result<(), AiError> {
        if line.trim().is_empty() {
            return Ok(());
        }
        let v: Value = serde_json::from_str(line)
            .map_err(|e| AiError::Protocol(format!("Ollama sent bad JSON: {e}")))?;
        if let Some(message) = v["error"].as_str() {
            return Err(AiError::Http {
                provider: NAME,
                status: 500,
                message: message.into(),
            });
        }
        let m = &v["message"];
        if let Some(chunk) = m["content"].as_str().filter(|c| !c.is_empty()) {
            self.text.push_str(chunk);
            on_delta(Delta::Text(chunk.into()));
        }
        for tc in m["tool_calls"].as_array().into_iter().flatten() {
            let name = tc["function"]["name"].as_str().unwrap_or("").to_string();
            on_delta(Delta::ToolCall(name.clone()));
            let input = match &tc["function"]["arguments"] {
                Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                Value::Null => json!({}),
                other => other.clone(),
            };
            let id = tc["id"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{}", self.calls.len() + 1));
            self.calls.push(Part::ToolUse { id, name, input });
        }
        if v["done"].as_bool() == Some(true) {
            self.stop = Some(v["done_reason"].as_str().unwrap_or("stop").into());
            self.usage.input_tokens = v["prompt_eval_count"].as_u64().unwrap_or(0);
            self.usage.output_tokens = v["eval_count"].as_u64().unwrap_or(0);
        }
        Ok(())
    }

    pub fn finish(self) -> Result<ChatResponse, AiError> {
        let Some(stop) = self.stop else {
            return Err(AiError::Protocol("Ollama's reply ended early".into()));
        };
        let has_calls = !self.calls.is_empty();
        let mut parts = Vec::new();
        if !self.text.is_empty() {
            parts.push(Part::Text(self.text));
        }
        parts.extend(self.calls);
        Ok(ChatResponse {
            message: Message {
                role: Role::Assistant,
                parts,
            },
            // Ollama reports "stop" even when it called tools.
            stop: if has_calls {
                StopReason::ToolUse
            } else {
                StopReason::parse(&stop)
            },
            cost: None,
            usage: self.usage,
        })
    }
}

#[async_trait]
impl Provider for Ollama {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Ollama
    }

    /// `POST /api/embed`, one input.
    async fn embed(&self, model: &str, input: &str) -> Result<Embedding, AiError> {
        let response = self
            .post("/api/embed", &json!({ "model": model, "input": input }))
            .await?;
        let reply: Value = response
            .json()
            .await
            .map_err(|e| AiError::Protocol(format!("Ollama sent bad JSON: {e}")))?;
        Embedding::parse(
            NAME,
            &reply["embeddings"][0],
            reply["model"].as_str().unwrap_or(model),
            Usage {
                input_tokens: reply["prompt_eval_count"].as_u64().unwrap_or(0),
                output_tokens: 0,
            },
        )
    }

    async fn chat(
        &self,
        req: &ChatRequest,
        on_delta: OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        req.check_attachments(ProviderKind::Ollama)?;
        let num_ctx = match context_window(req, None)? {
            None => None,
            Some(_) => context_window(req, self.model_context(&req.model).await)?,
        };
        let response = self.post("/api/chat", &body(req, num_ctx)).await?;
        let mut lines = LineDecoder::default();
        let mut decoder = Decoder::default();
        read_body(NAME, response, |chunk| {
            for line in lines.push(chunk) {
                decoder.line(&line, on_delta)?;
            }
            Ok(())
        })
        .await?;
        if let Some(rest) = lines.finish() {
            decoder.line(&rest, on_delta)?;
        }
        decoder.finish()
    }
}
