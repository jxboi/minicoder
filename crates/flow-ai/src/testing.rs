//! A scripted provider for tests and offline demos: it replays prepared
//! replies, streaming their text word by word, and records each request.

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use crate::{
    AiError, ChatRequest, ChatResponse, Delta, Message, OnDelta, Part, Provider, ProviderKind,
    Role, StopReason, Usage,
};

/// A queued reply, and the stop reason to give it when not the usual one.
type Queued = Result<(Message, Option<StopReason>), AiError>;

#[derive(Default)]
pub struct Scripted {
    replies: Mutex<VecDeque<Queued>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl Scripted {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a text reply.
    pub fn text(self, text: &str) -> Self {
        self.reply(vec![Part::Text(text.into())])
    }

    /// Queues a reply that calls one tool.
    pub fn tool_call(self, id: &str, name: &str, input: Value) -> Self {
        self.reply(vec![Part::ToolUse {
            id: id.into(),
            name: name.into(),
            input,
        }])
    }

    pub fn reply(self, parts: Vec<Part>) -> Self {
        self.replies.lock().unwrap().push_back(Ok((
            Message {
                role: Role::Assistant,
                parts,
            },
            None,
        )));
        self
    }

    /// Queues a text reply that stops at the token limit.
    pub fn truncated(self, text: &str) -> Self {
        self.replies.lock().unwrap().push_back(Ok((
            Message {
                role: Role::Assistant,
                parts: vec![Part::Text(text.into())],
            },
            Some(StopReason::MaxTokens),
        )));
        self
    }

    pub fn error(self, error: AiError) -> Self {
        self.replies.lock().unwrap().push_back(Err(error));
        self
    }

    /// Every request received so far.
    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl Provider for Scripted {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
    }

    async fn chat(
        &self,
        req: &ChatRequest,
        on_delta: OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        self.requests.lock().unwrap().push(req.clone());
        let next = self.replies.lock().unwrap().pop_front();
        let (message, stop) =
            next.unwrap_or_else(|| Err(AiError::Protocol("no scripted reply left".into())))?;
        for part in &message.parts {
            match part {
                Part::Text(text) => {
                    for word in text.split_inclusive(' ') {
                        on_delta(Delta::Text(word.into()));
                    }
                }
                Part::ToolUse { name, .. } => on_delta(Delta::ToolCall(name.clone())),
                _ => {}
            }
        }
        let stop = stop.unwrap_or(if message.tool_calls().is_empty() {
            StopReason::EndTurn
        } else {
            StopReason::ToolUse
        });
        let output_tokens = message.text().split_whitespace().count() as u64;
        Ok(ChatResponse {
            message,
            stop,
            cost: None,
            usage: Usage {
                input_tokens: 10,
                output_tokens,
            },
        })
    }
}

/// A deterministic, offline embedder for tests and demos: each word
/// (lowercased, common words dropped) adds 1 to one of [`HashEmbedder::DIMS`]
/// slots picked by its hash, so texts that share words score close. Chat
/// isn't offered.
#[derive(Debug, Default, Clone, Copy)]
pub struct HashEmbedder;

impl HashEmbedder {
    pub const DIMS: usize = 256;

    const COMMON: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "by", "do", "for", "from", "how", "i", "in",
        "is", "it", "my", "of", "on", "or", "the", "to", "was", "we", "what", "when", "where",
        "which", "who", "with", "you",
    ];

    pub fn vector(text: &str) -> Vec<f64> {
        let mut v = vec![0.0; Self::DIMS];
        let lower = text.to_lowercase();
        for word in lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty() && !Self::COMMON.contains(w))
        {
            // FNV-1a, so slots don't change between Rust versions.
            let hash = word.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
            v[(hash % Self::DIMS as u64) as usize] += 1.0;
        }
        v
    }
}

#[async_trait]
impl Provider for HashEmbedder {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Ollama
    }

    async fn chat(
        &self,
        _req: &ChatRequest,
        _on_delta: OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        Err(AiError::Protocol("the hash embedder only embeds".into()))
    }

    async fn embed(&self, model: &str, input: &str) -> Result<crate::Embedding, AiError> {
        Ok(crate::Embedding {
            vector: Self::vector(input),
            model: model.to_string(),
            usage: Usage::default(),
        })
    }
}
