//! Built-in node types: their descriptors (what the editor renders) and
//! their executors (what the engine runs), joined in a [`Registry`].

mod builtin;
mod catalog;
pub mod config;
mod exec;
pub mod kinds;
pub mod nodes;
pub mod schema;
pub mod secrets;
pub mod template;

pub(crate) use builtin::Builtin;
pub use builtin::NodeDeps;
pub use catalog::catalog;
pub use exec::{
    Join, MapSpec, NodeContext, NodeError, NodeExecutor, NodeSignal, NodeTool, Ports, Registry,
    RunPolicy, ToolCall,
};
pub use flow_ai;
pub use secrets::{ConnectionBook, Redactor, Secrets};
