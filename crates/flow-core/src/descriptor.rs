use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum NodeCategory {
    Trigger,
    Ai,
    Logic,
    Data,
    Output,
}

/// The type of value a port carries. Ports only connect when the target
/// accepts the source (see [`PortType::accepts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum PortType {
    Any,
    Text,
    Number,
    Boolean,
    Object,
    List,
}

impl PortType {
    /// Whether an input of this type can take a value of type `source`.
    /// `Any` matches everything in both directions, and every value can be
    /// rendered as text. Anything else needs an explicit conversion node.
    pub fn accepts(self, source: PortType) -> bool {
        use PortType::*;
        self == source || self == Any || source == Any || self == Text
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortSpec {
    /// Unique among the node's inputs (or outputs); edges refer to it.
    pub id: String,
    pub label: String,
    #[serde(rename = "type")]
    pub ty: PortType,
    /// Inputs only: whether more than one edge may feed this port.
    #[serde(default)]
    pub multiple: bool,
}

impl PortSpec {
    pub fn new(id: &str, label: &str, ty: PortType) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            ty,
            multiple: false,
        }
    }

    pub fn multiple(mut self) -> Self {
        self.multiple = true;
        self
    }
}

/// Everything the UI needs to show a node type: the palette entry, the
/// card's ports and the inspector form (from `config_schema`). The UI renders
/// everything from descriptors, so adding a node type needs no frontend code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NodeDescriptor {
    /// Stable identifier, e.g. `ai.prompt`.
    pub kind: String,
    pub label: String,
    pub category: NodeCategory,
    pub description: String,
    /// Icon name from the UI's icon set (lucide, kebab-case).
    pub icon: String,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    /// JSON Schema (an `object` schema) for the node's `config`.
    pub config_schema: Value,
}

impl NodeDescriptor {
    pub fn input(&self, id: &str) -> Option<&PortSpec> {
        self.inputs.iter().find(|p| p.id == id)
    }

    pub fn output(&self, id: &str) -> Option<&PortSpec> {
        self.outputs.iter().find(|p| p.id == id)
    }

    /// A config object filled with each property's `default`.
    pub fn default_config(&self) -> Value {
        let mut config = serde_json::Map::new();
        if let Some(props) = self.config_schema["properties"].as_object() {
            for (key, prop) in props {
                if let Some(default) = prop.get("default") {
                    config.insert(key.clone(), default.clone());
                }
            }
        }
        Value::Object(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn port_compatibility() {
        use PortType::*;
        assert!(Text.accepts(Text));
        assert!(Any.accepts(Object));
        assert!(Object.accepts(Any));
        assert!(Text.accepts(Number), "everything renders as text");
        assert!(Text.accepts(List));
        assert!(!Number.accepts(Text));
        assert!(!Object.accepts(List));
        assert!(!List.accepts(Object));
        assert!(!Boolean.accepts(Number));
    }

    #[test]
    fn default_config_collects_property_defaults() {
        let d = NodeDescriptor {
            kind: "x.y".into(),
            label: "X".into(),
            category: NodeCategory::Data,
            description: String::new(),
            icon: "box".into(),
            inputs: vec![],
            outputs: vec![PortSpec::new("out", "Out", PortType::Text)],
            config_schema: json!({
                "type": "object",
                "properties": {
                    "a": { "type": "string", "default": "hi" },
                    "b": { "type": "number" },
                    "c": { "type": "boolean", "default": true }
                }
            }),
        };
        assert_eq!(d.default_config(), json!({ "a": "hi", "c": true }));
        assert_eq!(d.output("out").unwrap().ty, PortType::Text);
        assert!(d.input("out").is_none());
    }

    #[test]
    fn port_serializes_type_field() {
        let p = PortSpec::new("in", "In", PortType::List).multiple();
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({ "id": "in", "label": "In", "type": "list", "multiple": true })
        );
    }
}
