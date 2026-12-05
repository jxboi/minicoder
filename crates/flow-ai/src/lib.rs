//! LLM providers behind one trait. [`Provider::chat`] streams a reply
//! (text deltas and tool calls) and returns the whole assistant message,
//! with optional JSON-schema output and tool use. [`Ai`] holds the user's
//! settings and key store and picks the provider for a model.

mod anthropic;
mod keys;
mod ollama;
mod openai;
pub mod pricing;
pub mod stream;
pub mod testing;
mod types;

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub use anthropic::Anthropic;
pub use keys::{KeyStore, Keychain, MemoryKeys, SecretStore};
pub use ollama::Ollama;
pub use openai::OpenAi;
pub use types::*;

/// Called with each delta as the reply streams in.
pub type OnDelta<'a> = &'a (dyn Fn(Delta) + Send + Sync);

#[async_trait]
pub trait Provider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    /// Sends the conversation and streams the reply to `on_delta`. Dropping
    /// the future aborts the request.
    async fn chat(&self, req: &ChatRequest, on_delta: OnDelta<'_>)
    -> Result<ChatResponse, AiError>;

    /// Embeds `input` with `model`. Providers without an embeddings API
    /// say so and point to one that has it.
    async fn embed(&self, model: &str, input: &str) -> Result<Embedding, AiError> {
        let _ = (model, input);
        Err(AiError::Protocol(format!(
            "{} doesn't offer embeddings; pick OpenAI or Ollama as this node's provider",
            self.kind().label()
        )))
    }
}

/// The user's AI preferences (keys are kept apart, in the keychain).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct AiSettings {
    /// Used when a node doesn't pick a provider and its model doesn't name one.
    pub default_provider: ProviderKind,
    pub openrouter_model: String,
    pub anthropic_model: String,
    pub openai_model: String,
    pub ollama_model: String,
    pub ollama_url: String,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            default_provider: ProviderKind::Openrouter,
            openrouter_model: "anthropic/claude-sonnet-5.5".into(),
            anthropic_model: "claude-sonnet-5-5".into(),
            openai_model: "gpt-5".into(),
            ollama_model: "llama3.2".into(),
            ollama_url: ollama::DEFAULT_URL.into(),
        }
    }
}

impl AiSettings {
    pub fn model(&self, provider: ProviderKind) -> &str {
        match provider {
            ProviderKind::Openrouter => &self.openrouter_model,
            ProviderKind::Anthropic => &self.anthropic_model,
            ProviderKind::Openai => &self.openai_model,
            ProviderKind::Ollama => &self.ollama_model,
        }
    }
}

/// What the UI may know about a provider: never the key itself.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProviderStatus {
    pub provider: ProviderKind,
    pub label: String,
    pub needs_key: bool,
    pub has_key: bool,
}

/// Provider base URLs; tests point them at a local server.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub openrouter: String,
    pub anthropic: String,
    pub openai: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            openrouter: openai::OPENROUTER_URL.into(),
            anthropic: anthropic::DEFAULT_URL.into(),
            openai: openai::DEFAULT_URL.into(),
        }
    }
}

/// Settings, keys and an HTTP client: everything needed to talk to a model.
pub struct Ai {
    settings: RwLock<AiSettings>,
    keys: Arc<dyn KeyStore>,
    /// Keys read so far; the keychain is slow-ish and may prompt.
    cache: RwLock<HashMap<ProviderKind, Option<String>>>,
    http: reqwest::Client,
    endpoints: Endpoints,
    /// Answers every request instead of a real provider (tests, demos).
    fixed: Option<Arc<dyn Provider>>,
}

impl Ai {
    pub fn new(keys: Arc<dyn KeyStore>, settings: AiSettings) -> Self {
        Self {
            settings: RwLock::new(settings),
            keys,
            cache: RwLock::default(),
            http: reqwest::Client::builder()
                .user_agent(concat!("minicoder/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("HTTP client"),
            endpoints: Endpoints::default(),
            fixed: None,
        }
    }

    /// No keys and default settings: every hosted model reports a missing key.
    pub fn offline() -> Self {
        Self::new(Arc::new(MemoryKeys::default()), AiSettings::default())
    }

    /// Sends every request to `provider`.
    pub fn with_provider(provider: Arc<dyn Provider>) -> Self {
        Self {
            fixed: Some(provider),
            ..Self::offline()
        }
    }

    pub fn with_endpoints(mut self, endpoints: Endpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    pub fn settings(&self) -> AiSettings {
        self.settings.read().expect("settings").clone()
    }

    pub fn set_settings(&self, settings: AiSettings) {
        *self.settings.write().expect("settings") = settings;
    }

    fn key(&self, provider: ProviderKind) -> Result<Option<String>, AiError> {
        if let Some(key) = self.cache.read().expect("cache").get(&provider) {
            return Ok(key.clone());
        }
        let key = self.keys.get(provider)?.filter(|k| !k.trim().is_empty());
        self.cache
            .write()
            .expect("cache")
            .insert(provider, key.clone());
        Ok(key)
    }

    pub fn set_key(&self, provider: ProviderKind, key: &str) -> Result<(), AiError> {
        let key = key.trim();
        if key.is_empty() {
            return self.clear_key(provider);
        }
        self.keys.set(provider, key)?;
        self.cache
            .write()
            .expect("cache")
            .insert(provider, Some(key.into()));
        Ok(())
    }

    pub fn clear_key(&self, provider: ProviderKind) -> Result<(), AiError> {
        self.keys.clear(provider)?;
        self.cache.write().expect("cache").insert(provider, None);
        Ok(())
    }

    pub fn status(&self) -> Result<Vec<ProviderStatus>, AiError> {
        ProviderKind::ALL
            .into_iter()
            .map(|p| {
                Ok(ProviderStatus {
                    provider: p,
                    label: p.label().into(),
                    needs_key: p.needs_key(),
                    has_key: !p.needs_key() || self.key(p)?.is_some(),
                })
            })
            .collect()
    }

    /// The provider and model to use. `provider` comes from a node's config
    /// (`None` = automatic); an empty `model` means the provider's default.
    pub fn resolve(
        &self,
        provider: Option<ProviderKind>,
        model: &str,
    ) -> Result<(Arc<dyn Provider>, String), AiError> {
        let settings = self.settings();
        let model = model.trim();
        let kind = provider
            .or_else(|| ProviderKind::for_model(model))
            .unwrap_or(settings.default_provider);
        let model = if model.is_empty() {
            settings.model(kind).trim().to_string()
        } else {
            model.to_string()
        };
        if model.is_empty() {
            return Err(AiError::Protocol(format!(
                "pick a {} model in Settings → AI providers",
                kind.label()
            )));
        }
        if let Some(fixed) = &self.fixed {
            return Ok((fixed.clone(), model));
        }
        let http = self.http.clone();
        let provider: Arc<dyn Provider> = match kind {
            ProviderKind::Openrouter => {
                let key = self.key(kind)?.ok_or(AiError::MissingKey(kind))?;
                Arc::new(OpenAi::openrouter(http, &self.endpoints.openrouter, key))
            }
            ProviderKind::Anthropic => {
                let key = self.key(kind)?.ok_or(AiError::MissingKey(kind))?;
                Arc::new(Anthropic::new(http, &self.endpoints.anthropic, key))
            }
            ProviderKind::Openai => {
                let key = self.key(kind)?.ok_or(AiError::MissingKey(kind))?;
                Arc::new(OpenAi::new(http, &self.endpoints.openai, key))
            }
            ProviderKind::Ollama => Arc::new(Ollama::new(http, settings.ollama_url)),
        };
        Ok((provider, model))
    }
}

#[cfg(test)]
mod tests;
