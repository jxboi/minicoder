//! `.minicoder` bundles: a workflow, the sub-workflows it calls, and the
//! names of what it needs from the machine it runs on. A bundle never
//! holds a secret: connections and MCP servers are listed by name and
//! kind, and their values stay in the keychain they were set in.
//!
//! The format is JSON. `format` is always [`BUNDLE_FORMAT`]; `version`
//! goes up by one whenever a field changes meaning or a reader would need
//! to know about a new one. A reader takes every version up to its own
//! and refuses newer ones. Fields added with a default don't change the
//! version. See `docs/PHASE-7-BUNDLES.md`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::{ConnectionKind, Issue, Workflow};

/// The value of every bundle's `format` field.
pub const BUNDLE_FORMAT: &str = "minicoder-bundle";

/// The version of bundles that contain only workflows.
pub const WORKFLOW_BUNDLE_VERSION: u32 = 1;

/// The newest bundle version this build reads.
pub const BUNDLE_VERSION: u32 = 2;

/// The file extension for bundles.
pub const BUNDLE_EXTENSION: &str = "minicoder";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Bundle {
    /// Always [`BUNDLE_FORMAT`].
    pub format: String,
    /// See [`BUNDLE_VERSION`].
    pub version: u32,
    /// The version of the app that wrote it.
    pub app_version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The workflow itself.
    pub workflow: Workflow,
    /// Every workflow its Call workflow nodes run, directly or through
    /// another one. Calls name them by their id here.
    #[serde(default)]
    pub workflows: Vec<Workflow>,
    #[serde(default)]
    pub requires: Requirements,
    /// Tests explicitly selected for the main workflow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<BundleTest>>", optional)]
    pub tests: Vec<BundleTest>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BundleTest {
    pub name: String,
    pub trigger_node: String,
    pub input: Value,
    pub redacted: Vec<String>,
    pub expectations: Vec<Value>,
    pub recorded: Value,
}

/// What a bundle's workflows need from the machine that imports them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Requirements {
    #[serde(default)]
    pub connections: Vec<NeededConnection>,
    #[serde(default)]
    pub mcp_servers: Vec<NeededMcpServer>,
    /// Every node kind used, sorted.
    #[serde(default)]
    pub node_kinds: Vec<String>,
}

/// A connection a workflow uses: as an HTTP node's auth, or in a template
/// as `{{ secrets.<name> }}`. Never its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NeededConnection {
    pub name: String,
    /// How the exporting machine's connection sends its secret, when it
    /// had one by that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<ConnectionKind>,
}

/// An MCP server a workflow's MCP nodes use. Never its command, URL or
/// environment, which may hold secrets or paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NeededMcpServer {
    pub name: String,
    /// `stdio` or `http`, when the exporting machine had one by that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transport: Option<String>,
}

/// What importing a bundle did, and what's left for the user to set up.
/// Nothing here fails an import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportReport {
    /// The new id of the bundle's main workflow.
    pub workflow_id: String,
    /// Its name here (a suffix is added when the name was taken).
    pub name: String,
    /// Every workflow saved: the main one first, then the sub-workflows.
    pub imported: Vec<ImportedWorkflow>,
    /// Connections none of this machine's have the name of.
    pub missing_connections: Vec<NeededConnection>,
    /// MCP servers none of this machine's have the name of.
    pub missing_mcp_servers: Vec<NeededMcpServer>,
    /// Node kinds this build doesn't have.
    pub unknown_kinds: Vec<String>,
    /// What the validator found in the imported workflows, by label.
    pub issues: Vec<Issue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportedWorkflow {
    pub id: String,
    pub name: String,
}

/// A bundle the app ships, built from the workflows in `docs/examples`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Template {
    /// The example file's name, without `.json`.
    pub id: String,
    pub name: String,
    pub description: String,
    pub requires: Requirements,
    pub node_count: u32,
    /// The Outlook reply check reads message text and uses an AI provider.
    #[serde(default)]
    pub outlook_message_text: bool,
    /// The Gmail reply check reads message text and uses an AI provider.
    #[serde(default)]
    pub gmail_message_text: bool,
    /// The names of the sub-workflows it brings along.
    pub sub_workflows: Vec<String>,
}
