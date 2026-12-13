//! IPC commands, by area. Each one maps its arguments to a service call;
//! the services themselves live in the flow-* crates.

pub mod ai;
pub mod bundle;
pub mod connection;
pub mod copilot;
pub mod mail;
pub mod mcp;
pub mod mini_app;
pub mod notion;
pub mod people;
pub mod plugin;
pub mod routine;
pub mod run;
pub mod trigger;
pub mod waits;
pub mod workflow;
