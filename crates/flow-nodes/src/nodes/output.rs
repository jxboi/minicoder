use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{input, out};
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// Shows a value. It has no output ports; the `display` entry it returns is
/// what the UI (and later the Preview page) renders.
pub struct Display;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DisplayConfig {
    pub title: String,
    /// `auto`, `markdown`, `json` or `text`; `auto` picks text for strings
    /// and JSON for everything else.
    pub format: String,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            title: "Result".into(),
            format: "auto".into(),
        }
    }
}

#[async_trait]
impl NodeExecutor for Display {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let DisplayConfig { title, format } = crate::config::parse(config)?;
        let value = input(&inputs);
        let format = match format.as_str() {
            "auto" => match &value {
                Value::String(_) => "text",
                _ => "json",
            },
            other => other,
        };
        Ok(out(
            "display",
            json!({ "title": title, "format": format, "value": value }),
        ))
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
            |_| Arc::new(Display),
        ),
        Builtin::planned(cfg(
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
        )),
        Builtin::planned(cfg(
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
        )),
    ]
}
