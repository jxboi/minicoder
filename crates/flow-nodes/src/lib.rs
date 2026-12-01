//! Built-in node types: their descriptors (what the editor renders) and
//! their executors (what the engine runs), joined in a [`Registry`].

mod catalog;
mod exec;
pub mod nodes;
pub mod template;

pub use catalog::catalog;
pub use exec::{
    Join, MapSpec, NodeContext, NodeError, NodeExecutor, NodeSignal, NodeTool, Ports, Registry,
    RunPolicy, ToolCall,
};
pub use flow_ai;
