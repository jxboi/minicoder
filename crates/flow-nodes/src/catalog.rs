//! Descriptors for the built-in node types: what the editor renders
//! (palette, ports, inspector forms). Execution lives in [`crate::nodes`].

use flow_core::{NodeCategory, NodeDescriptor, PortSpec, PortType};
use serde_json::{Value, json};

/// Offered in the model field; any other model name works too.
const MODELS: &[&str] = &[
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
fn model() -> Value {
    json!({
        "type": "string",
        "title": "Model",
        "default": "",
        "x-placeholder": "Default from Settings",
        "x-suggestions": MODELS,
    })
}

fn provider() -> Value {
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
fn text(title: &str, default: &str, widget: Option<&str>) -> Value {
    let mut v = json!({ "type": "string", "title": title, "default": default });
    if let Some(w) = widget {
        v["x-widget"] = json!(w);
    }
    v
}

fn choice(title: &str, options: &[&str], default: &str) -> Value {
    json!({ "type": "string", "title": title, "enum": options, "default": default })
}

fn number(title: &str, min: f64, max: f64, default: f64) -> Value {
    json!({ "type": "number", "title": title, "minimum": min, "maximum": max, "default": default })
}

fn integer(title: &str, min: i64, max: i64, default: i64) -> Value {
    json!({ "type": "integer", "title": title, "minimum": min, "maximum": max, "default": default })
}

fn boolean(title: &str, default: bool) -> Value {
    json!({ "type": "boolean", "title": title, "default": default })
}

fn string_list(title: &str, default: &[&str]) -> Value {
    json!({ "type": "array", "title": title, "items": { "type": "string" }, "default": default })
}

fn key_values(title: &str) -> Value {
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
fn suggest(mut field: Value, options: &[&str]) -> Value {
    field["x-suggestions"] = json!(options);
    field
}

fn placeholder(mut field: Value, text: &str) -> Value {
    field["x-placeholder"] = json!(text);
    field
}

/// Adds a description to a field schema.
fn about(mut field: Value, description: &str) -> Value {
    field["description"] = json!(description);
    field
}

fn schema(fields: Vec<(&str, Value)>) -> Value {
    let order: Vec<&str> = fields.iter().map(|(k, _)| *k).collect();
    let properties: serde_json::Map<String, Value> = fields
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    // JSON objects are unordered, so the form order travels separately.
    json!({ "type": "object", "properties": properties, "x-order": order })
}

fn port(id: &str, label: &str, ty: PortType) -> PortSpec {
    PortSpec::new(id, label, ty)
}

struct Def {
    kind: &'static str,
    label: &'static str,
    category: NodeCategory,
    description: &'static str,
    icon: &'static str,
    inputs: Vec<PortSpec>,
    outputs: Vec<PortSpec>,
    config: Vec<(&'static str, Value)>,
}

fn defs() -> Vec<Def> {
    use NodeCategory::*;
    use PortType::*;
    let def = |kind, label, category, description, icon| Def {
        kind,
        label,
        category,
        description,
        icon,
        inputs: vec![],
        outputs: vec![],
        config: vec![],
    };
    let io = |d: Def, inputs: Vec<PortSpec>, outputs: Vec<PortSpec>| Def {
        inputs,
        outputs,
        ..d
    };
    let cfg = |d: Def, config: Vec<(&'static str, Value)>| Def { config, ..d };

    vec![
        // Triggers
        cfg(
            io(
                def(
                    "trigger.manual",
                    "Manual trigger",
                    Trigger,
                    "Start a run by hand, with an input form",
                    "play",
                ),
                vec![],
                vec![port("out", "Input", Object)],
            ),
            vec![(
                "fields",
                about(
                    json!({
                        "type": "array",
                        "title": "Input fields",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string", "title": "Name" },
                                "type": { "type": "string", "title": "Type", "enum": ["text", "number", "boolean", "file"], "default": "text" },
                                "value": { "type": "string", "title": "Test value" }
                            }
                        },
                        "default": [{ "name": "input", "type": "text", "value": "" }]
                    }),
                    "The form shown on the Preview page. Test values are used when you press Run.",
                ),
            )],
        ),
        cfg(
            io(
                def(
                    "trigger.schedule",
                    "Schedule",
                    Trigger,
                    "Run on a cron schedule while the app is open",
                    "clock",
                ),
                vec![],
                vec![port("out", "Tick", Object)],
            ),
            vec![
                (
                    "cron",
                    about(
                        text("Cron expression", "0 9 * * 1-5", None),
                        "Minute, hour, day of month, month, weekday. `*/15 * * * *` is every 15 minutes; `0 9 * * 1-5` is 9:00 on weekdays.",
                    ),
                ),
                (
                    "timezone",
                    about(
                        suggest(
                            text("Time zone", "local", None),
                            &[
                                "local",
                                "UTC",
                                "America/New_York",
                                "America/Los_Angeles",
                                "Europe/London",
                                "Europe/Berlin",
                                "Asia/Tokyo",
                                "Asia/Singapore",
                                "Australia/Sydney",
                            ],
                        ),
                        "“local” follows this computer. A time missed while the computer slept runs once on waking, never once per missed time.",
                    ),
                ),
            ],
        ),
        cfg(
            io(
                def(
                    "trigger.webhook",
                    "Webhook",
                    Trigger,
                    "Run when a local HTTP endpoint is called",
                    "webhook",
                ),
                vec![],
                vec![port("out", "Request", Object)],
            ),
            vec![
                (
                    "method",
                    choice("Method", &["POST", "GET", "PUT", "ANY"], "POST"),
                ),
                (
                    "path",
                    about(
                        placeholder(text("Path", "", None), "Workflow id"),
                        "Served at http://127.0.0.1:<port>/hooks/<path>. Empty uses the workflow's id.",
                    ),
                ),
                (
                    "secret",
                    about(
                        placeholder(text("Shared secret", "", Some("secret")), "None"),
                        "If set, callers must send it in the X-Webhook-Secret header.",
                    ),
                ),
                (
                    "respond",
                    about(
                        choice("Respond", &["immediately", "after run"], "immediately"),
                        "“after run” waits up to 30 s and replies with the run's Display outputs.",
                    ),
                ),
                ("responseStatus", integer("Response status", 200, 299, 202)),
                (
                    "responseBody",
                    about(
                        placeholder(
                            text("Response body", "", Some("code")),
                            "{\"ok\": true, \"runId\": \"…\"}",
                        ),
                        "Sent when responding immediately. `{{ runId }}` is replaced with the run's id.",
                    ),
                ),
                (
                    "testBody",
                    about(
                        text("Test body", "{\n  \"hello\": \"world\"\n}", Some("code")),
                        "The request body used when you press Run.",
                    ),
                ),
            ],
        ),
        cfg(
            io(
                def(
                    "trigger.file_watch",
                    "File watcher",
                    Trigger,
                    "Run when files in a folder change",
                    "folder-open",
                ),
                vec![],
                vec![port("out", "Event", Object)],
            ),
            vec![
                ("folder", text("Folder", "~/Downloads", None)),
                (
                    "pattern",
                    about(
                        text("Pattern", "*.pdf", None),
                        "A glob matched against file names, or against paths inside the folder when it has a `/`. Empty matches every file.",
                    ),
                ),
                ("recursive", boolean("Include subfolders", false)),
                ("onCreate", boolean("When a file is added", true)),
                ("onModify", boolean("When a file changes", false)),
                ("onDelete", boolean("When a file is removed", false)),
                (
                    "debounceMs",
                    about(
                        integer("Debounce (ms)", 50, 60_000, 500),
                        "Changes that arrive within this window start one run together.",
                    ),
                ),
            ],
        ),
        // AI
        cfg(
            io(
                def(
                    "ai.prompt",
                    "Prompt",
                    Ai,
                    "Send a prompt to an LLM and stream the reply",
                    "sparkles",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Reply", Text)],
            ),
            vec![
                (
                    "prompt",
                    about(
                        text("Prompt", "{{ input }}", Some("template")),
                        "Use {{ input }} for the incoming value.",
                    ),
                ),
                (
                    "system",
                    text(
                        "System prompt",
                        "You are a helpful assistant.",
                        Some("textarea"),
                    ),
                ),
                ("provider", provider()),
                ("model", model()),
                (
                    "temperature",
                    about(
                        number("Temperature", 0.0, 1.0, 0.7),
                        "OpenAI and Ollama only; Claude models sample at their defaults.",
                    ),
                ),
                ("maxTokens", integer("Max tokens", 1, 128000, 4096)),
            ],
        ),
        cfg(
            io(
                def(
                    "ai.agent",
                    "Agent",
                    Ai,
                    "An LLM that can call other nodes as tools",
                    "bot",
                ),
                vec![port("in", "Task", Any)],
                vec![port("out", "Result", Text), port("tools", "Tools", Any)],
            ),
            vec![
                (
                    "instructions",
                    about(
                        text(
                            "Instructions",
                            "Complete the task. Use the tools when they help.",
                            Some("textarea"),
                        ),
                        "Connect nodes to the Tools port to let the agent call them.",
                    ),
                ),
                ("provider", provider()),
                ("model", model()),
                ("maxSteps", integer("Max steps", 1, 50, 8)),
                ("maxTokens", integer("Max tokens", 1, 128000, 4096)),
            ],
        ),
        cfg(
            io(
                def(
                    "ai.classify",
                    "Classify",
                    Ai,
                    "Sort input into one of several labels",
                    "tags",
                ),
                vec![port("in", "Text", Text)],
                vec![port("out", "Label", Text)],
            ),
            vec![
                (
                    "labels",
                    string_list("Labels", &["positive", "neutral", "negative"]),
                ),
                (
                    "instructions",
                    about(
                        text("Instructions", "", Some("textarea")),
                        "Optional: what each label means.",
                    ),
                ),
                ("provider", provider()),
                ("model", model()),
            ],
        ),
        cfg(
            io(
                def(
                    "ai.extract",
                    "Extract",
                    Ai,
                    "Pull structured JSON out of text",
                    "scan-text",
                ),
                vec![port("in", "Text", Text)],
                vec![port("out", "Data", Object)],
            ),
            vec![
                (
                    "schema",
                    about(
                        text(
                            "Output schema",
                            "{\n  \"type\": \"object\",\n  \"properties\": {\n    \"name\": { \"type\": \"string\" },\n    \"topics\": { \"type\": \"array\", \"items\": { \"type\": \"string\" } }\n  }\n}",
                            Some("code"),
                        ),
                        "JSON Schema the reply must match.",
                    ),
                ),
                (
                    "instructions",
                    about(
                        text("Instructions", "", Some("textarea")),
                        "Optional: hints on what to pull out.",
                    ),
                ),
                ("provider", provider()),
                ("model", model()),
            ],
        ),
        cfg(
            io(
                def(
                    "ai.summarize",
                    "Summarize",
                    Ai,
                    "Condense long text",
                    "align-left",
                ),
                vec![port("in", "Text", Text)],
                vec![port("out", "Summary", Text)],
            ),
            vec![
                (
                    "length",
                    choice("Length", &["short", "medium", "long"], "medium"),
                ),
                ("provider", provider()),
                ("model", model()),
            ],
        ),
        cfg(
            io(
                def(
                    "ai.embed",
                    "Embed",
                    Ai,
                    "Turn text into a vector embedding",
                    "binary",
                ),
                vec![port("in", "Text", Text)],
                vec![port("out", "Vector", List)],
            ),
            vec![(
                "model",
                choice(
                    "Model",
                    &["voyage-3", "text-embedding-3-small", "nomic-embed-text"],
                    "voyage-3",
                ),
            )],
        ),
        // Logic
        cfg(
            io(
                def(
                    "logic.if",
                    "If",
                    Logic,
                    "Branch on a condition",
                    "git-branch",
                ),
                vec![port("in", "Input", Any)],
                vec![port("true", "True", Any), port("false", "False", Any)],
            ),
            vec![(
                "condition",
                about(
                    text("Condition", "{{ input != \"\" }}", Some("template")),
                    "An expression that yields true or false, e.g. {{ input.status == 200 }}.",
                ),
            )],
        ),
        cfg(
            io(
                def(
                    "logic.switch",
                    "Switch",
                    Logic,
                    "Route to one of many branches",
                    "split",
                ),
                vec![port("in", "Input", Any)],
                vec![port("match", "Match", Any), port("default", "Default", Any)],
            ),
            vec![
                ("value", text("Value", "{{ input.type }}", Some("template"))),
                ("cases", string_list("Cases", &["a", "b"])),
            ],
        ),
        cfg(
            io(
                def(
                    "logic.loop",
                    "Loop",
                    Logic,
                    "Run a branch for each item in a list",
                    "repeat",
                ),
                vec![port("in", "Items", List)],
                vec![port("item", "Each item", Any), port("done", "Done", List)],
            ),
            vec![("concurrency", integer("Concurrency", 1, 32, 4))],
        ),
        cfg(
            io(
                def(
                    "logic.merge",
                    "Merge",
                    Logic,
                    "Wait for branches and combine them",
                    "merge",
                ),
                vec![port("in", "Inputs", Any).multiple()],
                vec![port("out", "Merged", List)],
            ),
            vec![(
                "mode",
                choice("Mode", &["wait for all", "first to finish"], "wait for all"),
            )],
        ),
        cfg(
            io(
                def(
                    "logic.delay",
                    "Delay",
                    Logic,
                    "Pause for a set time",
                    "timer",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Output", Any)],
            ),
            vec![("seconds", number("Seconds", 0.0, 86400.0, 1.0))],
        ),
        cfg(
            io(
                def(
                    "logic.code",
                    "Code",
                    Logic,
                    "Run a sandboxed Rhai script",
                    "code",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Output", Any)],
            ),
            vec![(
                "script",
                about(
                    text(
                        "Script",
                        "// `input` holds the incoming value\ninput",
                        Some("code"),
                    ),
                    "Rhai. The last expression is the output; `input` and `nodes` are in scope.",
                ),
            )],
        ),
        // Data
        cfg(
            io(
                def(
                    "data.http",
                    "HTTP request",
                    Data,
                    "Call any HTTP API",
                    "globe",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Response", Object)],
            ),
            vec![
                (
                    "method",
                    choice("Method", &["GET", "POST", "PUT", "PATCH", "DELETE"], "GET"),
                ),
                ("url", text("URL", "https://", Some("template"))),
                ("headers", key_values("Headers")),
                ("body", text("Body", "", Some("code"))),
                ("timeoutSeconds", integer("Timeout (s)", 1, 600, 30)),
                ("retries", integer("Retries", 0, 10, 0)),
                (
                    "failOnError",
                    about(
                        boolean("Fail on HTTP error", true),
                        "Treat 4xx and 5xx responses as a failed step.",
                    ),
                ),
            ],
        ),
        cfg(
            io(
                def(
                    "data.transform",
                    "Transform",
                    Data,
                    "Reshape data with a template",
                    "shuffle",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Output", Any)],
            ),
            vec![(
                "template",
                about(
                    text("Template", "{{ input }}", Some("template")),
                    "A single {{ expression }} keeps its type; anything else renders as text (JSON text is parsed).",
                ),
            )],
        ),
        cfg(
            io(
                def(
                    "data.set",
                    "Set variable",
                    Data,
                    "Store a value for later nodes",
                    "variable",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Output", Any)],
            ),
            vec![
                ("name", text("Name", "value", None)),
                ("value", text("Value", "{{ input }}", Some("template"))),
            ],
        ),
        io(
            def(
                "data.json_parse",
                "Parse JSON",
                Data,
                "Parse a string into JSON",
                "braces",
            ),
            vec![port("in", "Text", Text)],
            vec![port("out", "Data", Object)],
        ),
        // Output
        cfg(
            io(
                def(
                    "output.display",
                    "Display",
                    Output,
                    "Show a result on the Preview page",
                    "monitor",
                ),
                vec![port("in", "Value", Any)],
                vec![],
            ),
            vec![
                ("title", text("Title", "Result", None)),
                (
                    "format",
                    choice("Format", &["auto", "markdown", "json", "text"], "auto"),
                ),
            ],
        ),
        cfg(
            io(
                def(
                    "output.write_file",
                    "Write file",
                    Output,
                    "Write data to a file",
                    "file-output",
                ),
                vec![port("in", "Data", Any)],
                vec![],
            ),
            vec![
                ("path", text("Path", "~/Desktop/output.txt", None)),
                ("append", boolean("Append", false)),
            ],
        ),
        cfg(
            io(
                def(
                    "output.notify",
                    "Notify",
                    Output,
                    "Send a desktop notification",
                    "bell",
                ),
                vec![port("in", "Message", Text)],
                vec![],
            ),
            vec![
                ("title", text("Title", "Minicoder", None)),
                ("body", text("Body", "{{ input }}", Some("template"))),
            ],
        ),
    ]
}

/// The config field a node card shows under its ports, where the first
/// string field isn't the most telling one.
const SUMMARY_FIELDS: &[(&str, &str)] = &[
    ("data.http", "url"),
    ("trigger.webhook", "path"),
    ("trigger.schedule", "cron"),
    ("trigger.file_watch", "folder"),
    ("ai.prompt", "prompt"),
    ("ai.agent", "model"),
    ("ai.classify", "model"),
    ("ai.extract", "model"),
    ("ai.summarize", "model"),
];

pub fn catalog() -> Vec<NodeDescriptor> {
    defs()
        .into_iter()
        .map(|d| {
            let mut config_schema = schema(d.config);
            if let Some((_, field)) = SUMMARY_FIELDS.iter().find(|(k, _)| *k == d.kind) {
                config_schema["x-summary"] = json!(field);
            }
            NodeDescriptor {
                kind: d.kind.into(),
                label: d.label.into(),
                category: d.category,
                description: d.description.into(),
                icon: d.icon.into(),
                inputs: d.inputs,
                outputs: d.outputs,
                config_schema,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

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
            for ports in [&n.inputs, &n.outputs] {
                let ids: HashSet<_> = ports.iter().map(|p| p.id.as_str()).collect();
                assert_eq!(ids.len(), ports.len(), "{}: duplicate port id", n.kind);
            }
            assert!(n.outputs.iter().all(|p| !p.multiple), "{}", n.kind);
            let is_trigger = n.category == NodeCategory::Trigger;
            assert_eq!(n.inputs.is_empty(), is_trigger, "{}: inputs", n.kind);
            let is_sink = n.category == NodeCategory::Output;
            assert_eq!(n.outputs.is_empty(), is_sink, "{}: outputs", n.kind);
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

    /// The browser-only dev build (`pnpm dev:ui`) has no Rust backend, so it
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
