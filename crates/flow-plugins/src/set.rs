//! The installed plugins: a folder of `.wasm` files (or memory only), what
//! loaded from it, and registering their nodes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use flow_core::NodeDescriptor;
use flow_nodes::{NodeDeps, Registry};
use serde::Serialize;
use ts_rs::TS;

use crate::host::{Plugin, PluginHost};
use crate::node::PluginNode;

/// An installed plugin, for Settings → Plugins: what it is and its nodes,
/// or why it didn't load.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PluginInfo {
    /// The plugin's id; for one that didn't load, its file name without
    /// `.wasm`.
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// The file it was loaded from; empty for one installed in memory.
    pub file: String,
    #[ts(type = "number")]
    pub size: u64,
    pub nodes: Vec<NodeDescriptor>,
    /// Why it didn't load; its nodes aren't available then.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

#[derive(Clone)]
struct Entry {
    info: PluginInfo,
    plugin: Option<Plugin>,
    path: Option<PathBuf>,
}

/// The installed plugins. With a folder, each plugin is `<id>.wasm` there
/// and survives restarts; without one, installs last for the process.
pub struct PluginSet {
    host: PluginHost,
    dir: Option<PathBuf>,
    entries: RwLock<Vec<Entry>>,
}

impl PluginSet {
    /// A set over `dir` (none: memory only). Call [`PluginSet::reload`] to
    /// load what's there.
    pub fn new(host: PluginHost, dir: Option<PathBuf>) -> Self {
        Self {
            host,
            dir,
            entries: RwLock::new(Vec::new()),
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Loads every `.wasm` file in the folder, in name order. A file that
    /// fails to load is listed with its error. Plugins installed in memory
    /// are kept.
    pub fn reload(&self) {
        let mut entries: Vec<Entry> = self
            .read()
            .into_iter()
            .filter(|e| e.path.is_none() && e.plugin.is_some())
            .collect();
        let mut files: Vec<PathBuf> = self
            .dir
            .as_ref()
            .and_then(|d| std::fs::read_dir(d).ok())
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "wasm") && p.is_file())
            .collect();
        files.sort();
        for path in files {
            let bytes = std::fs::read(&path);
            let size = bytes.as_ref().map_or(0, |b| b.len() as u64);
            let loaded = bytes
                .map_err(|e| format!("can't read it: {e}"))
                .and_then(|b| self.host.load(&b));
            let entry = match loaded {
                Ok(plugin) if entries.iter().any(|e| e.info.id == plugin.id()) => failed(
                    &path,
                    size,
                    format!("another plugin already has id `{}`", plugin.id()),
                ),
                Ok(plugin) => loaded_entry(plugin, Some(path), size),
                Err(error) => failed(&path, size, error),
            };
            entries.push(entry);
        }
        *self.entries.write().unwrap_or_else(|e| e.into_inner()) = entries;
    }

    fn read(&self) -> Vec<Entry> {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn list(&self) -> Vec<PluginInfo> {
        self.read().into_iter().map(|e| e.info).collect()
    }

    /// The nodes of every plugin that loaded.
    pub fn descriptors(&self) -> Vec<NodeDescriptor> {
        self.read()
            .into_iter()
            .filter(|e| e.plugin.is_some())
            .flat_map(|e| e.info.nodes)
            .collect()
    }

    /// Checks and installs a plugin from a `.wasm` file's bytes, replacing
    /// an installed plugin with the same id. With a folder it is saved as
    /// `<id>.wasm` there.
    pub fn install(&self, bytes: &[u8]) -> Result<PluginInfo, String> {
        let plugin = self.host.load(bytes)?;
        let id = plugin.id().to_string();
        let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
        let path = match &self.dir {
            Some(dir) => {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("can't create {}: {e}", dir.display()))?;
                let path = dir.join(format!("{id}.wasm"));
                let tmp = dir.join(format!(".{id}.wasm.part"));
                std::fs::write(&tmp, bytes)
                    .and_then(|()| std::fs::rename(&tmp, &path))
                    .map_err(|e| format!("can't save {}: {e}", path.display()))?;
                Some(path)
            }
            None => None,
        };
        // Drop the old copy, and a file that failed to load under this name.
        let stale: Vec<Entry> = entries
            .iter()
            .filter(|e| e.info.id == id || (path.is_some() && e.path == path))
            .cloned()
            .collect();
        for old in stale {
            if let Some(p) = &old.path
                && Some(p) != path.as_ref()
            {
                let _ = std::fs::remove_file(p);
            }
        }
        entries.retain(|e| e.info.id != id && (path.is_none() || e.path != path));
        let entry = loaded_entry(plugin, path, bytes.len() as u64);
        let info = entry.info.clone();
        entries.push(entry);
        entries.sort_by(|a, b| a.info.id.cmp(&b.info.id));
        Ok(info)
    }

    /// Removes a plugin (or a file that failed to load) by id, deleting its
    /// file.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
        let i = entries
            .iter()
            .position(|e| e.info.id == id)
            .ok_or_else(|| format!("there's no plugin `{id}`"))?;
        if let Some(path) = &entries[i].path {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("can't delete {}: {e}", path.display())),
            }
        }
        entries.remove(i);
        Ok(())
    }

    /// Adds every loaded plugin's nodes to `registry`, their executors
    /// using `deps`' connections and file policy.
    pub fn register(&self, registry: &mut Registry, deps: &NodeDeps) {
        for entry in self.read() {
            let Some(plugin) = entry.plugin else { continue };
            let prefix = format!("{}{}.", crate::KIND_PREFIX, plugin.id());
            for descriptor in plugin.nodes() {
                let kind = descriptor.kind.trim_start_matches(&prefix).to_string();
                let node = PluginNode {
                    plugin: plugin.clone(),
                    kind,
                    outputs: descriptor.outputs.iter().map(|p| p.id.clone()).collect(),
                    secrets: deps.secrets.clone(),
                    fs: deps.fs.clone(),
                };
                registry.register(descriptor.clone(), Arc::new(node));
            }
        }
    }
}

fn loaded_entry(plugin: Plugin, path: Option<PathBuf>, size: u64) -> Entry {
    Entry {
        info: PluginInfo {
            id: plugin.id().into(),
            name: plugin.name().into(),
            version: plugin.version().into(),
            description: plugin.description().into(),
            file: file_name(path.as_deref()),
            size,
            nodes: plugin.nodes().to_vec(),
            error: None,
        },
        plugin: Some(plugin),
        path,
    }
}

fn failed(path: &Path, size: u64, error: String) -> Entry {
    let file = file_name(Some(path));
    Entry {
        info: PluginInfo {
            id: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            name: file.clone(),
            version: String::new(),
            description: String::new(),
            file,
            size,
            nodes: Vec::new(),
            error: Some(error),
        },
        plugin: None,
        path: Some(path.to_path_buf()),
    }
}

fn file_name(path: Option<&Path>) -> String {
    path.and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}
