//! Model settings and API keys. Keys go into the OS keychain and never
//! come back out over IPC.

use flow_ai::{AiSettings, ProviderKind, ProviderStatus};
pub use flow_app::AiState;
use tauri::State;

use crate::CmdResult;

fn provider(id: &str) -> CmdResult<ProviderKind> {
    ProviderKind::parse(id).ok_or_else(|| format!("unknown provider `{id}`"))
}

#[tauri::command]
pub fn ai_settings(ai: State<AiState>) -> AiSettings {
    ai.ai.settings()
}

#[tauri::command]
pub fn ai_save_settings(ai: State<AiState>, settings: AiSettings) -> CmdResult<()> {
    ai.save(settings)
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
