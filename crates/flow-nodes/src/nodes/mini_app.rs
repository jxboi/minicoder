//! Mini apps in a workflow (docs/MINI-APPS-PLAN.md, Phases 1c and 3):
//! **Mini app submitted** starts a run for each new record, **Add to mini
//! app** adds one through the same checks as the page, **Event
//! availability** reads an event's seats without taking any, and **Mini
//! app summary** gives a workflow the numbers a mini app's Overview shows
//! (with an event picked, that event across every mini app linked to it).
//!
//! The first three name their mini app in `miniApp` (its id, or its slug)
//! and keep its field keys in `fields`, which the Inspector fills when the
//! app is picked: the trigger grows an output per field, and Add to mini
//! app an input per field. A run always checks against the app's current
//! revision, whatever `fields` says.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use super::{out, scope_with_input};
use crate::mini_apps::{AddError, MiniAppData, RunRef};
use crate::{NodeContext, NodeError, NodeExecutor, Ports, template};

/// The trigger's outputs besides one per field.
pub const SUBMITTED_PORTS: &[&str] = &[
    "record",
    "confirmation",
    "source",
    "status",
    "reason",
    "event",
];

/// `output.mini_app_add`'s `onInvalid`: fail the step (default), or send
/// the field messages to `errors`.
pub const ON_INVALID_FAIL: &str = "fail";
pub const ON_INVALID_CONTINUE: &str = "continue";

fn app_of(config: &Value) -> Result<&str, NodeError> {
    match config["miniApp"].as_str().map(str::trim) {
        Some(app) if !app.is_empty() => Ok(app),
        _ => Err(NodeError("Pick a mini app".into())),
    }
}

/// The field keys the node was set up with.
fn field_keys(config: &Value) -> Vec<String> {
    config["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// **Mini app submitted**: emits the record that started the run (its run
/// input), or, run by hand, the app's newest record.
pub struct MiniAppSubmitted(pub Arc<dyn MiniAppData>);

#[async_trait]
impl NodeExecutor for MiniAppSubmitted {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let app = app_of(config)?;
        let submission = if ctx.run_input["record"].is_object() {
            ctx.run_input.clone()
        } else {
            self.0
                .latest(app)
                .await
                .map_err(NodeError)?
                .ok_or_else(|| {
                    NodeError(
                        "This mini app has no records yet: add one with Try it on its page".into(),
                    )
                })?
        };
        let mut ports = Ports::new();
        for key in field_keys(config) {
            let v = submission.get(&key).cloned().unwrap_or(Value::Null);
            ports.insert(key, v);
        }
        for port in SUBMITTED_PORTS {
            let v = submission.get(*port).cloned().unwrap_or(Value::Null);
            ports.insert((*port).into(), v);
        }
        Ok(ports)
    }
}

/// **Add to mini app**: `values` (an object, such as AI extract's output),
/// then each field's own input on top, checked against the app's current
/// revision and added as a record with source `workflow`.
pub struct MiniAppAdd(pub Arc<dyn MiniAppData>);

#[async_trait]
impl NodeExecutor for MiniAppAdd {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let app = app_of(config)?;
        let mut values: Map<String, Value> = match inputs.get("values") {
            Some(Value::Object(o)) => o.clone(),
            Some(Value::Null) | None => Map::new(),
            Some(other) => {
                return Err(NodeError(format!(
                    "Values should be an object of answers by field key, not {other}"
                )));
            }
        };
        for (key, v) in &inputs {
            if key != "values" {
                values.insert(key.clone(), v.clone());
            }
        }
        let run = RunRef {
            run_id: ctx.run_id.clone(),
            workflow_id: ctx.workflow_id.clone(),
        };
        match self.0.add(app, values, run).await {
            Ok(submission) => {
                let mut ports = Ports::new();
                ports.insert("record".into(), submission["record"].clone());
                ports.insert("status".into(), submission["status"].clone());
                Ok(ports)
            }
            Err(AddError::Invalid(errors))
                if config["onInvalid"].as_str() == Some(ON_INVALID_CONTINUE) =>
            {
                let mut ports = Ports::new();
                ports.insert("errors".into(), json!(errors));
                Ok(ports)
            }
            Err(e) => Err(NodeError(e.message())),
        }
    }
}

/// **Event availability**: an event's seats as they stand. It reserves
/// nothing; whether a patron got a seat is always the record's `status`.
pub struct EventAvailability(pub Arc<dyn MiniAppData>);

#[async_trait]
impl NodeExecutor for EventAvailability {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let scope = scope_with_input(&ctx.scope, &inputs);
        let event = template::render(config["event"].as_str().unwrap_or(""), &scope)?;
        let event = event.trim();
        if event.is_empty() {
            return Err(NodeError("Pick an event, or give its id or name".into()));
        }
        let found = self.0.availability(event).await.map_err(NodeError)?;
        let mut ports = Ports::new();
        for port in [
            "open",
            "quota",
            "seats_taken",
            "seats_left",
            "full",
            "event",
        ] {
            ports.insert(port.into(), found[port].clone());
        }
        Ok(ports)
    }
}

/// **Mini app summary**.
pub const SUMMARY_KIND: &str = "data.mini_app_summary";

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
    use crate::kinds::{EVENT_AVAILABILITY, MINI_APP, MINI_APP_ADD};
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;

    let app = || {
        about(
            json!({ "type": "string", "title": "Mini app", "default": "", "x-widget": "mini_app" }),
            "Its records are checked against the app's current fields.",
        )
    };
    let keys = || hidden(string_list("Fields", &[]));
    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        MINI_APP,
                        "Mini app submitted",
                        Trigger,
                        "Run for each new record of a mini app, from its page or a workflow",
                        "clipboard-check",
                    ),
                    vec![],
                    vec![
                        port("record", "Record", Object),
                        port("confirmation", "Confirmation", Text),
                        port("source", "Source", Text),
                        port("status", "Status", Text),
                        port("reason", "Reason", Text),
                        port("event", "Event", Object),
                    ],
                ),
                vec![("miniApp", app()), ("fields", keys())],
            )
            .summary("miniApp")
            .outputs_from("fields", "", Any),
            |deps| Arc::new(MiniAppSubmitted(deps.mini_apps.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        MINI_APP_ADD,
                        "Add to mini app",
                        Output,
                        "Add a record, checked like the mini app's page",
                        "clipboard-plus",
                    ),
                    vec![port("values", "Values", Object)],
                    vec![
                        port("record", "Record", Object),
                        port("status", "Status", Text),
                        port("errors", "Errors", List),
                    ],
                ),
                vec![
                    ("miniApp", app()),
                    ("fields", keys()),
                    (
                        "onInvalid",
                        about(
                            choice(
                                "On invalid",
                                &[ON_INVALID_FAIL, ON_INVALID_CONTINUE],
                                ON_INVALID_FAIL,
                            ),
                            "fail: the step fails with the field messages. continue: they go to Errors, so the workflow can ask for what's missing.",
                        ),
                    ),
                ],
            )
            .summary("miniApp")
            .inputs_from("fields", "", Any),
            |deps| Arc::new(MiniAppAdd(deps.mini_apps.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        EVENT_AVAILABILITY,
                        "Event availability",
                        Data,
                        "Seats left at an event, without taking one",
                        "ticket",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![
                        port("open", "Open", Boolean),
                        port("quota", "Quota", Any),
                        port("seats_taken", "Seats taken", Number),
                        port("seats_left", "Seats left", Any),
                        port("full", "Full", Boolean),
                        port("event", "Event", Object),
                    ],
                ),
                vec![(
                    "event",
                    about(
                        json!({ "type": "string", "title": "Event", "default": "", "x-widget": "event" }),
                        "Picked, or an id or name from an earlier step, e.g. {{ input.event }}.",
                    ),
                )],
            )
            .summary("event"),
            |deps| Arc::new(EventAvailability(deps.mini_apps.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        SUMMARY_KIND,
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
    use super::*;
    use std::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    /// One `add` call: the app, its values and the run that added them.
    type Added = (String, Map<String, Value>, RunRef);

    /// Remembers what was added; refuses an empty email.
    #[derive(Default)]
    struct Book {
        added: Mutex<Vec<Added>>,
    }

    #[async_trait]
    impl MiniAppData for Book {
        async fn summary(&self, _: &str, _: &str) -> Result<Value, String> {
            unreachable!("not used by these nodes")
        }

        async fn add(
            &self,
            app: &str,
            values: Map<String, Value>,
            run: RunRef,
        ) -> Result<Value, AddError> {
            if values
                .get("email")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
            {
                return Err(AddError::Invalid(vec![crate::mini_apps::FieldError {
                    field: "email".into(),
                    label: "Email".into(),
                    message: "Required".into(),
                }]));
            }
            self.added
                .lock()
                .unwrap()
                .push((app.into(), values.clone(), run));
            let record = json!({ "values": values, "confirmation": "GALA-0001", "source": "workflow", "status": "confirmed" });
            Ok(crate::mini_apps::submission(
                &record,
                json!({ "name": "Gala Night" }),
            ))
        }
        async fn latest(&self, _: &str) -> Result<Option<Value>, String> {
            Ok(None)
        }
        async fn availability(&self, event: &str) -> Result<Value, String> {
            Ok(
                json!({ "open": true, "quota": 3, "seats_taken": 1, "seats_left": 2, "full": false, "event": { "name": event } }),
            )
        }
    }

    fn ctx(input: Value) -> NodeContext {
        let mut ctx = NodeContext::new(
            "run-1",
            "n",
            input,
            json!({}),
            CancellationToken::new(),
            Arc::new(|_| {}),
        );
        ctx.workflow_id = "wf".into();
        ctx
    }

    #[tokio::test]
    async fn add_merges_values_with_field_inputs_and_names_the_run() {
        let book = Arc::new(Book::default());
        let node = MiniAppAdd(book.clone());
        let config =
            json!({ "miniApp": "gala-rsvp", "fields": ["name", "email"], "onInvalid": "fail" });
        let mut inputs = Ports::new();
        inputs.insert(
            "values".into(),
            json!({ "name": "Ada", "email": "old@example.com" }),
        );
        inputs.insert("email".into(), json!("ada@example.com"));
        let out = node
            .execute(inputs, &config, &ctx(json!({})))
            .await
            .unwrap();
        assert_eq!(out["status"], "confirmed");
        assert_eq!(out["record"]["confirmation"], "GALA-0001");
        let added = book.added.lock().unwrap();
        assert_eq!(
            added[0].1["email"], "ada@example.com",
            "a field's own input wins"
        );
        assert_eq!(
            added[0].2,
            RunRef {
                run_id: "run-1".into(),
                workflow_id: "wf".into()
            }
        );
    }

    #[tokio::test]
    async fn invalid_values_fail_or_go_to_errors() {
        let node = MiniAppAdd(Arc::new(Book::default()));
        let mut inputs = Ports::new();
        inputs.insert("values".into(), json!({ "name": "Ada" }));
        let fail = json!({ "miniApp": "gala-rsvp", "onInvalid": "fail" });
        let e = node
            .execute(inputs.clone(), &fail, &ctx(json!({})))
            .await
            .unwrap_err();
        assert_eq!(e.0, "Email: Required");
        let carry_on = json!({ "miniApp": "gala-rsvp", "onInvalid": "continue" });
        let out = node
            .execute(inputs, &carry_on, &ctx(json!({})))
            .await
            .unwrap();
        assert_eq!(
            out["errors"],
            json!([{ "field": "email", "label": "Email", "message": "Required" }])
        );
        assert!(
            !out.contains_key("record"),
            "nothing downstream of record runs"
        );
    }

    #[tokio::test]
    async fn the_trigger_emits_a_port_per_field_and_the_record() {
        let node = MiniAppSubmitted(Arc::new(Book::default()));
        let record = json!({ "values": { "patron_name": "Ada" }, "confirmation": "GALA-7K3QX", "source": "page", "status": "full", "reason": "no_seats" });
        let input = crate::mini_apps::submission(&record, json!({ "name": "Gala Night" }));
        let config = json!({ "miniApp": "gala-rsvp", "fields": ["patron_name", "email"] });
        let out = node
            .execute(Ports::new(), &config, &ctx(input))
            .await
            .unwrap();
        assert_eq!(out["patron_name"], "Ada");
        assert_eq!(
            out["email"],
            Value::Null,
            "a field the record lacks is empty"
        );
        assert_eq!(out["status"], "full");
        assert_eq!(out["event"]["name"], "Gala Night");
        assert_eq!(out["record"]["event"]["name"], "Gala Night");
        let none = node
            .execute(Ports::new(), &config, &ctx(json!({})))
            .await
            .unwrap_err();
        assert!(none.0.contains("no records yet"), "{}", none.0);
    }

    #[tokio::test]
    async fn availability_takes_a_templated_event() {
        let node = EventAvailability(Arc::new(Book::default()));
        let mut inputs = Ports::new();
        inputs.insert("in".into(), json!({ "event": "Gala Night" }));
        let out = node
            .execute(
                inputs,
                &json!({ "event": "{{ input.event }}" }),
                &ctx(json!({})),
            )
            .await
            .unwrap();
        assert_eq!(
            (out["seats_left"].clone(), out["full"].clone()),
            (json!(2), json!(false))
        );
        assert_eq!(out["event"]["name"], "Gala Night");
    }
}

#[cfg(test)]
mod summary_tests {
    use serde_json::json;

    use super::*;

    struct Fake;

    #[async_trait]
    impl MiniAppData for Fake {
        async fn summary(&self, app: &str, event: &str) -> Result<Value, String> {
            Ok(json!({ "app": app, "event": event }))
        }

        async fn add(
            &self,
            _: &str,
            _: serde_json::Map<String, Value>,
            _: crate::mini_apps::RunRef,
        ) -> Result<Value, crate::mini_apps::AddError> {
            unreachable!("not used by Mini app summary")
        }

        async fn latest(&self, _: &str) -> Result<Option<Value>, String> {
            unreachable!("not used by Mini app summary")
        }

        async fn availability(&self, _: &str) -> Result<Value, String> {
            unreachable!("not used by Mini app summary")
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
