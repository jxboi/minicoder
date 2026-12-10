//! Building blocks for node descriptors: config-schema field helpers and
//! the [`Spec`] builder. Each node module declares its descriptor with
//! these, next to its executor.

use flow_core::{NodeCategory, NodeDescriptor, PortSpec, PortType};
use serde_json::{Value, json};

/// Offered in the model field; any other model name works too.
pub const MODELS: &[&str] = &[
    "anthropic/claude-sonnet-5.5",
    "anthropic/claude-opus-5.5",
    "anthropic/claude-haiku-5.5",
    "claude-sonnet-5-5",
    "claude-opus-5-5",
    "claude-haiku-5-5",
    "gpt-5",
    "gpt-5-mini",
    "llama3.2",
    "qwen3",
];

/// Free text with suggestions; empty means the provider's default model
/// from Settings.
pub fn model() -> Value {
    json!({
        "type": "string",
        "title": "Model",
        "default": "",
        "x-placeholder": "Default from Settings",
        "x-suggestions": MODELS,
    })
}

pub fn provider() -> Value {
    about(
        choice(
            "Provider",
            &["default", "openrouter", "anthropic", "openai", "ollama"],
            "default",
        ),
        "“default” follows the model name, else Settings.",
    )
}

/// A string field. `widget` is a UI hint: `textarea`, `code` or `template`.
pub fn text(title: &str, default: &str, widget: Option<&str>) -> Value {
    let mut v = json!({ "type": "string", "title": title, "default": default });
    if let Some(w) = widget {
        v["x-widget"] = json!(w);
    }
    v
}

pub fn choice(title: &str, options: &[&str], default: &str) -> Value {
    json!({ "type": "string", "title": title, "enum": options, "default": default })
}

pub fn number(title: &str, min: f64, max: f64, default: f64) -> Value {
    json!({ "type": "number", "title": title, "minimum": min, "maximum": max, "default": default })
}

pub fn integer(title: &str, min: i64, max: i64, default: i64) -> Value {
    json!({ "type": "integer", "title": title, "minimum": min, "maximum": max, "default": default })
}

pub fn boolean(title: &str, default: bool) -> Value {
    json!({ "type": "boolean", "title": title, "default": default })
}

pub fn string_list(title: &str, default: &[&str]) -> Value {
    json!({ "type": "array", "title": title, "items": { "type": "string" }, "default": default })
}

pub fn key_values(title: &str) -> Value {
    json!({
        "type": "array",
        "title": title,
        "items": {
            "type": "object",
            "properties": {
                "key": { "type": "string", "title": "Key" },
                "value": { "type": "string", "title": "Value" }
            }
        },
        "default": []
    })
}

/// Values offered as you type; any other value is allowed too.
pub fn suggest(mut field: Value, options: &[&str]) -> Value {
    field["x-suggestions"] = json!(options);
    field
}

pub fn placeholder(mut field: Value, text: &str) -> Value {
    field["x-placeholder"] = json!(text);
    field
}

/// Shown only once `other` (a sibling setting) is set, e.g. Ask's **Save
/// the answer as a record** once a mini app is picked.
pub fn requires(mut field: Value, other: &str) -> Value {
    field["x-requires"] = Value::String(other.into());
    field
}

/// A field the inspector doesn't show: set alongside another field by its
/// widget (e.g. a folder's name with its id).
pub fn hidden(mut field: Value) -> Value {
    field["x-hidden"] = json!(true);
    field
}

/// Adds a description to a field schema.
pub fn about(mut field: Value, description: &str) -> Value {
    field["description"] = json!(description);
    field
}

pub fn schema(fields: Vec<(&str, Value)>) -> Value {
    let order: Vec<&str> = fields.iter().map(|(k, _)| *k).collect();
    let properties: serde_json::Map<String, Value> = fields
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    // JSON objects are unordered, so the form order travels separately.
    json!({ "type": "object", "properties": properties, "x-order": order })
}

pub fn port(id: &str, label: &str, ty: PortType) -> PortSpec {
    PortSpec::new(id, label, ty)
}

/// A node type's descriptor under construction; see [`def`], [`io`], [`cfg`].
pub struct Spec {
    pub(crate) kind: &'static str,
    label: &'static str,
    category: NodeCategory,
    description: &'static str,
    icon: &'static str,
    inputs: Vec<PortSpec>,
    outputs: Vec<PortSpec>,
    config: Vec<(&'static str, Value)>,
    summary: Option<&'static str>,
    outputs_from: Option<flow_core::PortsFrom>,
    inputs_from: Option<flow_core::PortsFrom>,
}

pub fn def(
    kind: &'static str,
    label: &'static str,
    category: NodeCategory,
    description: &'static str,
    icon: &'static str,
) -> Spec {
    Spec {
        kind,
        label,
        category,
        description,
        icon,
        inputs: vec![],
        outputs: vec![],
        config: vec![],
        summary: None,
        outputs_from: None,
        inputs_from: None,
    }
}

/// Sets a spec's ports.
pub fn io(spec: Spec, inputs: Vec<PortSpec>, outputs: Vec<PortSpec>) -> Spec {
    Spec {
        inputs,
        outputs,
        ..spec
    }
}

/// Sets a spec's config fields, in form order.
pub fn cfg(spec: Spec, config: Vec<(&'static str, Value)>) -> Spec {
    Spec { config, ..spec }
}

impl Spec {
    /// The config field a node card shows under its ports, where the first
    /// string field isn't the most telling one.
    pub fn summary(mut self, field: &'static str) -> Self {
        self.summary = Some(field);
        self
    }

    /// Adds one output port per entry of the config list `field`, with id
    /// `prefix` + the entry, before the fixed outputs.
    pub fn outputs_from(mut self, field: &str, prefix: &str, ty: PortType) -> Self {
        self.outputs_from = Some(flow_core::PortsFrom {
            field: field.into(),
            prefix: prefix.into(),
            ty,
        });
        self
    }

    /// Adds one input port per entry of the config list `field`, with id
    /// `prefix` + the entry, after the fixed inputs.
    pub fn inputs_from(mut self, field: &str, prefix: &str, ty: PortType) -> Self {
        self.inputs_from = Some(flow_core::PortsFrom {
            field: field.into(),
            prefix: prefix.into(),
            ty,
        });
        self
    }

    pub fn build(self) -> NodeDescriptor {
        let mut config_schema = schema(self.config);
        if let Some(field) = self.summary {
            config_schema["x-summary"] = json!(field);
        }
        NodeDescriptor {
            kind: self.kind.into(),
            label: self.label.into(),
            category: self.category,
            description: self.description.into(),
            icon: self.icon.into(),
            inputs: self.inputs,
            outputs: self.outputs,
            outputs_from: self.outputs_from,
            inputs_from: self.inputs_from,
            config_schema,
        }
    }
}
