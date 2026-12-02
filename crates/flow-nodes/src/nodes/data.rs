use async_trait::async_trait;
use serde_json::Value;

use super::{input, out, scope_with_input, text};
use crate::template;
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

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
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
