//! Checking a workflow against node descriptors: graph structure, port
//! wiring, and each node's config against its JSON Schema. The editor, the
//! engine and the copilot all use this, so they agree on what's wrong.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::{NodeDescriptor, Workflow};

/// A problem that stops a workflow from running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Issue {
    /// The node it's about, when there is one.
    pub node: Option<String>,
    /// Names nodes by label, for people.
    pub message: String,
}

/// Everything wrong with `wf`: structure, ports and configs. Messages name
/// nodes by id (`node \`fetch\``); see [`humanize`] for people.
pub fn problems<'a>(
    wf: &Workflow,
    describe: impl Fn(&str) -> Option<&'a NodeDescriptor>,
) -> Vec<String> {
    let mut problems: Vec<String> = wf
        .validate()
        .into_iter()
        .chain(wf.validate_ports(&describe))
        .map(|e| e.to_string())
        .collect();
    for node in &wf.nodes {
        if let Some(d) = describe(&node.kind) {
            let mut config = node.config.clone();
            let who = format!("node `{}`", node.id);
            problems.extend(check_config(d, &mut config, &who, false).issues);
        }
    }
    problems
}

/// [`problems`] as issues, each tied to the node it mentions and worded
/// with node labels.
pub fn validate<'a>(
    wf: &Workflow,
    describe: impl Fn(&str) -> Option<&'a NodeDescriptor> + Copy,
) -> Vec<Issue> {
    problems(wf, describe)
        .into_iter()
        .map(|m| Issue {
            node: wf
                .nodes
                .iter()
                .find(|n| m.contains(&format!("`{}`", n.id)))
                .map(|n| n.id.clone()),
            message: humanize(wf, describe, &m),
        })
        .collect()
}

/// A node's label, else its type's label, else its id.
pub fn name_of<'a>(
    wf: &Workflow,
    describe: impl Fn(&str) -> Option<&'a NodeDescriptor>,
    id: &str,
) -> String {
    wf.nodes
        .iter()
        .find(|n| n.id == id)
        .map(|n| match &n.label {
            Some(l) if !l.trim().is_empty() => l.clone(),
            _ => describe(&n.kind)
                .map(|d| d.label.clone())
                .unwrap_or_else(|| n.kind.clone()),
        })
        .unwrap_or_else(|| id.to_string())
}

/// Rewrites `node \`id\`` and `\`id\`` in a message to “Label”.
pub fn humanize<'a>(
    wf: &Workflow,
    describe: impl Fn(&str) -> Option<&'a NodeDescriptor> + Copy,
    message: &str,
) -> String {
    let mut out = message.to_string();
    for n in &wf.nodes {
        let name = format!("“{}”", name_of(wf, describe, &n.id));
        out = out.replace(&format!("node `{}`", n.id), &name);
        out = out.replace(&format!("`{}`", n.id), &name);
    }
    out
}

/// What checking found: fixes made and problems left.
#[derive(Debug, Default)]
pub struct Report {
    pub notes: Vec<String>,
    pub issues: Vec<String>,
}

impl Report {
    pub fn merge(&mut self, other: Report) {
        self.notes.extend(other.notes);
        self.issues.extend(other.issues);
    }
}

/// Checks (and in repair mode fixes) a node's config against its schema.
/// `who` names the node in messages, e.g. "node `fetch`".
pub fn check_config(d: &NodeDescriptor, config: &mut Value, who: &str, repair: bool) -> Report {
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
            .filter(|k| !props.contains_key(*k) && *k != crate::ON_ERROR)
            .cloned()
            .collect();
        for key in unknown {
            obj.remove(&key);
            report
                .notes
                .push(format!("{who}: dropped unknown setting `{key}`"));
        }
    }
    if let Some(flag) = obj.get_mut(crate::ON_ERROR) {
        let schema = serde_json::json!({ "type": "boolean", "default": false });
        match check_value(&schema, flag, repair) {
            Ok(Some(fix)) => report
                .notes
                .push(format!("{who}: `{}` {fix}", crate::ON_ERROR)),
            Ok(None) => {}
            Err(problem) => report
                .issues
                .push(format!("{who}: setting `{}` {problem}", crate::ON_ERROR)),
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
pub fn check_value(
    schema: &Value,
    value: &mut Value,
    repair: bool,
) -> Result<Option<String>, String> {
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
