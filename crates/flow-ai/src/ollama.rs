//! Local models through Ollama (`POST /api/chat`, newline-delimited JSON).

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::stream::{LineDecoder, post, read_body};
use crate::{
    AiError, ChatRequest, ChatResponse, Delta, Embedding, Message, OnDelta, Output, Part, Provider,
    ProviderKind, Role, StopReason, Usage,
};

pub const DEFAULT_URL: &str = "http://localhost:11434";
const NAME: &str = "Ollama";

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
}

pub(crate) fn body(req: &ChatRequest) -> Value {
    let mut options = json!({ "num_predict": req.max_tokens });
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
        let response = self.post("/api/chat", &body(req)).await?;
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
