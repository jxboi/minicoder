//! Workflow graph model shared by the engine, storage and the UI (over IPC).

pub mod check;
pub mod connection;
mod descriptor;
mod graph;
pub mod mcp;
pub mod run;
pub mod vector;

pub use check::Issue;
pub use connection::{Connection, ConnectionKind, ConnectionStatus};
pub use descriptor::{
    ERROR_PORT, NodeCategory, NodeDescriptor, ON_ERROR, PortSpec, PortType, PortsFrom,
    routes_errors,
};
pub use graph::{Edge, Frame, Node, Position, ValidationError, Workflow};
pub use mcp::{McpServer, McpToolInfo, McpTransport};
pub use run::{Answer, RunParent, RunRecord, RunStatus, RunSummary, Wait, WaitKind};
