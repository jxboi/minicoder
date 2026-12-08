//! Turns model replies into workflows: a whole new graph ("describe"), or a
//! list of operations applied to the current one ("edit", "fix"), and the
//! diff between before and after.

use std::collections::{HashMap, HashSet};

use flow_core::{Edge, Node, Position, Workflow};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::check::{Catalog, Report, check_workflow, clean_id};
use crate::{ChangeItem, ChangeKind, NodeChange, Proposal};

/// The JSON object in a reply, tolerating code fences and chatter around it.
pub(crate) fn json_reply(text: &str) -> Result<Value, String> {
    let start = text.find('{');
    let end = text.rfind('}');
    let (Some(start), Some(end)) = (start, end) else {
        return Err("the reply wasn't a JSON object".into());
    };
    if end < start {
        return Err("the reply wasn't a JSON object".into());
    }
    serde_json::from_str(&text[start..=end]).map_err(|e| format!("the reply isn't valid JSON: {e}"))
}

/// Config arrives as JSON text (strict schemas allow no free-form objects);
/// lenient models may send an object. Small local models often write
/// JavaScript-style objects (bare keys, single quotes, trailing commas) or
/// encode the text twice, so those are read too.
pub(crate) fn parse_config(v: Value, who: &str) -> Result<Value, String> {
    match v {
        Value::Null => Ok(Value::Object(Map::new())),
        Value::String(s) if s.trim().is_empty() => Ok(Value::Object(Map::new())),
        Value::String(s) => match serde_json::from_str::<Value>(&s) {
            Ok(v @ Value::Object(_)) => Ok(v),
            Ok(Value::String(inner)) if inner.trim_start().starts_with('{') => {
                parse_config(Value::String(inner), who)
            }
            Ok(_) => Err(format!("{who}: config must be a JSON object")),
            Err(e) => match loose_object(&s) {
                Some(v) => Ok(v),
                None => Err(format!("{who}: config isn't valid JSON ({e})")),
            },
        },
        v @ Value::Object(_) => Ok(v),
        _ => Err(format!("{who}: config must be a JSON object")),
    }
}

/// Reads a JavaScript-style object literal as JSON: bare and single-quoted
/// keys, single-quoted strings, trailing commas, code fences, and a missing
/// pair of outer braces.
pub(crate) fn loose_object(raw: &str) -> Option<Value> {
    let mut text = raw.trim();
    if let Some(rest) = text.strip_prefix("```") {
        text = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
        text = text.trim_end().trim_end_matches("```").trim();
    }
    let owned;
    if !text.starts_with('{') {
        if !text.contains(':') {
            return None;
        }
        owned = format!("{{{text}}}");
        text = &owned;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 16);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' | '\'' => {
                // A string: re-emit it double-quoted.
                let quote = c;
                out.push('"');
                i += 1;
                while i < chars.len() && chars[i] != quote {
                    match chars[i] {
                        '\\' if i + 1 < chars.len() => {
                            let next = chars[i + 1];
                            if next == '\'' {
                                out.push('\'');
                            } else {
                                out.push('\\');
                                out.push(next);
                            }
                            i += 2;
                            continue;
                        }
                        '"' => out.push_str("\\\""),
                        '\n' => out.push_str("\\n"),
                        ch => out.push(ch),
                    }
                    i += 1;
                }
                out.push('"');
                i += 1;
            }
            ',' => {
                // Drop a trailing comma.
                let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
                if !matches!(next, Some('}') | Some(']')) {
                    out.push(',');
                }
                i += 1;
            }
            c if c.is_alphabetic() || c == '_' || c == '$' => {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
                {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let next = chars[i..].iter().find(|c| !c.is_whitespace());
                if next == Some(&':') {
                    out.push('"');
                    out.push_str(&word);
                    out.push('"');
                } else {
                    out.push_str(match word.as_str() {
                        "True" => "true",
                        "False" => "false",
                        "None" | "undefined" => "null",
                        w => w,
                    });
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    match serde_json::from_str::<Value>(&out) {
        Ok(v @ Value::Object(_)) => Some(v),
        _ => None,
    }
}

fn label(raw: Option<String>) -> Option<String> {
    raw.map(|l| l.trim().to_string()).filter(|l| !l.is_empty())
}

fn unique(base: String, taken: &HashSet<String>) -> String {
    if !taken.contains(&base) {
        return base;
    }
    (2..)
        .map(|i| format!("{base}_{i}"))
        .find(|c| !taken.contains(c))
        .expect("some suffix is free")
}

fn edge_id(source: &str, target: &str, taken: &HashSet<String>) -> String {
    unique(format!("e_{source}_{target}"), taken)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDraft {
    #[serde(default)]
    name: String,
    #[serde(default)]
    nodes: Vec<RawNode>,
    #[serde(default)]
    edges: Vec<RawEdge>,
}

#[derive(Deserialize)]
struct RawNode {
    #[serde(default)]
    id: String,
    kind: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    config: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEdge {
    source: String,
    #[serde(default)]
    source_port: String,
    target: String,
    #[serde(default)]
    target_port: String,
}

/// A reply without a draft must identify a decision the organizer needs to
/// make or an unsupported capability.
pub(crate) fn draft_question(text: &str) -> Result<Option<String>, Vec<String>> {
    let value = json_reply(text).map_err(|e| vec![e])?;
    let message = |key: &str| value[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let question = message("question");
    let unsupported = message("unsupported");
    if question.is_none() && unsupported.is_none() {
        return Ok(None);
    }
    let has_draft = ["nodes", "edges"].iter().any(|key| {
        value[*key]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    });
    if has_draft || (question.is_some() && unsupported.is_some()) {
        return Err(vec![
            "return a workflow draft, one clarification question, or one unsupported capability"
                .into(),
        ]);
    }
    if let Some(question) = question {
        if !question.contains(['?', '？', '؟']) {
            return Err(vec!["the clarification must ask the workflow author a specific question about a missing requirement or conflict. If the request already specifies the workflow, draft it instead. Put respondent instructions in the form".into()]);
        }
        return Ok(Some(question.to_string()));
    }
    Ok(unsupported.map(str::to_string))
}

/// The template a "describe" reply points to, if any.
pub(crate) fn draft_template(text: &str) -> Option<String> {
    let value = json_reply(text).ok()?;
    let id = value["template"].as_str()?.trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// A new workflow from a "describe" reply, checked and repaired. On the
/// `last` try, a node whose settings can't be read starts from its
/// defaults (with a note) rather than failing the whole draft.
pub(crate) fn build_draft(
    text: &str,
    catalog: &Catalog,
    last: bool,
) -> Result<(String, Workflow, Report), Vec<String>> {
    let value = json_reply(text).map_err(|e| vec![e])?;
    let raw: RawDraft = serde_json::from_value(value)
        .map_err(|e| vec![format!("the reply doesn't match the schema: {e}")])?;
    let mut issues = Vec::new();
    let mut notes = Vec::new();
    let mut ids = HashSet::new();
    let mut renamed: HashMap<String, String> = HashMap::new();
    let mut nodes = Vec::new();
    for n in raw.nodes {
        let wanted = if n.id.trim().is_empty() {
            clean_id(n.kind.rsplit('.').next().unwrap_or("node"))
        } else {
            clean_id(&n.id)
        };
        let id = unique(wanted, &ids);
        if id != n.id {
            notes.push(format!("renamed node `{}` to `{id}`", n.id));
        }
        renamed.entry(n.id.clone()).or_insert_with(|| id.clone());
        ids.insert(id.clone());
        let config = parse_config(n.config, &format!("node `{id}`")).unwrap_or_else(|e| {
            if last {
                notes.push(format!("{e}; it starts with its default settings"));
            } else {
                issues.push(e);
            }
            Value::Object(Map::new())
        });
        nodes.push(Node {
            id,
            kind: n.kind,
            label: label(n.label),
            position: Position::default(),
            config,
            pinned: None,
        });
    }
    let resolve = |id: &str| renamed.get(id).cloned().unwrap_or_else(|| id.to_string());
    let mut edge_ids = HashSet::new();
    let edges = raw
        .edges
        .into_iter()
        .map(|e| {
            let (source, target) = (resolve(&e.source), resolve(&e.target));
            let id = edge_id(&source, &target, &edge_ids);
            edge_ids.insert(id.clone());
            Edge {
                id,
                source,
                source_port: e.source_port,
                target,
                target_port: e.target_port,
            }
        })
        .collect();
    let name = match raw.name.trim() {
        "" => "Untitled workflow".to_string(),
        n => n.to_string(),
    };
    let mut wf = Workflow {
        id: String::new(),
        name: name.clone(),
        frames: Vec::new(),
        nodes,
        edges,
    };
    crate::setup::add_missing_trigger(&mut wf, catalog, &mut notes);
    crate::setup::webhook_paths(&mut wf, &mut notes);
    let mut report = check_workflow(&mut wf, catalog, true, None);
    if wf.nodes.is_empty() {
        report.issues.push("the workflow has no nodes".into());
    }
    issues.append(&mut report.issues);
    if !issues.is_empty() {
        return Err(issues);
    }
    notes.append(&mut report.notes);
    report.notes = notes;
    Ok((name, wf, report))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RawOp {
    op: String,
    id: Option<String>,
    kind: Option<String>,
    label: Option<String>,
    config: Option<Value>,
    source: Option<String>,
    source_port: Option<String>,
    target: Option<String>,
    target_port: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RawOps {
    summary: String,
    operations: Vec<RawOp>,
}

pub(crate) struct Applied {
    pub workflow: Workflow,
    pub summary: String,
    pub report: Report,
}

/// Applies an edit reply to `base`. With `only_new`, problems `base`
/// already had don't count against the edit.
pub(crate) fn apply_ops(
    base: &Workflow,
    text: &str,
    catalog: &Catalog,
    only_new: bool,
) -> Result<Applied, Vec<String>> {
    let value = json_reply(text).map_err(|e| vec![e])?;
    let raw: RawOps = serde_json::from_value(value)
        .map_err(|e| vec![format!("the reply doesn't match the schema: {e}")])?;
    let mut wf = base.clone();
    let mut issues = Vec::new();
    let mut notes = Vec::new();
    let mut touched = HashSet::new();
    let mut renamed: HashMap<String, String> = HashMap::new();
    let resolve = |renamed: &HashMap<String, String>, id: &str| {
        renamed.get(id).cloned().unwrap_or_else(|| id.to_string())
    };

    for (i, op) in raw.operations.into_iter().enumerate() {
        let n = i + 1;
        match op.op.as_str() {
            "addNode" => {
                let Some(kind) = op.kind.filter(|k| catalog.get(k).is_some()) else {
                    issues.push(format!("operation {n} (addNode): needs a known `kind`"));
                    continue;
                };
                let raw_id = op.id.unwrap_or_default();
                let wanted = if raw_id.trim().is_empty() {
                    clean_id(kind.rsplit('.').next().unwrap_or("node"))
                } else {
                    clean_id(&raw_id)
                };
                let taken: HashSet<String> = wf.nodes.iter().map(|n| n.id.clone()).collect();
                let id = unique(wanted, &taken);
                if !raw_id.is_empty() && id != raw_id {
                    notes.push(format!("new node `{raw_id}` is `{id}` (that id was taken)"));
                }
                renamed.insert(raw_id, id.clone());
                let config =
                    parse_config(op.config.unwrap_or(Value::Null), &format!("node `{id}`"))
                        .unwrap_or_else(|e| {
                            issues.push(e);
                            Value::Object(Map::new())
                        });
                touched.insert(id.clone());
                wf.nodes.push(Node {
                    id,
                    kind,
                    label: label(op.label),
                    position: Position::default(),
                    config,
                    pinned: None,
                });
            }
            "updateNode" => {
                let id = resolve(&renamed, op.id.as_deref().unwrap_or_default());
                let Some(node) = wf.nodes.iter_mut().find(|n| n.id == id) else {
                    issues.push(format!(
                        "operation {n} (updateNode): there is no node `{id}`"
                    ));
                    continue;
                };
                let patch =
                    match parse_config(op.config.unwrap_or(Value::Null), &format!("node `{id}`")) {
                        Ok(p) => p,
                        Err(e) => {
                            issues.push(e);
                            continue;
                        }
                    };
                if let Some(kind) = op.kind.filter(|k| *k != node.kind) {
                    if catalog.get(&kind).is_none() {
                        issues.push(format!("operation {n} (updateNode): unknown kind `{kind}`"));
                        continue;
                    }
                    node.kind = kind;
                    node.config = Value::Object(Map::new());
                }
                if !node.config.is_object() {
                    node.config = Value::Object(Map::new());
                }
                if let (Some(cfg), Value::Object(patch)) = (node.config.as_object_mut(), patch) {
                    cfg.extend(patch);
                }
                if let Some(l) = op.label {
                    node.label = label(Some(l));
                }
                touched.insert(id);
            }
            "removeNode" => {
                let id = resolve(&renamed, op.id.as_deref().unwrap_or_default());
                let before = wf.nodes.len();
                wf.nodes.retain(|n| n.id != id);
                if wf.nodes.len() == before {
                    issues.push(format!(
                        "operation {n} (removeNode): there is no node `{id}`"
                    ));
                    continue;
                }
                wf.edges.retain(|e| e.source != id && e.target != id);
                touched.remove(&id);
            }
            "addEdge" => {
                let (Some(source), Some(target)) = (op.source, op.target) else {
                    issues.push(format!(
                        "operation {n} (addEdge): needs `source` and `target`"
                    ));
                    continue;
                };
                let (source, target) = (resolve(&renamed, &source), resolve(&renamed, &target));
                let target_port = op.target_port.unwrap_or_default();
                // Like connecting by hand: a single input drops its old edge.
                let single = wf
                    .nodes
                    .iter()
                    .find(|n| n.id == target)
                    .and_then(|t| catalog.get(&t.kind))
                    .and_then(|d| {
                        d.input(&target_port).or(if d.inputs.len() == 1 {
                            d.inputs.first()
                        } else {
                            None
                        })
                    })
                    .map(|p| (p.id.clone(), !p.multiple));
                if let Some((port, true)) = &single {
                    let old: Vec<String> = wf
                        .edges
                        .iter()
                        .filter(|e| e.target == target && &e.target_port == port)
                        .map(|e| e.id.clone())
                        .collect();
                    for id in &old {
                        notes.push(format!(
                            "replaced edge `{id}`: `{target}`.`{port}` takes one edge"
                        ));
                    }
                    wf.edges.retain(|e| !old.contains(&e.id));
                }
                let taken: HashSet<String> = wf.edges.iter().map(|e| e.id.clone()).collect();
                wf.edges.push(Edge {
                    id: edge_id(&source, &target, &taken),
                    source,
                    source_port: op.source_port.unwrap_or_default(),
                    target,
                    target_port,
                });
            }
            "removeEdge" => {
                let before = wf.edges.len();
                match op.id.filter(|id| !id.is_empty()) {
                    Some(id) => wf.edges.retain(|e| e.id != id),
                    None => {
                        let s = op.source.map(|s| resolve(&renamed, &s));
                        let t = op.target.map(|t| resolve(&renamed, &t));
                        wf.edges.retain(|e| {
                            !(s.as_ref().is_some_and(|s| *s == e.source)
                                && t.as_ref().is_some_and(|t| *t == e.target)
                                && op.source_port.as_ref().is_none_or(|p| *p == e.source_port)
                                && op.target_port.as_ref().is_none_or(|p| *p == e.target_port))
                        });
                    }
                }
                if wf.edges.len() == before {
                    issues.push(format!("operation {n} (removeEdge): no such edge"));
                }
            }
            other => issues.push(format!("operation {n}: unknown op `{other}`")),
        }
    }

    let existing: HashSet<String> = if only_new {
        let mut copy = base.clone();
        check_workflow(&mut copy, catalog, false, Some(&HashSet::new()))
            .issues
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };
    crate::setup::webhook_paths(&mut wf, &mut notes);
    let mut report = check_workflow(&mut wf, catalog, true, Some(&touched));
    report.issues.retain(|i| !existing.contains(i));
    issues.append(&mut report.issues);
    if !issues.is_empty() {
        return Err(issues);
    }
    notes.append(&mut report.notes);
    report.notes = notes;
    let summary = match raw.summary.trim() {
        "" => "Suggested changes".to_string(),
        s => s.to_string(),
    };
    Ok(Applied {
        workflow: wf,
        summary,
        report,
    })
}

fn short(v: Option<&Value>) -> String {
    let s = match v {
        None | Some(Value::Null) => "—".to_string(),
        Some(Value::String(s)) if s.is_empty() => "empty".to_string(),
        Some(Value::String(s)) => format!("\"{}\"", s.replace('\n', " ")),
        Some(v) => v.to_string(),
    };
    if s.chars().count() > 40 {
        format!("{}…", s.chars().take(39).collect::<String>())
    } else {
        s
    }
}

/// What changed between `base` and `after`, with a line per change.
pub(crate) fn diff(
    base: &Workflow,
    after: &Workflow,
    catalog: &Catalog,
    summary: String,
    notes: Vec<String>,
    attempts: u32,
) -> Proposal {
    let name = |wf: &Workflow, id: &str| -> String {
        wf.nodes
            .iter()
            .find(|n| n.id == id)
            .map(|n| {
                n.label
                    .clone()
                    .or_else(|| catalog.get(&n.kind).map(|d| d.label.clone()))
                    .unwrap_or_else(|| n.kind.clone())
            })
            .unwrap_or_else(|| id.to_string())
    };
    let before_nodes: HashMap<&str, &Node> =
        base.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let after_nodes: HashMap<&str, &Node> =
        after.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut p = Proposal {
        summary,
        added_nodes: vec![],
        removed_nodes: vec![],
        updated_nodes: vec![],
        added_edges: vec![],
        removed_edges: vec![],
        items: vec![],
        notes,
        setup: vec![],
        attempts,
    };
    for n in &after.nodes {
        match before_nodes.get(n.id.as_str()) {
            None => {
                p.items.push(ChangeItem {
                    change: ChangeKind::Added,
                    node: Some(n.id.clone()),
                    edge: None,
                    text: format!("Add {}", name(after, &n.id)),
                    detail: catalog.get(&n.kind).map(|d| d.label.clone()),
                });
                p.added_nodes.push(n.clone());
            }
            Some(old) if *old != n => {
                let mut fields = Vec::new();
                let mut details = Vec::new();
                if old.kind != n.kind {
                    fields.push("kind".to_string());
                    details.push(format!("type {} → {}", old.kind, n.kind));
                }
                if old.label != n.label {
                    fields.push("label".to_string());
                    details.push(format!(
                        "name → {}",
                        short(n.label.as_ref().map(|l| Value::String(l.clone())).as_ref())
                    ));
                }
                let empty = Map::new();
                let (a, b) = (
                    old.config.as_object().unwrap_or(&empty),
                    n.config.as_object().unwrap_or(&empty),
                );
                let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
                keys.sort();
                keys.dedup();
                for k in keys {
                    if a.get(k) != b.get(k) {
                        fields.push(k.clone());
                        details.push(format!("{k}: {} → {}", short(a.get(k)), short(b.get(k))));
                    }
                }
                p.items.push(ChangeItem {
                    change: ChangeKind::Changed,
                    node: Some(n.id.clone()),
                    edge: None,
                    text: format!("Update {}", name(after, &n.id)),
                    detail: Some(details.join(" · ")),
                });
                p.updated_nodes.push(NodeChange {
                    node: n.clone(),
                    fields,
                });
            }
            Some(_) => {}
        }
    }
    for n in &base.nodes {
        if !after_nodes.contains_key(n.id.as_str()) {
            p.items.push(ChangeItem {
                change: ChangeKind::Removed,
                node: Some(n.id.clone()),
                edge: None,
                text: format!("Remove {}", name(base, &n.id)),
                detail: None,
            });
            p.removed_nodes.push(n.id.clone());
        }
    }
    let before_edges: HashSet<&str> = base.edges.iter().map(|e| e.id.as_str()).collect();
    let after_edges: HashSet<&str> = after.edges.iter().map(|e| e.id.as_str()).collect();
    for e in &after.edges {
        if !before_edges.contains(e.id.as_str()) {
            p.items.push(ChangeItem {
                change: ChangeKind::Added,
                node: None,
                edge: Some(e.id.clone()),
                text: format!(
                    "Connect {} → {}",
                    name(after, &e.source),
                    name(after, &e.target)
                ),
                detail: Some(format!("{} → {}", e.source_port, e.target_port)),
            });
            p.added_edges.push(e.clone());
        }
    }
    for e in &base.edges {
        if !after_edges.contains(e.id.as_str()) {
            // Edges of a removed node go with it; no line of their own.
            let gone = !after_nodes.contains_key(e.source.as_str())
                || !after_nodes.contains_key(e.target.as_str());
            if !gone {
                p.items.push(ChangeItem {
                    change: ChangeKind::Removed,
                    node: None,
                    edge: Some(e.id.clone()),
                    text: format!(
                        "Disconnect {} → {}",
                        name(base, &e.source),
                        name(base, &e.target)
                    ),
                    detail: None,
                });
            }
            p.removed_edges.push(e.id.clone());
        }
    }
    p
}
