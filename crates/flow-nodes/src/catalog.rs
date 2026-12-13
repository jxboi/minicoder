//! The built-in catalog: every node type's descriptor, in palette order.
//! Each descriptor is declared next to its executor in [`crate::nodes`].

#[cfg(test)]
use flow_core::NodeCategory;
use flow_core::NodeDescriptor;

pub fn catalog() -> Vec<NodeDescriptor> {
    crate::nodes::builtins()
        .into_iter()
        .map(|b| b.descriptor)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn named_kinds_exist_and_every_kind_runs() {
        let catalog: HashSet<_> = catalog().into_iter().map(|n| n.kind).collect();
        for kind in crate::kinds::ALL {
            assert!(catalog.contains(*kind), "{kind} is not in the catalog");
        }
        let registry = crate::Registry::builtin();
        let runnable: HashSet<_> = registry.runnable_kinds().into_iter().collect();
        let mut planned: Vec<_> = catalog
            .iter()
            .map(String::as_str)
            .filter(|k| !runnable.contains(k))
            .collect();
        planned.sort_unstable();
        assert!(
            planned.is_empty(),
            "every built-in kind should run; these have no executor: {planned:?}"
        );
    }

    #[test]
    fn typed_configs_match_their_schema_defaults() {
        let catalog = catalog();
        for (kind, check) in crate::config::TYPED {
            let d = catalog.iter().find(|d| d.kind == *kind).expect(kind);
            if let Err(e) = check(&d.default_config()) {
                panic!("{kind}: {e}");
            }
        }
    }

    #[test]
    fn kinds_are_unique_and_prefixed_by_category() {
        let nodes = catalog();
        let kinds: HashSet<_> = nodes.iter().map(|n| n.kind.as_str()).collect();
        assert_eq!(kinds.len(), nodes.len());
        for n in &nodes {
            let prefix = match n.category {
                NodeCategory::Trigger => "trigger.",
                NodeCategory::Ai => "ai.",
                NodeCategory::Logic => "logic.",
                NodeCategory::Data => "data.",
                NodeCategory::Output => "output.",
            };
            assert!(n.kind.starts_with(prefix), "{} has wrong prefix", n.kind);
        }
    }

    #[test]
    fn ports_are_well_formed() {
        for n in catalog() {
            // Ports grown from config (a Switch's cases, a mini app's
            // fields) never take the place of a fixed one.
            for from in [&n.inputs_from, &n.outputs_from].into_iter().flatten() {
                assert!(
                    n.config_schema["properties"][from.field.as_str()]["type"] == "array",
                    "{}: {} is a list",
                    n.kind,
                    from.field
                );
            }
            for ports in [&n.inputs, &n.outputs] {
                let ids: HashSet<_> = ports.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ids.len(), ports.len(), "{}: duplicate port id", n.kind);
            }
            assert!(n.outputs.iter().all(|p| !p.multiple), "{}", n.kind);
            let is_trigger = n.category == NodeCategory::Trigger;
            assert_eq!(n.inputs.is_empty(), is_trigger, "{}: inputs", n.kind);
            let expected_output = match n.kind.as_str() {
                crate::kinds::DISPLAY => Some("display"),
                crate::nodes::notion::write::CREATE | crate::nodes::notion::write::UPDATE => {
                    Some("out")
                }
                _ => None,
            };
            if n.kind == crate::kinds::MINI_APP_FIND {
                // Up to the limit, and every match.
                let ids: Vec<_> = n.outputs.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ids, ["records", "count"], "{}", n.kind);
            } else if n.kind == crate::kinds::ASK {
                // Values prefills Ask with mini app's form.
                let ins: Vec<_> = n.inputs.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ins, ["in", "values"], "{}", n.kind);
                let ids: Vec<_> = n.outputs.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ids, ["answers", "timeout"], "{}", n.kind);
            } else if n.kind == crate::kinds::MINI_APP_ADD {
                // The record it added and its status, or what was wrong.
                let ids: Vec<_> = n.outputs.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ids, ["record", "status", "errors"], "{}", n.kind);
            } else if n.kind == crate::kinds::LIST_ADD || n.kind == crate::kinds::LIST_REMOVE {
                // The membership, and whether anything changed.
                let ids: Vec<_> = n.outputs.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ids, ["member", "changed"], "{}", n.kind);
            } else if n.kind == crate::kinds::LIST_EMAIL {
                // How many were queued or sent, and their outbox rows.
                let ids: Vec<_> = n.outputs.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ids, ["sent", "emails"], "{}", n.kind);
            } else if n.kind == crate::kinds::MINI_APP_EMAIL {
                // Its outbox row, or why it wasn't sent.
                let ids: Vec<_> = n.outputs.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ids, ["sent", "error"], "{}", n.kind);
            } else if let Some(port) = expected_output {
                assert_eq!(n.outputs.len(), 1, "{}: outputs", n.kind);
                assert_eq!(n.outputs[0].id, port, "{}: output port", n.kind);
            } else {
                let is_sink = n.category == NodeCategory::Output;
                assert_eq!(n.outputs.is_empty(), is_sink, "{}: outputs", n.kind);
            }
        }
    }

    #[test]
    fn config_schemas_are_ordered_objects_with_valid_defaults() {
        for n in catalog() {
            let s = &n.config_schema;
            assert_eq!(s["type"], "object", "{}", n.kind);
            let props = s["properties"].as_object().unwrap();
            let order: Vec<&str> = s["x-order"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| k.as_str().unwrap())
                .collect();
            assert_eq!(order.len(), props.len(), "{}: x-order", n.kind);
            for key in &order {
                let p = &props[*key];
                assert!(p["title"].is_string(), "{}.{key}: title", n.kind);
                let default = &p["default"];
                let ok = match p["type"].as_str().unwrap() {
                    "string" => default.is_string(),
                    "number" => default.is_number(),
                    "integer" => default.is_i64(),
                    "boolean" => default.is_boolean(),
                    "array" => default.is_array(),
                    other => panic!("{}.{key}: unexpected type {other}", n.kind),
                };
                assert!(ok, "{}.{key}: default has the wrong type", n.kind);
                if let Some(options) = p["enum"].as_array() {
                    assert!(
                        options.contains(default),
                        "{}.{key}: default not in enum",
                        n.kind
                    );
                }
            }
            if let Some(field) = s["x-summary"].as_str() {
                assert!(props.contains_key(field), "{}: x-summary", n.kind);
            }
            // Every field has a default, so a fresh node is fully configured.
            assert_eq!(
                n.default_config().as_object().unwrap().len(),
                props.len(),
                "{}",
                n.kind
            );
        }
    }

    /// The simulator dev build (`pnpm dev:ui:sim`) has no Rust backend, so it
    /// reads the catalog from this snapshot. CI fails if it is stale.
    #[test]
    fn export_catalog_snapshot() {
        let Some(dir) = std::env::var_os("TS_RS_EXPORT_DIR") else {
            return;
        };
        let path = std::path::Path::new(&dir).join("catalog.json");
        let json = serde_json::to_string_pretty(&catalog()).unwrap() + "\n";
        std::fs::write(path, json).unwrap();
    }
}
