//! Where API keys live. The app keeps them in the OS keychain; they never
//! leave the Rust side.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::{AiError, ProviderKind};

pub trait KeyStore: Send + Sync {
    fn get(&self, provider: ProviderKind) -> Result<Option<String>, AiError>;
    fn set(&self, provider: ProviderKind, key: &str) -> Result<(), AiError>;
    fn clear(&self, provider: ProviderKind) -> Result<(), AiError>;
}

/// The OS keychain (macOS Keychain, Windows Credential Manager, Linux
/// keyutils): one entry per provider under `service`.
pub struct Keychain {
    service: String,
}

impl Keychain {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, provider: ProviderKind) -> Result<keyring::Entry, AiError> {
        keyring::Entry::new(&self.service, provider.id()).map_err(keychain)
    }
}

fn keychain(e: keyring::Error) -> AiError {
    AiError::Keychain(e.to_string())
}

impl KeyStore for Keychain {
    fn get(&self, provider: ProviderKind) -> Result<Option<String>, AiError> {
        match self.entry(provider)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(keychain(e)),
        }
    }

    fn set(&self, provider: ProviderKind, key: &str) -> Result<(), AiError> {
        self.entry(provider)?.set_password(key).map_err(keychain)
    }

    fn clear(&self, provider: ProviderKind) -> Result<(), AiError> {
        match self.entry(provider)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(keychain(e)),
        }
    }
}

/// Keys in memory, for tests and the browser-free CLI examples.
#[derive(Default)]
pub struct MemoryKeys(Mutex<HashMap<ProviderKind, String>>);

impl MemoryKeys {
    pub fn with(provider: ProviderKind, key: &str) -> Self {
        let keys = Self::default();
        keys.0.lock().unwrap().insert(provider, key.into());
        keys
    }
}

impl KeyStore for MemoryKeys {
    fn get(&self, provider: ProviderKind) -> Result<Option<String>, AiError> {
        Ok(self.0.lock().unwrap().get(&provider).cloned())
    }

    fn set(&self, provider: ProviderKind, key: &str) -> Result<(), AiError> {
        self.0.lock().unwrap().insert(provider, key.into());
        Ok(())
    }

    fn clear(&self, provider: ProviderKind) -> Result<(), AiError> {
        self.0.lock().unwrap().remove(&provider);
        Ok(())
    }
}
