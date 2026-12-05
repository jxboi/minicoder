use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// Where a model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ProviderKind {
    Openrouter,
    Anthropic,
    Openai,
    Ollama,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 4] = [
        Self::Openrouter,
        Self::Anthropic,
        Self::Openai,
        Self::Ollama,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Openrouter => "openrouter",
            Self::Anthropic => "anthropic",
            Self::Openai => "openai",
            Self::Ollama => "ollama",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Openrouter => "OpenRouter",
            Self::Anthropic => "Anthropic",
            Self::Openai => "OpenAI",
            Self::Ollama => "Ollama",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == s)
    }

    /// Local Ollama needs no key.
    pub fn needs_key(self) -> bool {
        self != Self::Ollama
    }

    /// The provider a model name belongs to, when the name says so.
    pub fn for_model(model: &str) -> Option<Self> {
        let m = model.trim().to_ascii_lowercase();
        // OpenRouter ids name the vendor: `anthropic/claude-sonnet-5.5`.
        if m.contains('/') {
            Some(Self::Openrouter)
        } else if m.starts_with("claude-") {
            Some(Self::Anthropic)
        } else if m.starts_with("gpt-")
            || m.starts_with("text-embedding-")
            || m.starts_with("chatgpt-")
            || (m.starts_with('o') && m[1..].starts_with(|c: char| c.is_ascii_digit()))
        {
            Some(Self::Openai)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

/// One piece of a message.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    /// The model asks to run a tool.
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    /// What a tool returned, sent back in a user message.
    ToolResult {
        id: String,
        content: String,
        is_error: bool,
    },
    /// A provider-specific block (e.g. Claude's thinking blocks) that must
    /// be sent back unchanged on the next turn. Other providers skip it.
    Opaque(Value),
    /// A picture for the model to look at, in a user message.
    Image {
        /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
        media_type: String,
        /// The file's bytes, base64-encoded.
        data: String,
    },
    /// A document for the model to read, in a user message: a PDF.
    Document {
        media_type: String,
        /// The file's bytes, base64-encoded.
        data: String,
        /// The file name, shown to the model.
        name: String,
    },
}

/// Image types every provider that takes images accepts.
pub const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

impl Part {
    /// Whether this is an attached file (an image or a document).
    pub fn is_attachment(&self) -> bool {
        matches!(self, Part::Image { .. } | Part::Document { .. })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

impl Message {
    /// A user message with `text` followed by `attachments`.
    pub fn user_with(text: impl Into<String>, attachments: Vec<Part>) -> Self {
        let mut parts = vec![Part::Text(text.into())];
        parts.extend(attachments);
        Self {
            role: Role::User,
            parts,
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            parts: vec![Part::Text(text.into())],
        }
    }

    /// The text parts, joined.
    pub fn text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    /// `(id, name, input)` for each tool the model asked to run.
    pub fn tool_calls(&self) -> Vec<(&str, &str, &Value)> {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::ToolUse { id, name, input } => Some((id.as_str(), name.as_str(), input)),
                _ => None,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    /// `^[a-zA-Z0-9_-]{1,64}$`
    pub name: String,
    pub description: String,
    /// JSON Schema of the tool's input object.
    pub input_schema: Value,
}

/// What shape the reply must take.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Output {
    #[default]
    Text,
    /// JSON matching this schema (structured output).
    Json(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub system: Option<String>,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: u32,
    /// Honoured by OpenAI and Ollama. Current Claude models only sample at
    /// their defaults, so Anthropic requests leave it out.
    pub temperature: Option<f64>,
    pub output: Output,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            model: model.into(),
            system: None,
            messages,
            tools: Vec::new(),
            max_tokens: 4096,
            temperature: None,
            output: Output::Text,
        }
    }
}

impl ChatRequest {
    /// Refuses attachments `provider` can't take, with a message that says
    /// what would work. Providers call this before sending.
    pub fn check_attachments(&self, provider: ProviderKind) -> Result<(), AiError> {
        for part in self.messages.iter().flat_map(|m| &m.parts) {
            match part {
                Part::Image { media_type, .. } if !IMAGE_TYPES.contains(&media_type.as_str()) => {
                    return Err(AiError::Protocol(format!(
                        "models can't read {media_type} images; use PNG, JPEG, GIF or WebP"
                    )));
                }
                Part::Document {
                    media_type, name, ..
                } => {
                    if provider == ProviderKind::Ollama {
                        return Err(AiError::Protocol(format!(
                            "Ollama can't read documents like {name}; pick Anthropic, OpenAI or OpenRouter for this node, or turn the file into text with a Parse node first"
                        )));
                    }
                    if media_type != "application/pdf" {
                        return Err(AiError::Protocol(format!(
                            "{name} is {media_type}; models read PDF documents only, so turn it into text with a Parse node first"
                        )));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Streamed while a reply is generated.
#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Text(String),
    /// The model started a call to this tool.
    ToolCall(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Refusal,
    Other(String),
}

impl StopReason {
    pub(crate) fn parse(s: &str) -> Self {
        match s {
            "end_turn" | "stop" | "stop_sequence" => Self::EndTurn,
            "tool_use" | "tool_calls" => Self::ToolUse,
            "max_tokens" | "length" => Self::MaxTokens,
            "refusal" | "content_filter" => Self::Refusal,
            other => Self::Other(other.to_string()),
        }
    }
}

/// A text's embedding vector, from [`crate::Provider::embed`].
#[derive(Debug, Clone, PartialEq)]
pub struct Embedding {
    pub vector: Vec<f64>,
    /// The model that made it, as the provider names it.
    pub model: String,
    pub usage: Usage,
}

impl Embedding {
    /// Reads `vector` from a provider's JSON reply.
    pub(crate) fn parse(
        provider: &str,
        vector: &serde_json::Value,
        model: &str,
        usage: Usage,
    ) -> Result<Self, AiError> {
        let values = vector
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| AiError::Protocol(format!("{provider} sent no embedding")))?;
        let vector = values
            .iter()
            .map(|x| {
                x.as_f64().ok_or_else(|| {
                    AiError::Protocol(format!("{provider} sent an embedding that isn't numbers"))
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            vector,
            model: model.to_string(),
            usage,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatResponse {
    /// The assistant message, ready to append to the conversation.
    pub message: Message,
    pub stop: StopReason,
    pub usage: Usage,
    /// Billed USD from the provider, when it includes a charge in the reply.
    pub cost: Option<f64>,
}

impl ChatResponse {
    pub fn text(&self) -> String {
        self.message.text()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AiError {
    #[error("No API key for {}. Add one in Settings → AI providers.", .0.label())]
    MissingKey(ProviderKind),
    #[error("{provider} returned {status}: {message}")]
    Http {
        provider: &'static str,
        status: u16,
        message: String,
    },
    #[error("can't reach {provider}: {message}")]
    Network {
        provider: &'static str,
        message: String,
    },
    #[error("{0}")]
    Protocol(String),
    #[error("keychain: {0}")]
    Keychain(String),
}
