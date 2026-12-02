//! MCP servers, as nodes see them. Server processes and connections belong
//! to the app (see the `flow-mcp` crate), so `ai.mcp_tools` and
//! `data.mcp_call` go through [`McpServers`], held in
//! [`crate::NodeDeps::mcp`].

use async_trait::async_trait;
pub use flow_core::McpToolInfo as McpTool;
use serde_json::Value;

use crate::Redactor;

/// The MCP servers configured in Settings.
#[async_trait]
pub trait McpServers: Send + Sync {
    /// The servers' names.
    fn names(&self) -> Vec<String>;

    /// The tools `server` offers, connecting to it first if need be.
    async fn tools(&self, server: &str) -> Result<Vec<McpTool>, String>;

    /// Calls `tool` on `server` with `arguments` (an object). The reply's
    /// structured content if it has some, else its text. A tool that
    /// reports an error fails with its message. Secrets the server was
    /// started or authenticated with are added to `redactor`, so nothing
    /// the run reports can show them.
    async fn call(
        &self,
        server: &str,
        tool: &str,
        arguments: Value,
        redactor: &Redactor,
    ) -> Result<Value, String>;
}

/// No servers: tests and runs outside the app.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoMcp;

fn unknown(server: &str) -> String {
    format!("there's no MCP server named “{server}”; add it in Settings → MCP servers")
}

#[async_trait]
impl McpServers for NoMcp {
    fn names(&self) -> Vec<String> {
        Vec::new()
    }

    async fn tools(&self, server: &str) -> Result<Vec<McpTool>, String> {
        Err(unknown(server))
    }

    async fn call(&self, server: &str, _: &str, _: Value, _: &Redactor) -> Result<Value, String> {
        Err(unknown(server))
    }
}

/// Servers whose tools are plain functions; for tests and examples.
#[derive(Default)]
pub struct FakeMcp {
    servers: Vec<(String, Vec<(McpTool, FakeTool)>)>,
}

type FakeTool = Box<dyn Fn(Value) -> Result<Value, String> + Send + Sync>;

impl FakeMcp {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `tool` to `server` (creating the server).
    pub fn tool(
        mut self,
        server: &str,
        tool: McpTool,
        run: impl Fn(Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        let entry = match self.servers.iter().position(|(n, _)| n == server) {
            Some(i) => &mut self.servers[i].1,
            None => {
                self.servers.push((server.to_string(), Vec::new()));
                &mut self.servers.last_mut().expect("just pushed").1
            }
        };
        entry.push((tool, Box::new(run)));
        self
    }

    fn server(&self, name: &str) -> Result<&[(McpTool, FakeTool)], String> {
        self.servers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| t.as_slice())
            .ok_or_else(|| unknown(name))
    }
}

#[async_trait]
impl McpServers for FakeMcp {
    fn names(&self) -> Vec<String> {
        self.servers.iter().map(|(n, _)| n.clone()).collect()
    }

    async fn tools(&self, server: &str) -> Result<Vec<McpTool>, String> {
        Ok(self
            .server(server)?
            .iter()
            .map(|(t, _)| t.clone())
            .collect())
    }

    async fn call(
        &self,
        server: &str,
        tool: &str,
        arguments: Value,
        _redactor: &Redactor,
    ) -> Result<Value, String> {
        let (_, run) = self
            .server(server)?
            .iter()
            .find(|(t, _)| t.name == tool)
            .ok_or_else(|| format!("“{server}” has no tool named `{tool}`"))?;
        run(arguments)
    }
}
