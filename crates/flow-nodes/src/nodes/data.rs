use async_trait::async_trait;
use serde_json::Value;

use super::{input, out, scope_with_input, text};
use crate::template;
use crate::{FsPolicy, NodeContext, NodeError, NodeExecutor, Ports};

/// Reshapes data with a template. Text that is a JSON object or array is
/// parsed, so a template can build structured output.
pub struct Transform;

fn parse_json_text(value: Value) -> Value {
    if let Value::String(s) = &value {
        let t = s.trim_start();
        if t.starts_with('{') || t.starts_with('[') {
            if let Ok(parsed) = serde_json::from_str(s) {
                return parsed;
            }
        }
    }
    value
}

#[async_trait]
impl NodeExecutor for Transform {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let scope = scope_with_input(&ctx.scope, &inputs);
        let value = template::eval(text(config, "template", "{{ input }}"), &scope)?;
        Ok(out("out", parse_json_text(value)))
    }
}

/// Evaluates its value template; later nodes read it by node id.
pub struct SetVariable;

#[async_trait]
impl NodeExecutor for SetVariable {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let scope = scope_with_input(&ctx.scope, &inputs);
        let value = template::eval(text(config, "value", "{{ input }}"), &scope)?;
        Ok(out("out", value))
    }
}

pub struct JsonParse;

#[async_trait]
impl NodeExecutor for JsonParse {
    async fn execute(
        &self,
        inputs: Ports,
        _config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let value = match input(&inputs) {
            Value::String(s) => {
                serde_json::from_str(&s).map_err(|e| NodeError(format!("not valid JSON: {e}")))?
            }
            other => other,
        };
        Ok(out("out", value))
    }
}

/// Reads a text or JSON file inside the allowed folders.
pub struct ReadFile(pub FsPolicy);

/// Larger files are refused rather than loaded into a run's trace.
const MAX_READ_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReadFileConfig {
    /// A template; relative paths are read from the default folder.
    pub path: String,
    /// `auto`, `text` or `json`; `auto` parses `.json` files and reads the
    /// rest as text.
    pub format: String,
}

impl Default for ReadFileConfig {
    fn default() -> Self {
        Self {
            path: "notes.txt".into(),
            format: "auto".into(),
        }
    }
}

#[async_trait]
impl NodeExecutor for ReadFile {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let ReadFileConfig { path, format } = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let raw = template::render(&path, &scope)?;
        let path = self.0.readable(&raw)?;
        let shown = path.display();
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| NodeError(format!("can't read {shown}: {e}")))?;
        if !meta.is_file() {
            return Err(NodeError(format!("{shown} isn't a file")));
        }
        if meta.len() > MAX_READ_BYTES {
            return Err(NodeError(format!(
                "{shown} is {} MB; files over 10 MB aren't read",
                meta.len() / (1024 * 1024)
            )));
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|e| NodeError(format!("can't read {shown}: {e}")))?;
        let text =
            String::from_utf8(bytes).map_err(|_| NodeError(format!("{shown} isn't UTF-8 text")))?;
        let as_json = match format.as_str() {
            "json" => true,
            "text" => false,
            "auto" => path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json")),
            other => return Err(NodeError(format!("unknown format `{other}`"))),
        };
        let value = if as_json {
            serde_json::from_str(&text)
                .map_err(|e| NodeError(format!("{shown} isn't valid JSON: {e}")))?
        } else {
            Value::String(text)
        };
        Ok(out("out", value))
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![
        Builtin::runs(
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
            |_| Arc::new(Transform),
        ),
        Builtin::runs(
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
            |_| Arc::new(SetVariable),
        ),
        Builtin::runs(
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
            |_| Arc::new(JsonParse),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "data.read_file",
                        "Read file",
                        Data,
                        "Read a text or JSON file",
                        "file-input",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("out", "Contents", Any)],
                ),
                vec![
                    (
                        "path",
                        about(
                            text("Path", "notes.txt", Some("template")),
                            "Relative paths are read from ~/Minicoder. Full or ~/ paths must be in an allowed folder (~/Minicoder, Desktop, Documents, Downloads).",
                        ),
                    ),
                    (
                        "format",
                        about(
                            choice("Format", &["auto", "text", "json"], "auto"),
                            "“auto” parses .json files and reads everything else as text.",
                        ),
                    ),
                ],
            ),
            |deps| Arc::new(ReadFile(deps.fs.clone())),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn read_file_reads_text_and_json_inside_its_folders() {
        use crate::fs::tests::TempDir;
        let tmp = TempDir::new("read");
        let root = tmp.0.join("root");
        std::fs::create_dir_all(root.join("in")).unwrap();
        std::fs::write(root.join("in/a.txt"), "hello").unwrap();
        std::fs::write(root.join("in/b.json"), r#"{"n": 1}"#).unwrap();
        std::fs::write(root.join("in/bad.json"), "{").unwrap();
        std::fs::write(tmp.0.join("secret.txt"), "no").unwrap();
        let policy = FsPolicy::sandbox(&root);
        let read = |config: Value| {
            let node = ReadFile(policy.clone());
            async move {
                let ctx = NodeContext::detached(json!({}));
                node.execute(out("in", json!("a")), &config, &ctx).await
            }
        };

        let got = read(json!({ "path": "in/{{ input }}.txt" })).await.unwrap();
        assert_eq!(got["out"], json!("hello"));
        let got = read(json!({ "path": "in/b.json" })).await.unwrap();
        assert_eq!(got["out"], json!({ "n": 1 }));
        let got = read(json!({ "path": "in/b.json", "format": "text" }))
            .await
            .unwrap();
        assert_eq!(got["out"], json!(r#"{"n": 1}"#));

        let err = read(json!({ "path": "in/bad.json" })).await.unwrap_err();
        assert!(err.0.contains("isn't valid JSON"), "{err}");
        let err = read(json!({ "path": "../secret.txt" })).await.unwrap_err();
        assert!(err.0.contains(".."), "{err}");
        let abs = tmp.0.join("secret.txt");
        let err = read(json!({ "path": abs.to_str().unwrap() }))
            .await
            .unwrap_err();
        assert!(err.0.contains("outside"), "{err}");
        let err = read(json!({ "path": "in" })).await.unwrap_err();
        assert!(err.0.contains("isn't a file"), "{err}");
    }

    async fn transform(template: &str, input: Value, scope: Value) -> Result<Value, NodeError> {
        let ctx = NodeContext::detached(scope);
        let inputs = super::super::out("in", input);
        let config = json!({ "template": template });
        Ok(Transform.execute(inputs, &config, &ctx).await?["out"].clone())
    }

    #[tokio::test]
    async fn transform_references_other_nodes() {
        let scope = json!({ "nodes": { "http_1": { "output": { "out": {
            "status": 200,
            "body": { "name": "minicoder", "stars": 42 }
        } } } } });
        assert_eq!(
            transform(
                "{{ nodes.http_1.output.out.body.stars }}",
                json!(null),
                scope.clone()
            )
            .await
            .unwrap(),
            json!(42)
        );
        assert_eq!(
            transform(
                "{{ nodes.http_1.output.out.body.name }} has {{ nodes.http_1.output.out.body.stars }} stars",
                json!(null),
                scope.clone()
            )
            .await
            .unwrap(),
            json!("minicoder has 42 stars")
        );
        // Text that is JSON comes out structured.
        assert_eq!(
            transform(
                r#"{"repo": "{{ nodes.http_1.output.out.body.name }}", "who": "{{ input }}"}"#,
                json!("me"),
                scope
            )
            .await
            .unwrap(),
            json!({ "repo": "minicoder", "who": "me" })
        );
    }

    #[tokio::test]
    async fn transform_reads_its_input_and_reports_bad_references() {
        assert_eq!(
            transform(
                "{{ input.a + input.b }}",
                json!({ "a": 2, "b": 3 }),
                json!({})
            )
            .await
            .unwrap(),
            json!(5)
        );
        let err = transform(
            "{{ nodes.ghost.output.out }}",
            json!(null),
            json!({ "nodes": {} }),
        )
        .await
        .unwrap_err();
        assert!(err.0.contains("undefined"), "{err}");
    }

    #[tokio::test]
    async fn json_parse() {
        let ctx = NodeContext::detached(json!({}));
        let ok = JsonParse
            .execute(
                super::super::out("in", json!("{\"a\": [1]}")),
                &json!({}),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(ok["out"], json!({ "a": [1] }));
        assert!(
            JsonParse
                .execute(super::super::out("in", json!("{nope")), &json!({}), &ctx)
                .await
                .is_err()
        );
    }
}
