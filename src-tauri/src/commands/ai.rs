//! Model settings and API keys. Keys go into the OS keychain and never
//! come back out over IPC.

use std::path::PathBuf;
use std::sync::Arc;

use flow_ai::{Ai, AiSettings, ProviderKind, ProviderStatus};
use tauri::State;

use crate::CmdResult;

/// Model access: settings (saved as JSON next to the database) and API keys
/// (in the OS keychain). Keys go in through `ai_set_key` and never come
/// back out; the UI only learns whether each provider has one.
pub struct AiState {
    pub ai: Arc<Ai>,
    pub settings_path: Option<PathBuf>,
}

impl AiState {
    pub fn load(dir: Option<PathBuf>, keys: Arc<dyn flow_ai::KeyStore>) -> Self {
        let settings_path = dir.map(|d| d.join("ai-settings.json"));
        let settings = settings_path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            ai: Arc::new(Ai::new(keys, settings)),
            settings_path,
        }
    }
}

fn provider(id: &str) -> CmdResult<ProviderKind> {
    ProviderKind::parse(id).ok_or_else(|| format!("unknown provider `{id}`"))
}

#[tauri::command]
pub fn ai_settings(ai: State<AiState>) -> AiSettings {
    ai.ai.settings()
}

#[tauri::command]
pub fn ai_save_settings(ai: State<AiState>, settings: AiSettings) -> CmdResult<()> {
    if let Some(path) = &ai.settings_path {
        let json = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())?;
    }
    ai.ai.set_settings(settings);
    Ok(())
}

/// Which providers have a key. Never the keys themselves.
#[tauri::command]
pub fn ai_providers(ai: State<AiState>) -> CmdResult<Vec<ProviderStatus>> {
    ai.ai.status().map_err(|e| e.to_string())
}

/// Stores a key in the keychain and returns the updated statuses.
#[tauri::command]
pub fn ai_set_key(
    ai: State<AiState>,
    provider: String,
    key: String,
) -> CmdResult<Vec<ProviderStatus>> {
    ai.ai
        .set_key(self::provider(&provider)?, &key)
        .map_err(|e| e.to_string())?;
    ai_providers(ai)
}

#[tauri::command]
pub fn ai_clear_key(ai: State<AiState>, provider: String) -> CmdResult<Vec<ProviderStatus>> {
    ai.ai
        .clear_key(self::provider(&provider)?)
        .map_err(|e| e.to_string())?;
    ai_providers(ai)
}
