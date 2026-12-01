use async_trait::async_trait;
use serde_json::{Value, json};

use super::{input, out, text};
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// Shows a value. It has no output ports; the `display` entry it returns is
/// what the UI (and later the Preview page) renders.
pub struct Display;

#[async_trait]
impl NodeExecutor for Display {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let value = input(&inputs);
        let format = match text(config, "format", "auto") {
            "auto" => match &value {
                Value::String(_) => "text",
                _ => "json",
            },
            other => other,
        };
        Ok(out(
            "display",
            json!({ "title": text(config, "title", "Result"), "format": format, "value": value }),
        ))
    }
}
