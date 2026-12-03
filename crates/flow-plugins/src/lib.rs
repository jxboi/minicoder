//! Plugin node types: WebAssembly components that add nodes to the
//! catalog without rebuilding the app.
//!
//! A plugin implements the `node-plugin` world in `wit/plugin.wit`: it
//! exports `describe` (its node types, each with a config JSON Schema the
//! inspector renders) and `execute`. It runs on wasmtime with no WASI at
//! all. Its only reach outside the sandbox is the `host` interface:
//!
//! - `http-fetch`, through a connection the user set up. The host adds the
//!   auth header, checks the connection's allowed hosts (redirects too) and
//!   masks the connection's value in what it hands back, so the guest never
//!   sees it.
//! - `read-file` and `write-file`, under the app's [`FsPolicy`].
//! - `log`, into the node's log in the run trace.
//!
//! Each execution gets a fresh instance with a time limit (epoch
//! interruption, which also stops a cancelled run), a memory cap and caps
//! on what goes in and out ([`Limits`]). A plugin that traps or overruns a
//! limit fails its node with an error saying so; the app carries on.
//!
//! [`PluginSet`] keeps the installed plugins (a folder of `.wasm` files,
//! or memory only) and registers their nodes as `plugin.<id>.<kind>`.
//!
//! [`FsPolicy`]: flow_nodes::FsPolicy

mod descriptor;
mod host;
mod node;
mod set;

use std::time::Duration;

pub use descriptor::{KIND_PREFIX, validate as validate_descriptor};
pub use host::{Plugin, PluginHost};
pub use set::{PluginInfo, PluginSet};

/// The limits every plugin execution runs under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Wall-clock time for one execution, host calls included. (The node's
    /// own timeout, from its config, applies on top.)
    pub time: Duration,
    /// The guest's linear memory, in bytes.
    pub memory: usize,
    /// The outputs' total size, as JSON text.
    pub output: usize,
    /// HTTP requests per execution.
    pub http_calls: u32,
    /// An HTTP response body, or a request body.
    pub http_body: usize,
    /// A file read or written.
    pub file_size: usize,
    /// Log lines per execution; more are dropped.
    pub log_lines: usize,
    /// A `.wasm` file to install or load.
    pub module_size: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time: Duration::from_secs(30),
            memory: 64 << 20,
            output: 8 << 20,
            http_calls: 32,
            http_body: 8 << 20,
            file_size: 8 << 20,
            log_lines: 200,
            module_size: 32 << 20,
        }
    }
}
