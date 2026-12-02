//! Workflow graph model shared by the engine, storage and the UI (over IPC).

pub mod check;
mod descriptor;
mod graph;
pub mod run;

pub use check::Issue;
pub use descriptor::{NodeCategory, NodeDescriptor, PortSpec, PortType, PortsFrom};
pub use graph::{Edge, Frame, Node, Position, ValidationError, Workflow};
pub use run::{RunRecord, RunStatus, RunSummary};
