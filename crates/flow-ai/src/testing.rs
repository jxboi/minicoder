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

#[derive(Default)]
pub struct Scripted {
    replies: Mutex<VecDeque<Result<Message, AiError>>>,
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
        self.replies.lock().unwrap().push_back(Ok(Message {
            role: Role::Assistant,
            parts,
        }));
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
        let message =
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
        let stop = if message.tool_calls().is_empty() {
            StopReason::EndTurn
        } else {
            StopReason::ToolUse
        };
        let output_tokens = message.text().split_whitespace().count() as u64;
        Ok(ChatResponse {
            message,
            stop,
            usage: Usage {
                input_tokens: 10,
                output_tokens,
            },
        })
    }
}
