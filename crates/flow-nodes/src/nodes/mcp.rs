//! MCP nodes: MCP tools offers a server's tools to the agent whose Tools
//! port it's wired to, and MCP call calls one tool directly. Both talk to
//! servers through [`McpServers`].

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{input, out, scope_with_input};
use crate::template;
use crate::{
    McpServers, NamedTool, NodeContext, NodeError, NodeExecutor, Ports, RunPolicy, ToolShape,
};

/// MCP servers can be slow to start (an `npx` download); give calls room.
fn mcp_policy(config: &Value) -> RunPolicy {
    let mut policy = RunPolicy::from_config(config);
    if config["timeoutSeconds"].is_null() {
        policy.timeout = Some(std::time::Duration::from_secs(120));
    }
    policy
}

fn server_name(server: &str) -> Result<&str, NodeError> {
    let server = server.trim();
    if server.is_empty() {
        return Err(NodeError::new(
            "pick an MCP server (add one in Settings → MCP servers)",
        ));
    }
    Ok(server)
}

/// Offers an MCP server's tools to an agent.
pub struct McpTools(pub Arc<dyn McpServers>);

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct McpToolsConfig {
    pub server: String,
    /// The tools to offer; empty offers them all.
    pub tools: Vec<String>,
}

impl McpTools {
    async fn offered(&self, cfg: &McpToolsConfig) -> Result<Vec<crate::McpTool>, String> {
        let server = server_name(&cfg.server).map_err(|e| e.0)?;
        let all = self.0.tools(server).await?;
        let picked: Vec<&str> = cfg
            .tools
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .collect();
        if picked.is_empty() {
            return Ok(all);
        }
        if let Some(missing) = picked.iter().find(|p| !all.iter().any(|t| t.name == **p)) {
            return Err(format!("“{server}” has no tool named `{missing}`"));
        }
        Ok(all
            .into_iter()
            .filter(|t| picked.contains(&t.name.as_str()))
            .collect())
    }
}

#[async_trait]
impl NodeExecutor for McpTools {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: McpToolsConfig = crate::config::parse(config)?;
        let call = input(&inputs);
        let Some(tool) = call["tool"].as_str() else {
            return Err(NodeError::new(
                "MCP tools only runs when an agent calls one of its tools: wire it to an Agent's Tools port, or use MCP call to call a tool directly",
            ));
        };
        let offered = self.offered(&cfg).await.map_err(NodeError)?;
        if !offered.iter().any(|t| t.name == tool) {
            return Err(NodeError(format!(
                "`{tool}` isn't one of the tools offered here"
            )));
        }
        let arguments = match &call["arguments"] {
            Value::Null => json!({}),
            v => v.clone(),
        };
        let server = server_name(&cfg.server)?;
        let result = self
            .0
            .call(server, tool, arguments, &ctx.redactor)
            .await
            .map_err(NodeError)?;
        Ok(out("out", result))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        mcp_policy(config)
    }

    async fn tool_set(&self, config: &Value) -> Option<Result<Vec<NamedTool>, String>> {
        let cfg: McpToolsConfig = match crate::config::parse(config) {
            Ok(c) => c,
            Err(e) => return Some(Err(e.0)),
        };
        Some(self.offered(&cfg).await.map(|tools| {
            tools
                .into_iter()
                .map(|t| NamedTool {
                    shape: ToolShape {
                        description: if t.description.trim().is_empty() {
                            format!(
                                "The `{}` tool of the {} MCP server.",
                                t.name,
                                cfg.server.trim()
                            )
                        } else {
                            t.description
                        },
                        input_schema: t.input_schema,
                    },
                    name: t.name,
                })
                .collect()
        }))
    }
}

/// Calls one tool on an MCP server with templated arguments.
pub struct McpCall(pub Arc<dyn McpServers>);

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct McpCallConfig {
    pub server: String,
    pub tool: String,
    /// A template that makes a JSON object.
    pub arguments: String,
}

impl Default for McpCallConfig {
    fn default() -> Self {
        Self {
            server: String::new(),
            tool: String::new(),
            arguments: "{{ input }}".into(),
        }
    }
}

#[async_trait]
impl NodeExecutor for McpCall {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: McpCallConfig = crate::config::parse(config)?;
        let server = server_name(&cfg.server)?;
        let tool = cfg.tool.trim();
        if tool.is_empty() {
            return Err(NodeError::new("pick the tool to call"));
        }
        let scope = scope_with_input(&ctx.scope, &inputs);
        let arguments = match template::eval(&cfg.arguments, &scope)? {
            Value::Null => json!({}),
            Value::String(s) if s.trim().is_empty() => json!({}),
            Value::String(s) => serde_json::from_str(&s)
                .map_err(|e| NodeError(format!("the arguments aren't a JSON object ({e})")))?,
            other => other,
        };
        if !arguments.is_object() {
            return Err(NodeError::new("the arguments must be a JSON object"));
        }
        let result = self
            .0
            .call(server, tool, arguments, &ctx.redactor)
            .await
            .map_err(NodeError)?;
        Ok(out("out", result))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        mcp_policy(config)
    }
}

fn server_field() -> Value {
    json!({
        "type": "string",
        "title": "Server",
        "default": "",
        "x-widget": "mcp_server",
        "description": "An MCP server from Settings → MCP servers.",
    })
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        "ai.mcp_tools",
                        "MCP tools",
                        Ai,
                        "Offer an MCP server's tools to an agent",
                        "plug",
                    ),
                    vec![port("in", "Call", Object)],
                    vec![port("out", "Result", Any)],
                ),
                vec![
                    ("server", server_field()),
                    (
                        "tools",
                        about(
                            json!({ "type": "array", "title": "Tools", "items": { "type": "string" }, "default": [], "x-widget": "mcp_tools" }),
                            "The tools the agent may call. Leave empty to offer them all. Wire this node to an Agent's Tools port.",
                        ),
                    ),
                ],
            )
            .summary("server"),
            |deps| Arc::new(McpTools(deps.mcp.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "data.mcp_call",
                        "MCP call",
                        Data,
                        "Call one tool on an MCP server",
                        "plug-zap",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("out", "Result", Any)],
                ),
                vec![
                    ("server", server_field()),
                    (
                        "tool",
                        about(
                            json!({ "type": "string", "title": "Tool", "default": "", "x-widget": "mcp_tool" }),
                            "The tool's name, as the server lists it.",
                        ),
                    ),
                    (
                        "arguments",
                        about(
                            text("Arguments", "{{ input }}", Some("template")),
                            "A JSON object, e.g. {\"city\": \"{{ input.city }}\"}. {{ input }} passes an object input as is.",
                        ),
                    ),
                ],
            )
            .summary("tool"),
            |deps| Arc::new(McpCall(deps.mcp.clone())),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FakeMcp, McpTool};

    fn atlas() -> Arc<dyn McpServers> {
        let tool = |name: &str, description: &str| McpTool {
            name: name.into(),
            description: description.into(),
            input_schema: json!({ "type": "object", "properties": { "country": { "type": "string" } } }),
        };
        Arc::new(
            FakeMcp::new()
                .tool(
                    "atlas",
                    tool("capital_of", "The capital of a country."),
                    |args| match args["country"].as_str() {
                        Some("Norway") => Ok(json!("Oslo")),
                        Some(other) => Err(format!("no capital known for {other}")),
                        None => Err("country is required".into()),
                    },
                )
                .tool("atlas", tool("population", ""), |_| Ok(json!(709_000))),
        )
    }

    #[tokio::test]
    async fn mcp_tools_lists_a_subset_and_runs_the_call_it_gets() {
        let node = McpTools(atlas());
        let all = node
            .tool_set(&json!({ "server": "atlas" }))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(
            all[1].shape.description,
            "The `population` tool of the atlas MCP server."
        );

        let config = json!({ "server": "atlas", "tools": ["capital_of"] });
        let some = node.tool_set(&config).await.unwrap().unwrap();
        assert_eq!(some.len(), 1);
        assert_eq!(some[0].name, "capital_of");
        assert_eq!(
            some[0].shape.input_schema["properties"]["country"]["type"],
            "string"
        );

        let ctx = NodeContext::detached(json!({}));
        let call = json!({ "tool": "capital_of", "arguments": { "country": "Norway" } });
        let got = node.execute(out("in", call), &config, &ctx).await.unwrap();
        assert_eq!(got["out"], json!("Oslo"));

        // A tool outside the subset, a tool error, and a run without an agent.
        let call = json!({ "tool": "population", "arguments": {} });
        let err = node
            .execute(out("in", call), &config, &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("isn't one of the tools offered"), "{err}");
        let call = json!({ "tool": "capital_of", "arguments": { "country": "Atlantis" } });
        let err = node
            .execute(out("in", call), &config, &ctx)
            .await
            .unwrap_err();
        assert_eq!(err.0, "no capital known for Atlantis");
        let err = node
            .execute(out("in", json!("hi")), &config, &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("Tools port"), "{err}");

        let missing = node
            .tool_set(&json!({ "server": "atlas", "tools": ["nope"] }))
            .await
            .unwrap()
            .unwrap_err();
        assert!(missing.contains("no tool named `nope`"), "{missing}");
        let unknown = node
            .tool_set(&json!({ "server": "ghost" }))
            .await
            .unwrap()
            .unwrap_err();
        assert!(unknown.contains("no MCP server named “ghost”"), "{unknown}");
    }

    #[tokio::test]
    async fn mcp_call_renders_its_arguments() {
        let node = McpCall(atlas());
        let ctx = NodeContext::detached(json!({}));
        let config = json!({
            "server": "atlas",
            "tool": "capital_of",
            "arguments": "{\"country\": \"{{ input.name }}\"}",
        });
        let got = node
            .execute(out("in", json!({ "name": "Norway" })), &config, &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"], json!("Oslo"));

        // The default passes an object input through.
        let config = json!({ "server": "atlas", "tool": "capital_of" });
        let got = node
            .execute(out("in", json!({ "country": "Norway" })), &config, &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"], json!("Oslo"));

        let err = node
            .execute(out("in", json!([1])), &config, &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("must be a JSON object"), "{err}");
        let err = node
            .execute(out("in", json!({})), &json!({ "server": "atlas" }), &ctx)
            .await
            .unwrap_err();
        assert_eq!(err.0, "pick the tool to call");
        let err = node
            .execute(out("in", json!({})), &json!({}), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.starts_with("pick an MCP server"), "{err}");
    }
}
