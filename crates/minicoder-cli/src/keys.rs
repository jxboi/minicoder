//! Model keys from the environment first (`ANTHROPIC_API_KEY`,
//! `OPENAI_API_KEY`, `OPENROUTER_API_KEY`), then the wrapped store. CI and
//! servers have no keychain to put keys in.

use flow_ai::{AiError, KeyStore, ProviderKind, SecretStore};

pub struct EnvKeys<K> {
    inner: K,
}

impl<K> EnvKeys<K> {
    pub fn new(inner: K) -> Self {
        Self { inner }
    }
}

/// The variable a provider's key can come from, e.g. `ANTHROPIC_API_KEY`.
pub fn env_var(provider: ProviderKind) -> String {
    format!("{}_API_KEY", provider.id().to_ascii_uppercase())
}

impl<K: KeyStore> KeyStore for EnvKeys<K> {
    fn get(&self, provider: ProviderKind) -> Result<Option<String>, AiError> {
        match std::env::var(env_var(provider)) {
            Ok(key) if !key.trim().is_empty() => Ok(Some(key.trim().to_string())),
            _ => self.inner.get(provider),
        }
    }

    fn set(&self, provider: ProviderKind, key: &str) -> Result<(), AiError> {
        self.inner.set(provider, key)
    }

    fn clear(&self, provider: ProviderKind) -> Result<(), AiError> {
        self.inner.clear(provider)
    }
}

impl<K: SecretStore> SecretStore for EnvKeys<K> {
    fn get_secret(&self, id: &str) -> Result<Option<String>, AiError> {
        self.inner.get_secret(id)
    }

    fn set_secret(&self, id: &str, value: &str) -> Result<(), AiError> {
        self.inner.set_secret(id, value)
    }

    fn clear_secret(&self, id: &str) -> Result<(), AiError> {
        self.inner.clear_secret(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_named_after_the_provider() {
        assert_eq!(env_var(ProviderKind::Anthropic), "ANTHROPIC_API_KEY");
        assert_eq!(env_var(ProviderKind::Openrouter), "OPENROUTER_API_KEY");
    }

    #[test]
    fn the_wrapped_store_answers_when_the_variable_is_unset() {
        let keys = EnvKeys::new(flow_ai::MemoryKeys::with(ProviderKind::Ollama, "stored"));
        // OLLAMA_API_KEY is never set by the test harness.
        assert_eq!(
            keys.get(ProviderKind::Ollama).unwrap().as_deref(),
            Some("stored")
        );
    }
}
