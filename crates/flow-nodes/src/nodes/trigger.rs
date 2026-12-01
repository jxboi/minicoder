use async_trait::async_trait;
use serde_json::{Map, Value};

use super::out;
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// Emits its form: each field's test value (typed), overridden by the
/// run's input payload.
pub struct Manual;

fn coerce(raw: &Value, ty: &str) -> Value {
    let Some(s) = raw.as_str() else {
        return raw.clone();
    };
    match ty {
        "number" => s
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(|f| {
                if f.fract() == 0.0 && f.abs() < 9e15 {
                    Some(Value::from(f as i64))
                } else {
                    serde_json::Number::from_f64(f).map(Value::Number)
                }
            })
            .unwrap_or(Value::Null),
        "boolean" => Value::Bool(crate::template::truthy(raw)),
        _ => raw.clone(),
    }
}

#[async_trait]
impl NodeExecutor for Manual {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let mut form = Map::new();
        for field in config["fields"].as_array().into_iter().flatten() {
            let Some(name) = field["name"].as_str().filter(|n| !n.trim().is_empty()) else {
                continue;
            };
            let ty = field["type"].as_str().unwrap_or("text");
            let raw = field
                .get("value")
                .cloned()
                .unwrap_or(Value::String(String::new()));
            form.insert(name.trim().into(), coerce(&raw, ty));
        }
        if let Value::Object(given) = &ctx.run_input {
            form.extend(given.clone());
        }
        Ok(out("out", Value::Object(form)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn emits_typed_test_values_overridden_by_run_input() {
        let config = json!({ "fields": [
            { "name": "topic", "type": "text", "value": "rust" },
            { "name": "count", "type": "number", "value": "3" },
            { "name": "deep", "type": "boolean", "value": "yes" },
            { "name": "", "type": "text", "value": "ignored" }
        ]});
        let ctx = NodeContext::new(
            "r",
            "n",
            json!({ "topic": "tokio" }),
            json!({}),
            CancellationToken::new(),
            Arc::new(|_| {}),
        );
        let out = Manual.execute(Ports::new(), &config, &ctx).await.unwrap();
        assert_eq!(
            out["out"],
            json!({ "topic": "tokio", "count": 3, "deep": true })
        );
    }
}
