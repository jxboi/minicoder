//! Model settings (a JSON file next to the database) and API keys (the
//! key store the adapter chose). Keys go in and never come back out.

use std::path::PathBuf;
use std::sync::Arc;

use flow_ai::{Ai, AiSettings};

use crate::AppResult;

pub struct AiState {
    pub ai: Arc<Ai>,
    pub settings_path: Option<PathBuf>,
}

impl AiState {
    /// Settings from `dir/ai-settings.json` (defaults if missing).
    pub fn load(dir: Option<PathBuf>, keys: Arc<dyn flow_ai::KeyStore>) -> Self {
        let settings_path = dir.map(|d| d.join("ai-settings.json"));
        let settings = crate::read_settings(settings_path.as_deref());
        Self {
            ai: Arc::new(Ai::new(keys, settings)),
            settings_path,
        }
    }

    /// Saves the settings file (if any) and applies the settings.
    pub fn save(&self, settings: AiSettings) -> AppResult<()> {
        crate::write_settings(self.settings_path.as_deref(), &settings)?;
        self.ai.set_settings(settings);
        Ok(())
    }
}
