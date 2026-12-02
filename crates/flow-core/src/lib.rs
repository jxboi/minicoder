//! Workflow graph model shared by the engine, storage and the UI (over IPC).

mod descriptor;
mod graph;

pub use descriptor::{NodeCategory, NodeDescriptor, PortSpec, PortType};
pub use graph::{Edge, Frame, Node, Position, ValidationError, Workflow};
