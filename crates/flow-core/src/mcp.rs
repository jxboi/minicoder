//! MCP servers the app connects to. Settings lists them; `ai.mcp_tools`
//! offers a server's tools to an agent and `data.mcp_call` calls one. A
//! server's secrets never sit here: an HTTP server's auth names a
//! connection, and a local server's environment may use
//! `{{ secrets.<name> }}`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How the app reaches a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(export)]
pub enum McpTransport {
    /// A local program the app starts, speaking MCP over stdin and stdout.
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        /// Extra environment variables. Values may use
        /// `{{ secrets.<name> }}`.
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    /// A remote server over streamable HTTP.
    Http {
        url: String,
        /// The connection whose secret authenticates requests; its host
        /// allowlist must include the URL's host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        connection: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpServer {
    /// What nodes reference; unique.
    pub name: String,
    pub transport: McpTransport,
}

/// A tool a server offers, as the inspector and the copilot see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    /// JSON Schema of the tool's arguments.
    #[ts(type = "Record<string, unknown>")]
    pub input_schema: serde_json::Value,
}

impl McpServer {
    /// What's wrong with this server's settings, if anything.
    pub fn check(&self) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("give the server a name".into());
        }
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
        {
            return Err(format!(
                "“{name}”: use letters, digits, spaces, `-`, `_` or `.` in server names"
            ));
        }
        match &self.transport {
            McpTransport::Stdio { command, env, .. } => {
                if command.trim().is_empty() {
                    return Err(format!("“{name}” needs a command to run"));
                }
                if let Some(key) = env.keys().find(|k| k.trim().is_empty() || k.contains('=')) {
                    return Err(format!("“{name}”: `{key}` isn't a variable name"));
                }
            }
            McpTransport::Http { url, .. } => {
                let u = url.trim();
                if !(u.starts_with("https://") || u.starts_with("http://")) {
                    return Err(format!("“{name}”: the URL must start with https://"));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transports_round_trip_and_check() {
        let s: McpServer = serde_json::from_value(serde_json::json!({
            "name": "atlas",
            "transport": { "type": "stdio", "command": "node", "args": ["atlas.mjs"] }
        }))
        .unwrap();
        assert!(s.check().is_ok());
        let http = McpServer {
            name: "remote".into(),
            transport: McpTransport::Http {
                url: "ftp://x".into(),
                connection: None,
            },
        };
        assert!(http.check().unwrap_err().contains("https://"));
    }
}
