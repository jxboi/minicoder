//! Repairs for what a model can't know: the user's own databases, folders
//! and labels (picked in the inspector from their account) and which
//! connections exist; and a trigger a new draft forgot.

use std::collections::{HashMap, HashSet};

use flow_core::{Edge, Node, NodeCategory, Position, Workflow};
use serde_json::{Map, Value};

use crate::check::Catalog;

/// Widgets whose values are picked from the user's account in the
/// inspector. The copilot never sees those lists, so any value it writes
/// is invented.
const PICKERS: &[&str] = &["notion_data_source", "mail_folder", "mail_label"];

fn props(catalog: &Catalog, kind: &str) -> Option<Map<String, Value>> {
    catalog.get(kind)?.config_schema["properties"]
        .as_object()
        .cloned()
}

fn widget(field: &Value) -> &str {
    field["x-widget"].as_str().unwrap_or("")
}

fn title<'a>(key: &'a str, field: &'a Value) -> &'a str {
    field["title"].as_str().unwrap_or(key)
}

fn is_set(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.trim().is_empty())
}

/// Clears picked values (and their hidden companions, like a database's
/// name) and unknown connections on nodes that need the user's account,
/// unless `base` already had the same value. Returns what each such node
/// still needs the user to choose, as its id and a line for people.
pub(crate) fn clear_invented(
    wf: &mut Workflow,
    base: Option<&Workflow>,
    catalog: &Catalog,
    connections: &[String],
    notes: &mut Vec<String>,
) -> Vec<(String, String)> {
    let before: HashMap<&str, &Node> = base
        .map(|b| b.nodes.iter().map(|n| (n.id.as_str(), n)).collect())
        .unwrap_or_default();
    let mut setup = Vec::new();
    for node in &mut wf.nodes {
        let Some(props) = props(catalog, &node.kind) else {
            continue;
        };
        if !props.values().any(|f| PICKERS.contains(&widget(f))) {
            continue;
        }
        let old = before
            .get(node.id.as_str())
            .filter(|o| o.kind == node.kind)
            .map(|o| &o.config);
        let kept = |key: &str, v: &Value| old.is_some_and(|o| &o[key] == v);
        let Some(config) = node.config.as_object_mut() else {
            continue;
        };
        let mut cleared = Vec::new();
        for (key, field) in &props {
            let v = config.get(key).cloned().unwrap_or(Value::Null);
            if !is_set(&v) || kept(key, &v) {
                continue;
            }
            let invented = match widget(field) {
                w if PICKERS.contains(&w) => true,
                "connection" => !connections.iter().any(|c| Some(c.as_str()) == v.as_str()),
                _ => field["x-hidden"] == Value::Bool(true) && field["type"] == "string",
            };
            if invented {
                config.insert(key.clone(), Value::String(String::new()));
                if field["x-hidden"] != Value::Bool(true) {
                    cleared.push(format!(
                        "{} `{}`",
                        title(key, field),
                        v.as_str().unwrap_or("")
                    ));
                }
            }
        }
        let name = node.label.clone().unwrap_or_else(|| node.id.clone());
        if !cleared.is_empty() {
            notes.push(format!(
                "node `{}`: cleared {} the copilot can't know",
                node.id,
                cleared.join(" and ")
            ));
        }
        let missing: Vec<&str> = props
            .iter()
            .filter(|(_, f)| f["x-hidden"] != Value::Bool(true))
            .filter(|(_, f)| widget(f) == "connection" || PICKERS.contains(&widget(f)))
            .filter(|(k, _)| !is_set(config.get(k.as_str()).unwrap_or(&Value::Null)))
            .map(|(k, f)| title(k, f))
            .collect();
        if !missing.is_empty() {
            setup.push((
                node.id.clone(),
                format!(
                    "“{name}”: choose its {} in the inspector",
                    join_and(&missing).to_lowercase()
                ),
            ));
        }
    }
    setup
}

fn join_and(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A new workflow needs something to start it. When the model left the
/// trigger out, a Manual trigger is added and wired to every node that
/// nothing feeds (so Run works, as it does for a hand-built workflow).
pub(crate) fn add_missing_trigger(wf: &mut Workflow, catalog: &Catalog, notes: &mut Vec<String>) {
    let is_trigger = |n: &Node| {
        catalog
            .get(&n.kind)
            .is_some_and(|d| d.category == NodeCategory::Trigger)
    };
    let Some(manual) = catalog.get(flow_nodes::kinds::MANUAL) else {
        return;
    };
    if wf.nodes.is_empty() || wf.nodes.iter().any(is_trigger) {
        return;
    }
    let fed: HashSet<&str> = wf.edges.iter().map(|e| e.target.as_str()).collect();
    let roots: Vec<(String, String)> = wf
        .nodes
        .iter()
        .filter(|n| !fed.contains(n.id.as_str()))
        .filter_map(|n| {
            let port = catalog.get(&n.kind)?.inputs.first()?.id.clone();
            Some((n.id.clone(), port))
        })
        .collect();
    let ids: HashSet<&str> = wf.nodes.iter().map(|n| n.id.as_str()).collect();
    let id = ["start", "manual", "manual_trigger"]
        .into_iter()
        .find(|c| !ids.contains(c))
        .map(String::from)
        .unwrap_or_else(|| format!("start_{}", wf.nodes.len()));
    let out = manual
        .outputs
        .first()
        .map(|p| p.id.clone())
        .unwrap_or_else(|| "out".into());
    for (target, port) in &roots {
        wf.edges.push(Edge {
            id: format!("e_{id}_{target}"),
            source: id.clone(),
            source_port: out.clone(),
            target: target.clone(),
            target_port: port.clone(),
        });
    }
    wf.nodes.insert(
        0,
        Node {
            id: id.clone(),
            kind: manual.kind.clone(),
            label: None,
            position: Position::default(),
            config: manual.default_config(),
            pinned: None,
        },
    );
    notes.push(format!(
        "added a Manual trigger `{id}`: the draft had no trigger"
    ));
}

/// Other names models give a Webhook's path. Unknown settings are dropped,
/// so without this the path the user asked for would be lost.
const PATH_ALIASES: &[&str] = &[
    "url",
    "endpoint",
    "route",
    "webhookPath",
    "webhook_path",
    "hookPath",
    "slug",
];

/// Moves a Webhook's path from another setting name into `path`, and
/// writes it as the trigger expects: no `/hooks/` prefix, host or slashes.
pub(crate) fn webhook_paths(wf: &mut Workflow, notes: &mut Vec<String>) {
    for node in wf
        .nodes
        .iter_mut()
        .filter(|n| n.kind == flow_nodes::kinds::WEBHOOK)
    {
        let Some(config) = node.config.as_object_mut() else {
            continue;
        };
        if !config.get("path").is_some_and(is_set)
            && let Some(alias) = PATH_ALIASES
                .iter()
                .find(|k| config.get(**k).is_some_and(is_set))
        {
            let v = config.remove(*alias).unwrap_or_default();
            notes.push(format!(
                "node `{}`: used `{alias}` as the webhook's path",
                node.id
            ));
            config.insert("path".into(), v);
        }
        if let Some(Value::String(path)) = config.get_mut("path") {
            let clean = clean_path(path);
            if clean != *path {
                *path = clean;
            }
        }
    }
}

fn clean_path(raw: &str) -> String {
    let mut p = raw.trim();
    if let Some(i) = p.find("://") {
        p = &p[i + 3..];
        p = p.find('/').map_or("", |i| &p[i..]);
    }
    let p = p.trim_matches('/');
    let p = p.strip_prefix("hooks/").unwrap_or(p);
    p.trim_matches('/').to_string()
}
