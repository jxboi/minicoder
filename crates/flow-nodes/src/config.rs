//! Typed node configs. A node declares a `#[derive(Deserialize)]` struct
//! with `#[serde(default, rename_all = "camelCase")]` and a `Default` that
//! matches its schema's defaults, then reads its config with [`parse`]
//! instead of indexing JSON by string. The catalog test checks each typed
//! config against its descriptor (see [`TYPED`]), so code and schema can't
//! drift apart unnoticed.

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::NodeError;

/// A node's config as `T`. Missing fields take `T`'s defaults; a field of
/// the wrong type is an error naming it.
pub fn parse<T: DeserializeOwned>(config: &Value) -> Result<T, NodeError> {
    let config = if config.is_null() {
        &Value::Object(Default::default())
    } else {
        config
    };
    T::deserialize(config).map_err(|e| NodeError::new(format!("invalid settings: {e}")))
}

/// Kinds whose executors read a typed config, with a check that the
/// config's `Default` equals what the descriptor's schema defaults parse
/// to.
#[cfg(test)]
type DefaultsCheck = fn(&Value) -> Result<(), String>;

#[cfg(test)]
pub(crate) const TYPED: &[(&str, DefaultsCheck)] = &[
    (
        "output.display",
        same_defaults::<crate::nodes::DisplayConfig>,
    ),
    ("logic.delay", same_defaults::<crate::nodes::DelayConfig>),
    ("logic.switch", same_defaults::<crate::nodes::SwitchConfig>),
    (
        "output.write_file",
        same_defaults::<crate::nodes::WriteFileConfig>,
    ),
    (
        "data.read_file",
        same_defaults::<crate::nodes::ReadFileConfig>,
    ),
    ("data.http", same_defaults::<crate::nodes::HttpConfig>),
    (
        "data.github_issues",
        same_defaults::<crate::nodes::GithubIssuesConfig>,
    ),
    ("output.notify", same_defaults::<crate::nodes::NotifyConfig>),
    ("ai.embed", same_defaults::<crate::nodes::EmbedConfig>),
    ("logic.loop", same_defaults::<crate::nodes::LoopConfig>),
    (
        "logic.call_workflow",
        same_defaults::<crate::nodes::CallWorkflowConfig>,
    ),
    ("data.parse", same_defaults::<crate::nodes::ParseConfig>),
    ("data.index", same_defaults::<crate::nodes::IndexConfig>),
    (
        "data.retrieve",
        same_defaults::<crate::nodes::RetrieveConfig>,
    ),
    ("ai.agent", same_defaults::<crate::nodes::AgentConfig>),
    (
        "ai.mcp_tools",
        same_defaults::<crate::nodes::McpToolsConfig>,
    ),
    (
        "data.mcp_call",
        same_defaults::<crate::nodes::McpCallConfig>,
    ),
    (
        "data.fetch_page",
        same_defaults::<crate::nodes::FetchPageConfig>,
    ),
    (
        "data.list_dir",
        same_defaults::<crate::nodes::ListDirConfig>,
    ),
    ("data.kv_get", same_defaults::<crate::nodes::KvGetConfig>),
    ("data.kv_set", same_defaults::<crate::nodes::KvSetConfig>),
    (
        "data.mini_app_summary",
        same_defaults::<crate::nodes::MiniAppSummaryConfig>,
    ),
];

#[cfg(test)]
fn same_defaults<T>(schema_defaults: &Value) -> Result<(), String>
where
    T: DeserializeOwned + Default + PartialEq + std::fmt::Debug,
{
    let parsed: T = parse(schema_defaults).map_err(|e| e.to_string())?;
    let coded = T::default();
    if parsed == coded {
        Ok(())
    } else {
        Err(format!(
            "schema defaults {parsed:?} != code defaults {coded:?}"
        ))
    }
}
