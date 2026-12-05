//! Plugin nodes (Phase 7.4): the installed plugins, kept in step with the
//! node types the engine runs and the copilot knows. See
//! `docs/PHASE-7-PLUGINS.md`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use flow_core::NodeDescriptor;
use flow_engine::Engine;
use flow_nodes::{NodeDeps, Registry};
use flow_plugins::{Limits, PluginHost, PluginSet};

pub use flow_plugins::PluginInfo;

use crate::AppResult;

/// The plugins folder inside a data folder.
pub fn default_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("plugins")
}

/// The installed plugins. Installing or removing one changes the node types
/// new runs, the validator, the copilot and the palette (`catalog`) see.
#[derive(Clone)]
pub struct Plugins(Arc<Inner>);

struct Inner {
    /// `None` if the plugin host couldn't start; then nothing installs.
    set: Option<PluginSet>,
    deps: NodeDeps,
    engine: Engine,
}

impl Plugins {
    /// Loads the plugins in `dir` (none: installs last for the process) and
    /// registers their nodes with `engine`, built from `deps`.
    pub(crate) fn load(dir: Option<PathBuf>, deps: NodeDeps, engine: Engine) -> Self {
        let set = match PluginHost::new(Limits::default()) {
            Ok(host) => Some(PluginSet::new(host, dir)),
            Err(e) => {
                eprintln!("plugins are off: the plugin host didn't start: {e}");
                None
            }
        };
        let plugins = Self(Arc::new(Inner { set, deps, engine }));
        plugins.reload();
        plugins
    }

    fn set(&self) -> AppResult<&PluginSet> {
        self.0
            .set
            .as_ref()
            .ok_or_else(|| "plugins are off: the plugin host didn't start".to_string())
    }

    /// Where plugins are saved; `None` when they live in memory only.
    pub fn dir(&self) -> Option<&Path> {
        self.0.set.as_ref().and_then(PluginSet::dir)
    }

    /// Every installed plugin, with an error for each that didn't load.
    pub fn list(&self) -> Vec<PluginInfo> {
        self.0.set.as_ref().map(PluginSet::list).unwrap_or_default()
    }

    /// Re-reads the plugins folder.
    pub fn reload(&self) {
        if let Some(set) = &self.0.set {
            set.reload();
        }
        self.apply();
    }

    /// Installs a plugin from a `.wasm` file's bytes, replacing one with the
    /// same id.
    pub fn install(&self, bytes: &[u8]) -> AppResult<PluginInfo> {
        let info = self.set()?.install(bytes)?;
        self.apply();
        Ok(info)
    }

    /// [`Plugins::install`] from base64 text (what the UI sends), with or
    /// without a `data:` URL prefix.
    pub fn install_base64(&self, data: &str) -> AppResult<PluginInfo> {
        self.install(&decode_base64(data)?)
    }

    /// Removes a plugin and returns the updated list. Workflows that use its
    /// nodes stop validating until it's installed again.
    pub fn remove(&self, id: &str) -> AppResult<Vec<PluginInfo>> {
        self.set()?.remove(id)?;
        self.apply();
        Ok(self.list())
    }

    /// Every node type: the built-ins, then the plugins'.
    pub fn catalog(&self) -> Vec<NodeDescriptor> {
        let mut catalog = flow_nodes::catalog();
        if let Some(set) = &self.0.set {
            catalog.extend(set.descriptors());
        }
        catalog
    }

    /// Rebuilds the engine's node types from the built-ins and the plugins.
    fn apply(&self) {
        let mut registry = Registry::with_deps(&self.0.deps);
        if let Some(set) = &self.0.set {
            set.register(&mut registry, &self.0.deps);
        }
        self.0.engine.set_registry(Arc::new(registry));
    }
}

/// Standard base64, ignoring whitespace and a `data:…;base64,` prefix.
fn decode_base64(text: &str) -> AppResult<Vec<u8>> {
    let text = match text.find(";base64,") {
        Some(i) if text.starts_with("data:") => &text[i + 8..],
        _ => text,
    };
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text
        .bytes()
        .filter(|c| !c.is_ascii_whitespace() && *c != b'=')
    {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err("the plugin file didn't arrive intact (bad base64)".into()),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(
            decode_base64("data:application/wasm;base64,AGFzbQ==").unwrap(),
            b"\0asm"
        );
        assert_eq!(decode_base64("aGVs\nbG8h").unwrap(), b"hello!");
        assert!(decode_base64("a$b").is_err());
    }
}
