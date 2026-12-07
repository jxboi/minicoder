//! **Mini app summary** (`data.mini_app_summary`, docs/MINI-APPS-PLAN.md,
//! Phase 1c): the numbers a mini app's Overview shows, for a workflow, such
//! as a daily "34 new RSVPs, 112 of 150 seats" message. With an event
//! picked, it reports that event across every mini app linked to it. It
//! only reads.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use super::{out, scope_with_input};
use crate::mini_apps::MiniAppData;
use crate::{NodeContext, NodeError, NodeExecutor, Ports, template};

pub const KIND: &str = "data.mini_app_summary";

pub struct MiniAppSummary(pub Arc<dyn MiniAppData>);

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MiniAppSummaryConfig {
    /// A mini app's name or id; a template.
    pub app: String,
    /// An event's name or id; a template. Empty: the app's own numbers.
    pub event: String,
}

#[async_trait]
impl NodeExecutor for MiniAppSummary {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: MiniAppSummaryConfig = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let app = template::render(&cfg.app, &scope)?.trim().to_string();
        let event = template::render(&cfg.event, &scope)?.trim().to_string();
        if app.is_empty() && event.is_empty() {
            return Err(NodeError::new("pick a mini app or an event"));
        }
        let summary = self.0.summary(&app, &event).await.map_err(NodeError)?;
        Ok(out("out", summary))
    }
}

pub(super) fn builtins() -> Vec<crate::Builtin> {
    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        KIND,
                        "Mini app summary",
                        Data,
                        "How many have signed up: a mini app's totals and seats left",
                        "chart-column",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("out", "Summary", Object)],
                ),
                vec![
                    (
                        "app",
                        about(
                            text("Mini app", "", Some("template")),
                            "Its name or id, as in Mini apps. Can be empty when an event is picked.",
                        ),
                    ),
                    (
                        "event",
                        about(
                            text("Event", "", Some("template")),
                            "An event's name or id: report it across every mini app linked to it. Empty: the mini app's own numbers.",
                        ),
                    ),
                ],
            )
            .summary("app"),
            |deps| Arc::new(MiniAppSummary(deps.mini_apps.clone())),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    struct Fake;

    #[async_trait]
    impl MiniAppData for Fake {
        async fn summary(&self, app: &str, event: &str) -> Result<Value, String> {
            Ok(json!({ "app": app, "event": event }))
        }
    }

    #[tokio::test]
    async fn names_are_templates_and_one_is_needed() {
        let node = MiniAppSummary(Arc::new(Fake));
        let ctx = NodeContext::detached(json!({}));
        let got = node
            .execute(
                out("in", json!({ "which": "Gala RSVP" })),
                &json!({ "app": "{{ input.which }}" }),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(got["out"], json!({ "app": "Gala RSVP", "event": "" }));
        let err = node
            .execute(out("in", json!({})), &json!({}), &ctx)
            .await
            .unwrap_err();
        assert_eq!(err.0, "pick a mini app or an event");
        let none = MiniAppSummary(Arc::new(crate::mini_apps::NoMiniApps))
            .execute(out("in", json!({})), &json!({ "app": "Gala" }), &ctx)
            .await
            .unwrap_err();
        assert!(none.0.contains("database"), "{}", none.0);
    }
}
