//! A plugin that misbehaves on purpose, for `flow-plugins`' tests: it
//! loops forever, traps, hogs memory, floods its output, and pokes at the
//! host functions with whatever its config says.

use serde_json::{Value, json};

wit_bindgen::generate!({ path: "../../../wit", world: "node-plugin" });

use minicoder::plugin::host::{self, HttpRequest, Level};
use minicoder::plugin::types::{Category, Node, Port, PortKind};

struct Misbehave;

const KINDS: &[&str] = &[
    "spin", "trap", "hog", "flood", "read", "write", "fetch", "echo", "bad-port",
];

impl Guest for Misbehave {
    fn describe() -> Descriptor {
        let schema = json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "title": "Path", "default": "" },
                "connection": { "type": "string", "title": "Connection", "default": "", "x-widget": "connection" },
                "url": { "type": "string", "title": "URL", "default": "" }
            },
            "x-order": ["path", "connection", "url"]
        })
        .to_string();
        Descriptor {
            id: "misbehave".into(),
            name: "Misbehave".into(),
            version: "0.0.1".into(),
            description: "Test fixture.".into(),
            nodes: KINDS
                .iter()
                .map(|k| Node {
                    kind: (*k).into(),
                    label: format!("Misbehave: {k}"),
                    description: String::new(),
                    icon: String::new(),
                    category: Category::Logic,
                    inputs: vec![Port {
                        id: "in".into(),
                        label: "In".into(),
                        kind: PortKind::Any,
                    }],
                    outputs: vec![Port {
                        id: "out".into(),
                        label: "Out".into(),
                        kind: PortKind::Any,
                    }],
                    config_schema: schema.clone(),
                })
                .collect(),
        }
    }

    fn execute(
        kind: String,
        config: String,
        inputs: Vec<PortValue>,
    ) -> Result<Vec<PortValue>, String> {
        let config: Value = serde_json::from_str(&config).map_err(|e| e.to_string())?;
        let text = |k: &str| config[k].as_str().unwrap_or("").to_string();
        let input = inputs
            .iter()
            .find(|p| p.port == "in")
            .map(|p| serde_json::from_str(&p.value).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        let out = |v: Value| {
            Ok(vec![PortValue {
                port: "out".into(),
                value: v.to_string(),
            }])
        };
        match kind.as_str() {
            "spin" => {
                let mut n: u64 = 0;
                loop {
                    n = std::hint::black_box(n.wrapping_add(1));
                }
            }
            "trap" => panic!("boom"),
            "hog" => {
                let mut chunks: Vec<Vec<u8>> = Vec::new();
                loop {
                    chunks.push(vec![1u8; 16 << 20]);
                    std::hint::black_box(&chunks);
                }
            }
            "flood" => out(Value::String("x".repeat(12 << 20))),
            "read" => out(Value::String(host::read_file(&text("path"))?)),
            "write" => {
                host::write_file(&text("path"), &input.as_str().unwrap_or("").to_string())?;
                out(json!(true))
            }
            "fetch" => {
                let reply = host::http_fetch(&HttpRequest {
                    connection: text("connection"),
                    method: "GET".into(),
                    url: text("url"),
                    headers: vec![],
                    body: String::new(),
                })?;
                host::log(
                    Level::Info,
                    &format!("got {}: {}", reply.status, reply.body),
                );
                out(json!({ "status": reply.status, "body": reply.body, "headers": reply.headers }))
            }
            "echo" => out(json!({ "config": config, "input": input })),
            "bad-port" => Ok(vec![PortValue {
                port: "nope".into(),
                value: "1".into(),
            }]),
            other => Err(format!("unknown kind {other}")),
        }
    }
}

export!(Misbehave);
