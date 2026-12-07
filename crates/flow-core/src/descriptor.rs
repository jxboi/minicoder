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

/// Output ports a node grows from its config: one per distinct, non-empty
/// string in the config list `field`, with id `prefix` + the string and the
/// string as its label. Switch uses it for one port per case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortsFrom {
    pub field: String,
    pub prefix: String,
    #[serde(rename = "type")]
    pub ty: PortType,
}

impl PortsFrom {
    /// The ports `config` asks for, in config order.
    pub fn ports(&self, config: &Value) -> Vec<PortSpec> {
        let mut seen = std::collections::HashSet::new();
        config[self.field.as_str()]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|v| !v.trim().is_empty() && seen.insert(*v))
            .map(|v| PortSpec::new(&format!("{}{v}", self.prefix), v, self.ty))
            .collect()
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
    /// More outputs derived from the node's config, listed before
    /// `outputs`; see [`NodeDescriptor::outputs_for`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outputs_from: Option<PortsFrom>,
    /// More inputs derived from the node's config, listed after `inputs`;
    /// see [`NodeDescriptor::inputs_for`]. **Add to mini app** takes one
    /// per field of its mini app this way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub inputs_from: Option<PortsFrom>,
    /// JSON Schema (an `object` schema) for the node's `config`.
    pub config_schema: Value,
}

/// The output a node grows when its config sets [`ON_ERROR`]: a failure
/// goes there as `{ error, input }` instead of failing the run.
pub const ERROR_PORT: &str = "error";

/// The config flag, available on every node but triggers, that adds the
/// [`ERROR_PORT`] output.
pub const ON_ERROR: &str = "onError";

/// Whether `config` turns on the error output.
pub fn routes_errors(config: &Value) -> bool {
    config[ON_ERROR].as_bool() == Some(true)
}

impl NodeDescriptor {
    pub fn input(&self, id: &str) -> Option<&PortSpec> {
        self.inputs.iter().find(|p| p.id == id)
    }

    /// The input ports of a node with this `config`: the fixed ones, then
    /// those derived from it.
    pub fn inputs_for(&self, config: &Value) -> Vec<PortSpec> {
        let mut ports = self.inputs.clone();
        if let Some(from) = &self.inputs_from {
            ports.extend(
                from.ports(config)
                    .into_iter()
                    .filter(|p| self.input(&p.id).is_none()),
            );
        }
        ports
    }

    /// The input port `id` of a node with this `config`.
    pub fn input_for(&self, config: &Value, id: &str) -> Option<PortSpec> {
        if let Some(p) = self.input(id) {
            return Some(p.clone());
        }
        let from = self.inputs_from.as_ref()?;
        id.strip_prefix(from.prefix.as_str())?;
        from.ports(config).into_iter().find(|p| p.id == id)
    }

    /// A fixed output port. Nodes with [`PortsFrom`] have more; see
    /// [`NodeDescriptor::output_for`].
    pub fn output(&self, id: &str) -> Option<&PortSpec> {
        self.outputs.iter().find(|p| p.id == id)
    }

    /// The output ports of a node with this `config`: those derived from
    /// it first, then the fixed ones.
    pub fn outputs_for(&self, config: &Value) -> Vec<PortSpec> {
        let mut ports = self
            .outputs_from
            .as_ref()
            .map(|from| from.ports(config))
            .unwrap_or_default();
        ports.retain(|p| self.output(&p.id).is_none());
        ports.extend(self.outputs.iter().cloned());
        if let Some(error) = self.error_output(config) {
            ports.push(error);
        }
        ports
    }

    /// The error output, when `config` asks for one.
    fn error_output(&self, config: &Value) -> Option<PortSpec> {
        (self.category != NodeCategory::Trigger && routes_errors(config))
            .then(|| PortSpec::new(ERROR_PORT, "Error", PortType::Object))
    }

    /// The output port `id` of a node with this `config`.
    pub fn output_for(&self, config: &Value, id: &str) -> Option<PortSpec> {
        if let Some(p) = self.output(id) {
            return Some(p.clone());
        }
        if id == ERROR_PORT {
            return self.error_output(config);
        }
        let from = self.outputs_from.as_ref()?;
        id.strip_prefix(from.prefix.as_str())?;
        from.ports(config).into_iter().find(|p| p.id == id)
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
            outputs_from: None,
            inputs_from: None,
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
    fn outputs_can_grow_from_config() {
        let d = NodeDescriptor {
            kind: "logic.switch".into(),
            label: "Switch".into(),
            category: NodeCategory::Logic,
            description: String::new(),
            icon: "split".into(),
            inputs: vec![],
            outputs: vec![PortSpec::new("default", "Default", PortType::Any)],
            outputs_from: Some(PortsFrom {
                field: "cases".into(),
                prefix: "case:".into(),
                ty: PortType::Any,
            }),
            inputs_from: None,
            config_schema: json!({}),
        };
        let config = json!({ "cases": ["a", "", "b", "a", 3] });
        let ids: Vec<_> = d.outputs_for(&config).into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["case:a", "case:b", "default"]);
        assert_eq!(d.output_for(&config, "case:b").unwrap().label, "b");
        assert!(d.output_for(&config, "case:c").is_none());
        assert!(d.output_for(&json!({}), "default").is_some());
        assert_eq!(d.outputs_for(&json!(null)).len(), 1);
    }

    #[test]
    fn inputs_can_grow_from_config() {
        let d = NodeDescriptor {
            kind: "output.mini_app_add".into(),
            label: "Add to mini app".into(),
            category: NodeCategory::Output,
            description: String::new(),
            icon: "table".into(),
            inputs: vec![PortSpec::new("values", "Values", PortType::Object)],
            outputs: vec![],
            outputs_from: None,
            inputs_from: Some(PortsFrom {
                field: "fields".into(),
                prefix: String::new(),
                ty: PortType::Any,
            }),
            config_schema: json!({}),
        };
        let config = json!({ "fields": ["email", "values", "name"] });
        let ids: Vec<_> = d.inputs_for(&config).into_iter().map(|p| p.id).collect();
        assert_eq!(
            ids,
            ["values", "email", "name"],
            "a field can't hide a fixed input"
        );
        assert_eq!(d.input_for(&config, "email").unwrap().ty, PortType::Any);
        assert!(d.input_for(&config, "phone").is_none());
        assert!(d.input_for(&json!({}), "values").is_some());
    }

    #[test]
    fn on_error_adds_an_error_output() {
        let mut d = NodeDescriptor {
            kind: "data.http".into(),
            label: "HTTP".into(),
            category: NodeCategory::Data,
            description: String::new(),
            icon: "globe".into(),
            inputs: vec![],
            outputs: vec![PortSpec::new("out", "Out", PortType::Any)],
            outputs_from: None,
            inputs_from: None,
            config_schema: json!({}),
        };
        let on = json!({ "onError": true });
        let ids: Vec<_> = d.outputs_for(&on).into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["out", "error"]);
        assert_eq!(d.output_for(&on, "error").unwrap().ty, PortType::Object);
        assert!(d.output_for(&json!({}), "error").is_none());
        assert!(
            d.output_for(&json!({ "onError": "yes" }), "error")
                .is_none()
        );
        d.category = NodeCategory::Trigger;
        assert!(d.output_for(&on, "error").is_none(), "triggers can't fail");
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
