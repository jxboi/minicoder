//! Checking what a plugin's `describe` returns, and turning it into the
//! app's [`NodeDescriptor`]s.

use std::collections::HashSet;

use flow_core::{NodeCategory, NodeDescriptor, PortSpec, PortType};
use serde_json::{Value, json};

use crate::host::wit::{Category, Descriptor, Node, Port, PortKind};

/// Every plugin node's kind starts with this, then `<plugin id>.<kind>`.
pub const KIND_PREFIX: &str = "plugin.";

const MAX_NODES: usize = 64;
const DEFAULT_ICON: &str = "puzzle";

fn ident(s: &str, extra: &[char], max: usize) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && s.len() <= max
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || extra.contains(&c))
}

/// Whether `id` can be a plugin id: lowercase letters, digits and `-`,
/// starting with a letter, at most 40 characters.
pub fn valid_id(id: &str) -> bool {
    ident(id, &['-'], 40)
}

/// Checks a plugin's descriptor and returns its nodes as the app's
/// descriptors, with kinds `plugin.<id>.<kind>`. Every problem is listed.
pub fn validate(d: &Descriptor) -> Result<Vec<NodeDescriptor>, String> {
    let mut problems = Vec::new();
    if !valid_id(&d.id) {
        problems.push(format!(
            "plugin id `{}` must be lowercase letters, digits and `-`, starting with a letter",
            d.id
        ));
    }
    if d.name.trim().is_empty() {
        problems.push("the plugin has no name".into());
    }
    if d.nodes.is_empty() {
        problems.push("the plugin describes no nodes".into());
    }
    if d.nodes.len() > MAX_NODES {
        problems.push(format!("a plugin may describe at most {MAX_NODES} nodes"));
    }
    let mut kinds = HashSet::new();
    let mut nodes = Vec::new();
    for node in &d.nodes {
        if !kinds.insert(node.kind.as_str()) {
            problems.push(format!("node kind `{}` is described twice", node.kind));
        }
        match convert(&d.id, node) {
            Ok(n) => nodes.push(n),
            Err(mut p) => problems.append(&mut p),
        }
    }
    if problems.is_empty() {
        Ok(nodes)
    } else {
        Err(problems.join("; "))
    }
}

fn convert(plugin: &str, node: &Node) -> Result<NodeDescriptor, Vec<String>> {
    let who = format!("node `{}`", node.kind);
    let mut problems = Vec::new();
    if !ident(&node.kind, &['-', '_'], 40) {
        problems.push(format!(
            "{who}: the kind must be lowercase letters, digits, `-` and `_`, starting with a letter"
        ));
    }
    if node.label.trim().is_empty() {
        problems.push(format!("{who} has no label"));
    }
    let category = match node.category {
        Category::Ai => NodeCategory::Ai,
        Category::Logic => NodeCategory::Logic,
        Category::Data => NodeCategory::Data,
        Category::Output => NodeCategory::Output,
    };
    let inputs = ports(&who, "input", &node.inputs, &mut problems);
    let outputs = ports(&who, "output", &node.outputs, &mut problems);
    if inputs.is_empty() {
        problems.push(format!("{who} needs at least one input"));
    }
    match (category == NodeCategory::Output, outputs.is_empty()) {
        (true, false) => problems.push(format!("{who} is an output node, so it has no outputs")),
        (false, true) => problems.push(format!("{who} needs at least one output")),
        _ => {}
    }
    if outputs.iter().any(|p| p.id == flow_core::ERROR_PORT) {
        problems.push(format!(
            "{who}: output `{}` is reserved for errors",
            flow_core::ERROR_PORT
        ));
    }
    let config_schema = match schema(&who, &node.config_schema) {
        Ok(s) => s,
        Err(mut p) => {
            problems.append(&mut p);
            Value::Null
        }
    };
    let icon = node.icon.trim();
    let icon = if !icon.is_empty() && ident(icon, &['-'], 60) {
        icon
    } else {
        DEFAULT_ICON
    };
    let descriptor = NodeDescriptor {
        kind: format!("{KIND_PREFIX}{plugin}.{}", node.kind),
        label: node.label.trim().into(),
        category,
        description: node.description.trim().into(),
        icon: icon.into(),
        inputs,
        outputs,
        outputs_from: None,
        inputs_from: None,
        config_schema,
    };
    if problems.is_empty() {
        // The default config must pass the same check every node's config
        // gets before a run.
        let mut config = descriptor.default_config();
        let report = flow_core::check::check_config(&descriptor, &mut config, &who, false);
        problems.extend(report.issues);
    }
    if problems.is_empty() {
        Ok(descriptor)
    } else {
        Err(problems)
    }
}

fn ports(who: &str, side: &str, ports: &[Port], problems: &mut Vec<String>) -> Vec<PortSpec> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in ports {
        let ok = !p.id.is_empty()
            && p.id.len() <= 40
            && p.id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !ok {
            problems.push(format!(
                "{who}: {side} port `{}` must be letters, digits, `-` and `_`",
                p.id
            ));
        } else if !seen.insert(p.id.as_str()) {
            problems.push(format!("{who}: {side} port `{}` is listed twice", p.id));
        }
        let ty = match p.kind {
            PortKind::Any => PortType::Any,
            PortKind::Text => PortType::Text,
            PortKind::Number => PortType::Number,
            PortKind::Boolean => PortType::Boolean,
            PortKind::Object => PortType::Object,
            PortKind::List => PortType::List,
        };
        let label = if p.label.trim().is_empty() {
            p.id.as_str()
        } else {
            p.label.trim()
        };
        out.push(PortSpec::new(&p.id, label, ty));
    }
    out
}

/// The node's config schema: an `object` schema whose fields each have a
/// supported type, a title and a default of that type. `x-order` is filled
/// in when missing.
fn schema(who: &str, text: &str) -> Result<Value, Vec<String>> {
    let mut schema: Value = serde_json::from_str(text)
        .map_err(|e| vec![format!("{who}: the config schema isn't JSON: {e}")])?;
    if schema["type"] != "object" || !schema["properties"].is_object() {
        return Err(vec![format!(
            "{who}: the config schema must be an object schema with `properties`"
        )]);
    }
    let mut problems = Vec::new();
    let props = schema["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for (key, p) in &props {
        let field = format!("{who}: config field `{key}`");
        if key == flow_core::ON_ERROR {
            problems.push(format!("{field} is reserved"));
            continue;
        }
        if !p["title"].is_string() {
            problems.push(format!("{field} needs a `title`"));
        }
        let default = &p["default"];
        let ok = match p["type"].as_str() {
            Some("string") => default.is_string(),
            Some("number") => default.is_number(),
            Some("integer") => default.is_i64(),
            Some("boolean") => default.is_boolean(),
            Some("array") => default.is_array(),
            _ => {
                problems.push(format!(
                    "{field}: the type must be string, number, integer, boolean or array"
                ));
                continue;
            }
        };
        if !ok {
            problems.push(format!("{field} needs a `default` of its type"));
        }
        if let Some(options) = p["enum"].as_array()
            && !options.contains(default)
        {
            problems.push(format!("{field}: the default isn't one of the options"));
        }
    }
    match schema.get("x-order") {
        None => schema["x-order"] = json!(props.keys().collect::<Vec<_>>()),
        Some(order) => {
            let listed: Option<HashSet<&str>> = order
                .as_array()
                .map(|o| o.iter().filter_map(Value::as_str).collect());
            let fields: HashSet<&str> = props.keys().map(String::as_str).collect();
            if listed.as_ref() != Some(&fields)
                || order.as_array().map(Vec::len) != Some(fields.len())
            {
                problems.push(format!("{who}: `x-order` must list each config field once"));
            }
        }
    }
    if let Some(field) = schema.get("x-summary")
        && !field.as_str().is_some_and(|f| props.contains_key(f))
    {
        problems.push(format!("{who}: `x-summary` must name a config field"));
    }
    if problems.is_empty() {
        Ok(schema)
    } else {
        Err(problems)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: &str, schema: Value) -> Node {
        Node {
            kind: kind.into(),
            label: "Node".into(),
            description: String::new(),
            icon: String::new(),
            category: Category::Data,
            inputs: vec![Port {
                id: "in".into(),
                label: "In".into(),
                kind: PortKind::Any,
            }],
            outputs: vec![Port {
                id: "out".into(),
                label: String::new(),
                kind: PortKind::Text,
            }],
            config_schema: schema.to_string(),
        }
    }

    fn plugin(id: &str, nodes: Vec<Node>) -> Descriptor {
        Descriptor {
            id: id.into(),
            name: "P".into(),
            version: "1".into(),
            description: String::new(),
            nodes,
        }
    }

    fn fields(props: Value) -> Value {
        json!({ "type": "object", "properties": props })
    }

    #[test]
    fn a_good_descriptor_becomes_namespaced_nodes() {
        let d = plugin(
            "text-tools",
            vec![node(
                "slug_it",
                fields(
                    json!({ "mode": { "type": "string", "title": "Mode", "enum": ["a", "b"], "default": "a" } }),
                ),
            )],
        );
        let nodes = validate(&d).unwrap();
        assert_eq!(nodes[0].kind, "plugin.text-tools.slug_it");
        assert_eq!(nodes[0].icon, DEFAULT_ICON);
        assert_eq!(nodes[0].outputs[0].label, "out");
        assert_eq!(nodes[0].config_schema["x-order"], json!(["mode"]));
        assert_eq!(nodes[0].default_config(), json!({ "mode": "a" }));
    }

    #[test]
    fn bad_descriptors_list_every_problem() {
        let d = plugin(
            "Bad Id",
            vec![
                node("x y", fields(json!({}))),
                node("ok", json!({ "type": "array" })),
                node(
                    "ok2",
                    fields(json!({
                        "a": { "type": "string" },
                        "b": { "type": "number", "title": "B", "default": "1" },
                        "c": { "type": "string", "title": "C", "enum": ["x"], "default": "y" },
                        "onError": { "type": "boolean", "title": "E", "default": false },
                    })),
                ),
                node("ok2", fields(json!({}))),
            ],
        );
        let err = validate(&d).unwrap_err();
        for expected in [
            "plugin id `Bad Id`",
            "node `x y`: the kind",
            "node `ok`: the config schema must be an object schema",
            "config field `a` needs a `title`",
            "config field `a` needs a `default`",
            "config field `b` needs a `default`",
            "config field `c`: the default isn't one of the options",
            "config field `onError` is reserved",
            "node kind `ok2` is described twice",
        ] {
            assert!(err.contains(expected), "missing {expected:?} in {err}");
        }
        assert!(
            validate(&plugin("empty", vec![]))
                .unwrap_err()
                .contains("no nodes")
        );
    }

    #[test]
    fn ports_follow_the_catalog_rules() {
        let mut n = node("n", fields(json!({})));
        n.inputs.clear();
        n.outputs.push(Port {
            id: "out".into(),
            label: String::new(),
            kind: PortKind::Any,
        });
        let err = validate(&plugin("p", vec![n])).unwrap_err();
        assert!(err.contains("needs at least one input"), "{err}");
        assert!(err.contains("output port `out` is listed twice"), "{err}");

        let mut sink = node("sink", fields(json!({})));
        sink.category = Category::Output;
        let err = validate(&plugin("p", vec![sink])).unwrap_err();
        assert!(
            err.contains("is an output node, so it has no outputs"),
            "{err}"
        );
    }
}
