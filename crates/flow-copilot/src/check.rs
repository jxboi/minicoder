//! Checks a workflow against the node catalog: structure, ports, and each
//! node's config against its JSON Schema. In repair mode, small unambiguous
//! mistakes are fixed in place (and noted); anything else becomes an issue
//! that the model is asked to correct.

use std::collections::{HashMap, HashSet};

use flow_core::{NodeDescriptor, Workflow};
use serde_json::{Map, Value};

/// The catalog, indexed by kind.
pub(crate) struct Catalog {
    pub list: Vec<NodeDescriptor>,
    by_kind: HashMap<String, usize>,
}

impl Catalog {
    pub fn new(list: Vec<NodeDescriptor>) -> Self {
        let by_kind = list
            .iter()
            .enumerate()
            .map(|(i, d)| (d.kind.clone(), i))
            .collect();
        Self { list, by_kind }
    }

    pub fn get(&self, kind: &str) -> Option<&NodeDescriptor> {
        self.by_kind.get(kind).map(|&i| &self.list[i])
    }
}

/// What checking found: fixes made and problems left.
#[derive(Debug, Default)]
pub(crate) struct Report {
    pub notes: Vec<String>,
    pub issues: Vec<String>,
}

impl Report {
    pub fn merge(&mut self, other: Report) {
        self.notes.extend(other.notes);
        self.issues.extend(other.issues);
    }
}

/// Template expressions read `nodes.<id>`, so ids must be identifiers.
pub(crate) fn clean_id(raw: &str) -> String {
    let mut id: String = raw
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if id.is_empty() || id.starts_with(|c: char| c.is_ascii_digit()) {
        id.insert(0, 'n');
    }
    id
}

/// Checks (and in repair mode fixes) a node's config against its schema.
/// `who` names the node in messages, e.g. "node `fetch`".
pub(crate) fn check_config(
    d: &NodeDescriptor,
    config: &mut Value,
    who: &str,
    repair: bool,
) -> Report {
    let mut report = Report::default();
    let props = d.config_schema["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    if config.is_null() && repair {
        *config = Value::Object(Map::new());
    }
    let Some(obj) = config.as_object_mut() else {
        report
            .issues
            .push(format!("{who}: config must be a JSON object"));
        return report;
    };
    if repair {
        let unknown: Vec<String> = obj
            .keys()
            .filter(|k| !props.contains_key(*k))
            .cloned()
            .collect();
        for key in unknown {
            obj.remove(&key);
            report
                .notes
                .push(format!("{who}: dropped unknown setting `{key}`"));
        }
    }
    for (key, schema) in &props {
        match obj.get_mut(key) {
            Some(value) => match check_value(schema, value, repair) {
                Ok(Some(fix)) => report.notes.push(format!("{who}: `{key}` {fix}")),
                Ok(None) => {}
                Err(problem) => report
                    .issues
                    .push(format!("{who}: setting `{key}` {problem}")),
            },
            None if repair => {
                if let Some(default) = schema.get("default") {
                    obj.insert(key.clone(), default.clone());
                }
            }
            None => {}
        }
    }
    report
}

fn type_of(schema: &Value) -> &str {
    schema["type"].as_str().unwrap_or("any")
}

fn describe(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// `Ok(Some(note))` when the value was repaired, `Err` when it's wrong.
fn check_value(schema: &Value, value: &mut Value, repair: bool) -> Result<Option<String>, String> {
    let mut fixed: Option<String> = None;
    let mut fix = |v: &mut Value, new: Value, why: String| {
        *v = new;
        fixed = Some(why);
    };
    if value.is_null() {
        return match schema.get("default") {
            Some(d) if repair => {
                fix(value, d.clone(), "was empty; used the default".into());
                Ok(fixed)
            }
            _ => Err("is missing".into()),
        };
    }
    match type_of(schema) {
        "string" => {
            match value {
                Value::String(_) => {}
                Value::Number(_) | Value::Bool(_) if repair => {
                    let text = value.to_string();
                    fix(value, Value::String(text), "converted to text".into());
                }
                Value::Object(_) | Value::Array(_) if repair => {
                    let text = serde_json::to_string_pretty(value).unwrap_or_default();
                    fix(value, Value::String(text), "converted to JSON text".into());
                }
                other => return Err(format!("must be text, not {}", describe(other))),
            }
            if let Some(options) = schema["enum"].as_array() {
                let s = value.as_str().unwrap_or_default().to_string();
                if !options.iter().any(|o| o.as_str() == Some(&s)) {
                    let close = options.iter().find_map(|o| {
                        o.as_str()
                            .filter(|o| o.eq_ignore_ascii_case(s.trim()))
                            .map(str::to_string)
                    });
                    match close {
                        Some(o) if repair => {
                            fix(value, Value::String(o), "matched to a listed option".into())
                        }
                        _ => {
                            let list: Vec<&str> =
                                options.iter().filter_map(Value::as_str).collect();
                            return Err(format!("must be one of {}, not \"{s}\"", list.join(", ")));
                        }
                    }
                }
            }
        }
        ty @ ("number" | "integer") => {
            let integer = ty == "integer";
            let parsed = match value {
                Value::Number(n) => n.as_f64(),
                Value::String(s) if repair => {
                    let n = s.trim().parse::<f64>().ok();
                    if let Some(n) = n {
                        fix(value, number(n, integer), "converted to a number".into());
                    }
                    n
                }
                _ => None,
            };
            let Some(mut n) = parsed else {
                return Err(format!("must be a number, not {}", describe(value)));
            };
            if integer && n.fract() != 0.0 {
                if !repair {
                    return Err("must be a whole number".into());
                }
                n = n.round();
                fix(value, number(n, true), "rounded to a whole number".into());
            }
            let (min, max) = (schema["minimum"].as_f64(), schema["maximum"].as_f64());
            let clamped = n.max(min.unwrap_or(f64::MIN)).min(max.unwrap_or(f64::MAX));
            if clamped != n {
                if !repair {
                    return Err(format!(
                        "must be between {} and {}",
                        min.unwrap_or(f64::MIN),
                        max.unwrap_or(f64::MAX)
                    ));
                }
                fix(
                    value,
                    number(clamped, integer),
                    format!("clamped to {clamped}"),
                );
            }
        }
        "boolean" => match value {
            Value::Bool(_) => {}
            Value::String(s) if repair && matches!(s.trim(), "true" | "false") => {
                let b = s.trim() == "true";
                fix(value, Value::Bool(b), "converted to a boolean".into());
            }
            other => return Err(format!("must be true or false, not {}", describe(other))),
        },
        "array" => {
            let Value::Array(items) = value else {
                return Err(format!("must be a list, not {}", describe(value)));
            };
            let item_schema = &schema["items"];
            for (i, item) in items.iter_mut().enumerate() {
                if type_of(item_schema) == "object" {
                    let Value::Object(obj) = item else {
                        return Err(format!("item {} must be an object", i + 1));
                    };
                    let props = item_schema["properties"]
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    for (key, prop) in &props {
                        match obj.get_mut(key) {
                            Some(v) => match check_value(prop, v, repair) {
                                Ok(Some(note)) => {
                                    fixed = Some(format!("item {} `{key}` {note}", i + 1))
                                }
                                Ok(None) => {}
                                Err(e) => return Err(format!("item {} `{key}` {e}", i + 1)),
                            },
                            None if repair => {
                                let default = prop.get("default").cloned().unwrap_or_else(|| {
                                    match type_of(prop) {
                                        "string" => Value::String(String::new()),
                                        _ => Value::Null,
                                    }
                                });
                                if !default.is_null() {
                                    obj.insert(key.clone(), default);
                                }
                            }
                            None => {}
                        }
                    }
                } else if item_schema.is_object() {
                    match check_value(item_schema, item, repair) {
                        Ok(Some(note)) => fixed = Some(format!("item {} {note}", i + 1)),
                        Ok(None) => {}
                        Err(e) => return Err(format!("item {} {e}", i + 1)),
                    }
                }
            }
        }
        _ => {}
    }
    Ok(fixed)
}

fn number(n: f64, integer: bool) -> Value {
    if integer {
        Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}

/// Fixes edges whose port doesn't exist when the node has exactly one port
/// on that side (models often write `out`/`in` for every port).
fn repair_ports(wf: &mut Workflow, catalog: &Catalog, report: &mut Report) {
    let kinds: HashMap<String, String> = wf
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.kind.clone()))
        .collect();
    for e in &mut wf.edges {
        let src = kinds.get(&e.source).and_then(|k| catalog.get(k));
        let dst = kinds.get(&e.target).and_then(|k| catalog.get(k));
        if let Some(d) = src {
            if d.output(&e.source_port).is_none() && d.outputs.len() == 1 {
                report.notes.push(format!(
                    "edge `{}`: used `{}`'s only output port `{}`",
                    e.id, e.source, d.outputs[0].id
                ));
                e.source_port = d.outputs[0].id.clone();
            }
        }
        if let Some(d) = dst {
            if d.input(&e.target_port).is_none() && d.inputs.len() == 1 {
                report.notes.push(format!(
                    "edge `{}`: used `{}`'s only input port `{}`",
                    e.id, e.target, d.inputs[0].id
                ));
                e.target_port = d.inputs[0].id.clone();
            }
        }
    }
    // The same connection twice is a no-op; keep the first.
    let mut seen = HashSet::new();
    wf.edges.retain(|e| {
        seen.insert((
            e.source.clone(),
            e.source_port.clone(),
            e.target.clone(),
            e.target_port.clone(),
        ))
    });
}

/// Everything wrong with `wf`. With `repair`, ports and the configs of
/// `touched` nodes (all nodes when `None`) are fixed first where possible.
pub(crate) fn check_workflow(
    wf: &mut Workflow,
    catalog: &Catalog,
    repair: bool,
    touched: Option<&HashSet<String>>,
) -> Report {
    let mut report = Report::default();
    if repair {
        repair_ports(wf, catalog, &mut report);
    }
    report.issues.extend(
        wf.validate()
            .into_iter()
            .chain(wf.validate_ports(|k| catalog.get(k)))
            .map(|e| e.to_string()),
    );
    for node in &mut wf.nodes {
        if touched.is_some_and(|t| !t.contains(&node.id)) {
            continue;
        }
        if let Some(d) = catalog.get(&node.kind) {
            let who = format!("node `{}`", node.id);
            report.merge(check_config(d, &mut node.config, &who, repair));
        }
    }
    report
}
