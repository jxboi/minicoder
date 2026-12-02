//! Built-in node types: their descriptors (what the editor renders) and
//! their executors (what the engine runs), joined in a [`Registry`].

mod builtin;
mod catalog;
pub mod config;
mod exec;
mod fs;
pub mod kinds;
pub mod nodes;
mod notify;
pub mod schema;
pub mod secrets;
pub mod template;
mod vectors;
mod workflows;

pub(crate) use builtin::Builtin;
pub use builtin::NodeDeps;
pub use catalog::catalog;
pub use exec::{
    Collect, Join, MapSpec, NodeContext, NodeError, NodeExecutor, NodeSignal, NodeTool, Ports,
    Registry, RunPolicy, ToolCall, ToolShape,
};
pub use flow_ai;
pub use fs::FsPolicy;
pub use notify::{NoNotifier, Notifier};
pub use secrets::{ConnectionBook, Redactor, Secrets};
pub use vectors::{MemoryVectors, VectorStore};
pub use workflows::{ChildRun, NoWorkflows, WorkflowCaller};
