//! Memory nodes: Remember stores a value under a key and Recall reads it
//! back in a later run, so a scheduled workflow can keep state between
//! runs ("only report new items"). Values are scoped to the workflow by
//! default, or shared by every workflow.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use super::{out, scope_with_input};
use crate::template;
use crate::{KvStore, NodeContext, NodeError, NodeExecutor, Ports};

/// The store scope a config's `scope` names.
fn store_scope(scope: &str, ctx: &NodeContext) -> Result<String, NodeError> {
    match scope {
        "workflow" => Ok(format!("workflow:{}", ctx.workflow_id)),
        "global" => Ok("global".into()),
        other => Err(NodeError(format!(
            "unknown scope `{other}`; use workflow or global"
        ))),
    }
}

fn render_key(key: &str, scope: &Value) -> Result<String, NodeError> {
    let key = template::render(key, scope)?;
    let key = key.trim();
    if key.is_empty() {
        return Err(NodeError::new("the key is empty"));
    }
    if key.chars().count() > 200 {
        return Err(NodeError::new("keys are limited to 200 characters"));
    }
    Ok(key.to_string())
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, NodeError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| NodeError(e.to_string()))?
        .map_err(NodeError)
}

/// Reads a remembered value.
pub struct KvGet(pub Arc<dyn KvStore>);

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KvGetConfig {
    /// A template.
    pub key: String,
    /// `workflow` or `global`.
    pub scope: String,
    /// What to output when nothing is stored: a template, whose JSON text
    /// is parsed (`[]` gives an empty list).
    pub default: String,
}

impl Default for KvGetConfig {
    fn default() -> Self {
        Self {
            key: "seen".into(),
            scope: "workflow".into(),
            default: String::new(),
        }
    }
}

#[async_trait]
impl NodeExecutor for KvGet {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: KvGetConfig = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let key = render_key(&cfg.key, &scope)?;
        let store_scope = store_scope(&cfg.scope, ctx)?;
        let kv = self.0.clone();
        let stored = {
            let key = key.clone();
            blocking(move || kv.get(&store_scope, &key)).await?
        };
        let value = match stored {
            Some(v) => v,
            None if cfg.default.trim().is_empty() => Value::Null,
            None => {
                let v = template::eval(&cfg.default, &scope)?;
                match &v {
                    Value::String(s) => serde_json::from_str(s.trim()).unwrap_or(v),
                    _ => v,
                }
            }
        };
        Ok(out("out", value))
    }
}

/// Remembers a value for later runs.
pub struct KvSet(pub Arc<dyn KvStore>);

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KvSetConfig {
    /// A template.
    pub key: String,
    /// `workflow` or `global`.
    pub scope: String,
    /// A template; a single `{{ expression }}` keeps its type. Null
    /// forgets the key.
    pub value: String,
}

impl Default for KvSetConfig {
    fn default() -> Self {
        Self {
            key: "seen".into(),
            scope: "workflow".into(),
            value: "{{ input }}".into(),
        }
    }
}

/// Stored values are kept small: they're memory, not a database.
const MAX_VALUE_BYTES: usize = 1024 * 1024;

#[async_trait]
impl NodeExecutor for KvSet {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: KvSetConfig = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let key = render_key(&cfg.key, &scope)?;
        let store_scope = store_scope(&cfg.scope, ctx)?;
        let value = template::eval(&cfg.value, &scope)?;
        if serde_json::to_string(&value).map_or(0, |s| s.len()) > MAX_VALUE_BYTES {
            return Err(NodeError::new(
                "the value is over 1 MB; remember something smaller, like ids or a summary",
            ));
        }
        let kv = self.0.clone();
        let stored = value.clone();
        blocking(move || kv.set(&store_scope, &key, &stored)).await?;
        Ok(out("out", value))
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    let scope_field = || {
        about(
            choice("Scope", &["workflow", "global"], "workflow"),
            "“workflow” keeps values to this workflow; “global” shares them with every workflow.",
        )
    };
    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        "data.kv_get",
                        "Recall",
                        Data,
                        "Read a value remembered by an earlier run",
                        "brain",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("out", "Value", Any)],
                ),
                vec![
                    ("key", text("Key", "seen", Some("template"))),
                    ("scope", scope_field()),
                    (
                        "default",
                        about(
                            text("Default", "", Some("template")),
                            "Output when nothing is stored yet, e.g. [] for an empty list. Empty outputs null.",
                        ),
                    ),
                ],
            )
            .summary("key"),
            |deps| Arc::new(KvGet(deps.kv.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "data.kv_set",
                        "Remember",
                        Data,
                        "Keep a value for later runs",
                        "archive",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("out", "Value", Any)],
                ),
                vec![
                    ("key", text("Key", "seen", Some("template"))),
                    ("scope", scope_field()),
                    (
                        "value",
                        about(
                            text("Value", "{{ input }}", Some("template")),
                            "What to store; outputs it too. A null value forgets the key.",
                        ),
                    ),
                ],
            )
            .summary("key"),
            |deps| Arc::new(KvSet(deps.kv.clone())),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::MemoryKv;

    fn ctx(workflow: &str) -> NodeContext {
        NodeContext::detached(json!({})).with_workflow(workflow)
    }

    #[tokio::test]
    async fn remembered_values_come_back_in_later_runs_of_the_same_workflow() {
        let kv: Arc<dyn KvStore> = Arc::new(MemoryKv::default());
        let set = KvSet(kv.clone());
        let get = KvGet(kv.clone());
        let config = json!({ "key": "seen-{{ input.feed }}" });

        // Nothing stored yet: the default, parsed.
        let got = get
            .execute(
                out("in", json!({ "feed": "hn" })),
                &json!({ "key": "seen-hn", "default": "[]" }),
                &ctx("a"),
            )
            .await
            .unwrap();
        assert_eq!(got["out"], json!([]));

        let set_config = json!({ "key": "seen-{{ input.feed }}", "value": "{{ input.ids }}" });
        let got = set
            .execute(
                out("in", json!({ "feed": "hn", "ids": [1, 2] })),
                &set_config,
                &ctx("a"),
            )
            .await
            .unwrap();
        assert_eq!(got["out"], json!([1, 2]));

        let got = get
            .execute(out("in", json!({ "feed": "hn" })), &config, &ctx("a"))
            .await
            .unwrap();
        assert_eq!(got["out"], json!([1, 2]));
        // Another workflow doesn't see it, unless the scope is global.
        let got = get
            .execute(out("in", json!({ "feed": "hn" })), &config, &ctx("b"))
            .await
            .unwrap();
        assert_eq!(got["out"], json!(null));

        let global = json!({ "key": "who", "scope": "global" });
        set.execute(out("in", json!("Ada")), &global, &ctx("a"))
            .await
            .unwrap();
        let got = get
            .execute(out("in", json!(null)), &global, &ctx("b"))
            .await
            .unwrap();
        assert_eq!(got["out"], json!("Ada"));

        // Null forgets.
        set.execute(out("in", json!(null)), &global, &ctx("a"))
            .await
            .unwrap();
        let got = get
            .execute(out("in", json!(null)), &global, &ctx("b"))
            .await
            .unwrap();
        assert_eq!(got["out"], json!(null));

        let err = get
            .execute(out("in", json!(null)), &json!({ "key": " " }), &ctx("a"))
            .await
            .unwrap_err();
        assert_eq!(err.0, "the key is empty");
        let err = get
            .execute(
                out("in", json!(null)),
                &json!({ "scope": "team" }),
                &ctx("a"),
            )
            .await
            .unwrap_err();
        assert!(err.0.contains("unknown scope"), "{err}");
    }
}
