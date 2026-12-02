//! Where API keys and connection secrets live. The app keeps them in the
//! OS keychain; they never leave the Rust side.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::{AiError, ProviderKind};

pub trait KeyStore: Send + Sync {
    fn get(&self, provider: ProviderKind) -> Result<Option<String>, AiError>;
    fn set(&self, provider: ProviderKind, key: &str) -> Result<(), AiError>;
    fn clear(&self, provider: ProviderKind) -> Result<(), AiError>;
}

/// Connection secrets, by connection id (see `flow_core::Connection`).
pub trait SecretStore: Send + Sync {
    fn get_secret(&self, id: &str) -> Result<Option<String>, AiError>;
    fn set_secret(&self, id: &str, value: &str) -> Result<(), AiError>;
    fn clear_secret(&self, id: &str) -> Result<(), AiError>;
}

/// The OS keychain (macOS Keychain, Windows Credential Manager, Linux
/// keyutils): one entry per provider under `service`, and one per
/// connection, named `connection:<id>`.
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
        self.named(provider.id())
    }

    fn named(&self, account: &str) -> Result<keyring::Entry, AiError> {
        keyring::Entry::new(&self.service, account).map_err(keychain)
    }

    fn connection(&self, id: &str) -> Result<keyring::Entry, AiError> {
        self.named(&format!("connection:{id}"))
    }
}

fn read(entry: keyring::Entry) -> Result<Option<String>, AiError> {
    match entry.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(keychain(e)),
    }
}

fn delete(entry: keyring::Entry) -> Result<(), AiError> {
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(keychain(e)),
    }
}

fn keychain(e: keyring::Error) -> AiError {
    AiError::Keychain(e.to_string())
}

impl KeyStore for Keychain {
    fn get(&self, provider: ProviderKind) -> Result<Option<String>, AiError> {
        read(self.entry(provider)?)
    }

    fn set(&self, provider: ProviderKind, key: &str) -> Result<(), AiError> {
        self.entry(provider)?.set_password(key).map_err(keychain)
    }

    fn clear(&self, provider: ProviderKind) -> Result<(), AiError> {
        delete(self.entry(provider)?)
    }
}

impl SecretStore for Keychain {
    fn get_secret(&self, id: &str) -> Result<Option<String>, AiError> {
        read(self.connection(id)?)
    }

    fn set_secret(&self, id: &str, value: &str) -> Result<(), AiError> {
        self.connection(id)?.set_password(value).map_err(keychain)
    }

    fn clear_secret(&self, id: &str) -> Result<(), AiError> {
        delete(self.connection(id)?)
    }
}

/// Keys and secrets in memory, for tests and the browser-free CLI examples.
#[derive(Default)]
pub struct MemoryKeys {
    keys: Mutex<HashMap<ProviderKind, String>>,
    secrets: Mutex<HashMap<String, String>>,
}

impl MemoryKeys {
    pub fn with(provider: ProviderKind, key: &str) -> Self {
        let keys = Self::default();
        keys.keys.lock().unwrap().insert(provider, key.into());
        keys
    }

    /// Also holds `value` as the secret of connection `id`.
    pub fn with_secret(self, id: &str, value: &str) -> Self {
        self.secrets.lock().unwrap().insert(id.into(), value.into());
        self
    }
}

impl KeyStore for MemoryKeys {
    fn get(&self, provider: ProviderKind) -> Result<Option<String>, AiError> {
        Ok(self.keys.lock().unwrap().get(&provider).cloned())
    }

    fn set(&self, provider: ProviderKind, key: &str) -> Result<(), AiError> {
        self.keys.lock().unwrap().insert(provider, key.into());
        Ok(())
    }

    fn clear(&self, provider: ProviderKind) -> Result<(), AiError> {
        self.keys.lock().unwrap().remove(&provider);
        Ok(())
    }
}

impl SecretStore for MemoryKeys {
    fn get_secret(&self, id: &str) -> Result<Option<String>, AiError> {
        Ok(self.secrets.lock().unwrap().get(id).cloned())
    }

    fn set_secret(&self, id: &str, value: &str) -> Result<(), AiError> {
        self.secrets.lock().unwrap().insert(id.into(), value.into());
        Ok(())
    }

    fn clear_secret(&self, id: &str) -> Result<(), AiError> {
        self.secrets.lock().unwrap().remove(id);
        Ok(())
    }
}
