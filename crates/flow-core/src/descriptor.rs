use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeCategory {
    Trigger,
    Ai,
    Logic,
    Data,
    Output,
}

/// What the palette needs to show a node type. The UI renders everything
/// from descriptors, so adding a node type needs no frontend change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDescriptor {
    /// Stable identifier, e.g. `ai.prompt`.
    pub kind: String,
    pub label: String,
    pub category: NodeCategory,
    pub description: String,
    /// Icon name from the UI's icon set (lucide, kebab-case).
    pub icon: String,
}
