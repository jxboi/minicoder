//! Built-in node types: their descriptors (what the editor renders) and
//! their executors (what the engine runs), joined in a [`Registry`].

mod builtin;
mod catalog;
pub mod checkpoints;
pub mod config;
mod exec;
mod fs;
pub mod kinds;
mod mcp;
mod memory;
pub mod mini_apps;
pub mod nodes;
mod notify;
pub mod oauth;
pub mod schema;
pub mod secrets;
pub mod template;
mod vectors;
mod waits;
mod workflows;

pub(crate) use builtin::Builtin;
pub use builtin::NodeDeps;
pub use catalog::catalog;
pub use exec::{
    Collect, Join, MapSpec, NamedTool, NodeContext, NodeError, NodeExecutor, NodeSignal, NodeTool,
    Ports, Registry, RunPolicy, ToolCall, ToolShape,
};
pub use flow_ai;
pub use fs::FsPolicy;
pub use mcp::{FakeMcp, McpServers, McpTool, NoMcp};
pub use memory::{KvStore, MemoryKv};
pub use mini_apps::{MiniAppBook, NoMiniApps};
pub use notify::{NoNotifier, Notifier};
pub use secrets::{ConnectionBook, Redactor, Secrets};
pub use vectors::{MemoryVectors, VectorStore};
pub use waits::{PauseClock, PauseGuard, WaitChange, Waits, now_ms};
pub use workflows::{ChildRun, NoWorkflows, WorkflowCaller};
