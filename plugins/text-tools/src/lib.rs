//! Text tools: an example Minicoder plugin.
//!
//! - **Transform text** (`transform`) changes the case of its input, makes a
//!   URL slug of it, reverses it or counts its words. It runs offline and
//!   logs one line through the host.
//! - **Post text** (`post`) sends its input as JSON to a URL through a
//!   connection. The host adds the connection's auth header; this code
//!   never sees the value.

use serde_json::{Value, json};

wit_bindgen::generate!({ path: "../../wit", world: "node-plugin" });

use minicoder::plugin::host::{self, HttpRequest, Level};
use minicoder::plugin::types::{Category, Node, Port, PortKind};

struct TextTools;

fn port(id: &str, label: &str, kind: PortKind) -> Port {
    Port {
        id: id.into(),
        label: label.into(),
        kind,
    }
}

impl Guest for TextTools {
    fn describe() -> Descriptor {
        Descriptor {
            id: "text-tools".into(),
            name: "Text tools".into(),
            version: "0.1.0".into(),
            description: "Change the case of text, slug it, count its words, or post it to an API."
                .into(),
            nodes: vec![
                Node {
                    kind: "transform".into(),
                    label: "Transform text".into(),
                    description: "Changes the case of the input text, makes a URL slug of it, reverses it or counts its words.".into(),
                    icon: "case-sensitive".into(),
                    category: Category::Data,
                    inputs: vec![port("in", "Text", PortKind::Text)],
                    outputs: vec![port("out", "Result", PortKind::Any)],
                    config_schema: json!({
                        "type": "object",
                        "properties": {
                            "mode": {
                                "type": "string",
                                "title": "Mode",
                                "enum": ["slug", "upper", "lower", "title", "reverse", "words"],
                                "default": "slug",
                                "description": "“words” outputs the word count as a number."
                            },
                            "prefix": {
                                "type": "string",
                                "title": "Prefix",
                                "default": "",
                                "x-placeholder": "Added before the result"
                            }
                        },
                        "x-order": ["mode", "prefix"],
                        "x-summary": "mode"
                    })
                    .to_string(),
                },
                Node {
                    kind: "post".into(),
                    label: "Post text".into(),
                    description: "Posts the input as JSON ({ \"text\": … }) to a URL through a connection, and outputs the reply.".into(),
                    icon: "send".into(),
                    category: Category::Data,
                    inputs: vec![port("in", "Text", PortKind::Any)],
                    outputs: vec![port("out", "Reply", PortKind::Object)],
                    config_schema: json!({
                        "type": "object",
                        "properties": {
                            "connection": {
                                "type": "string",
                                "title": "Connection",
                                "default": "",
                                "x-widget": "connection"
                            },
                            "url": {
                                "type": "string",
                                "title": "URL",
                                "default": "https://"
                            }
                        },
                        "x-order": ["connection", "url"],
                        "x-summary": "url"
                    })
                    .to_string(),
                },
            ],
        }
    }

    fn execute(
        kind: String,
        config: String,
        inputs: Vec<PortValue>,
    ) -> Result<Vec<PortValue>, String> {
        let config: Value = serde_json::from_str(&config).map_err(|e| e.to_string())?;
        let input = inputs
            .into_iter()
            .find(|p| p.port == "in")
            .map(|p| serde_json::from_str(&p.value).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        let out = match kind.as_str() {
            "transform" => transform(&config, &input)?,
            "post" => post(&config, &input)?,
            other => return Err(format!("unknown node kind `{other}`")),
        };
        Ok(vec![PortValue {
            port: "out".into(),
            value: out.to_string(),
        }])
    }
}

fn as_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn transform(config: &Value, input: &Value) -> Result<Value, String> {
    let text = as_text(input);
    let mode = config["mode"].as_str().unwrap_or("slug");
    let result = match mode {
        "upper" => text.to_uppercase(),
        "lower" => text.to_lowercase(),
        "title" => text
            .split(' ')
            .map(|w| {
                let mut chars = w.chars();
                match chars.next() {
                    Some(c) => c
                        .to_uppercase()
                        .chain(chars.flat_map(char::to_lowercase))
                        .collect(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
        "slug" => slug(&text),
        "reverse" => text.chars().rev().collect(),
        "words" => {
            let n = text.split_whitespace().count();
            host::log(Level::Info, &format!("{n} words"));
            return Ok(json!(n));
        }
        other => return Err(format!("unknown mode `{other}`")),
    };
    host::log(
        Level::Info,
        &format!(
            "{mode}: {} → {} characters",
            text.chars().count(),
            result.chars().count()
        ),
    );
    let prefix = config["prefix"].as_str().unwrap_or("");
    Ok(Value::String(format!("{prefix}{result}")))
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn post(config: &Value, input: &Value) -> Result<Value, String> {
    let connection = config["connection"].as_str().unwrap_or("").trim();
    if connection.is_empty() {
        return Err("choose a connection first".into());
    }
    let url = config["url"].as_str().unwrap_or("").trim();
    let reply = host::http_fetch(&HttpRequest {
        connection: connection.into(),
        method: "POST".into(),
        url: url.into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: json!({ "text": as_text(input) }).to_string(),
    })?;
    host::log(Level::Info, &format!("{url} answered {}", reply.status));
    let body = serde_json::from_str(&reply.body).unwrap_or(Value::String(reply.body));
    Ok(json!({ "status": reply.status, "ok": reply.status < 400, "body": body }))
}

export!(TextTools);
