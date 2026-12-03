//! Plugin nodes: list, install (from a `.wasm` file's bytes, as base64) and
//! remove. Installing or removing one changes the node catalog, so the UI
//! reloads `node_catalog` afterwards.

use flow_app::{PluginInfo, Plugins};
use tauri::State;

use crate::CmdResult;

#[tauri::command]
pub fn plugin_list(plugins: State<Plugins>) -> Vec<PluginInfo> {
    plugins.list()
}

/// Checks and installs a plugin; returns the updated list. Compiling the
/// component takes a moment, so it runs off the async workers.
#[tauri::command]
pub async fn plugin_install(
    plugins: State<'_, Plugins>,
    data: String,
) -> CmdResult<Vec<PluginInfo>> {
    let plugins = plugins.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        plugins.install_base64(&data)?;
        Ok(plugins.list())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn plugin_remove(plugins: State<Plugins>, id: String) -> CmdResult<Vec<PluginInfo>> {
    plugins.remove(&id)?;
    Ok(plugins.list())
}
