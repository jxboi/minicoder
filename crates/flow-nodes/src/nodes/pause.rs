//! Nodes that pause the run: Approve waits for a person to pick an option,
//! Wait for answers for a person to fill in fields, Wait for webhook for a
//! request to the webhook server. They pause through
//! [`NodeContext::wait`], so a run paused on them is saved as `waiting`,
//! survives the app restarting, and resumes when answered.

use std::sync::Arc;

use async_trait::async_trait;
use flow_core::run::{Wait, WaitKind};
use serde_json::{Value, json};

use super::{input, out, scope_with_input};
use crate::schema::*;
use crate::{Builtin, NodeContext, NodeError, NodeExecutor, Ports, RunPolicy, template};

/// Prefix of Approve's per-option output ports.
pub const CHOICE_PORT_PREFIX: &str = "choice:";
/// The port a wait that ran out of time goes to.
pub const TIMEOUT_PORT: &str = "timeout";

/// Pauses until someone picks one of `options`, then sends its input to
/// that option's port (`choice:<option>`), or to `timeout` if no one
/// answers in time.
pub struct Approve;

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ApproveConfig {
    pub message: String,
    pub options: Vec<String>,
    /// 0 waits until answered.
    pub timeout_minutes: f64,
}

impl Default for ApproveConfig {
    fn default() -> Self {
        Self {
            message: "Approve this?\n\n{{ input }}".into(),
            options: vec!["Approve".into(), "Reject".into()],
            timeout_minutes: 0.0,
        }
    }
}

fn deadline(since: i64, minutes: f64) -> Option<i64> {
    (minutes > 0.0).then(|| since + (minutes * 60_000.0) as i64)
}

fn as_text(v: Value) -> String {
    match v {
        Value::String(s) => s,
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// No timeout or retries of their own: the wait's deadline is the limit,
/// and a retry would ask again.
fn pause_policy(config: &Value) -> RunPolicy {
    RunPolicy {
        timeout: None,
        retries: 0,
        ..RunPolicy::from_config(config)
    }
}

#[async_trait]
impl NodeExecutor for Approve {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: ApproveConfig = crate::config::parse(config)?;
        let options: Vec<String> = cfg
            .options
            .iter()
            .filter(|o| !o.trim().is_empty())
            .cloned()
            .collect();
        if options.is_empty() {
            return Err(NodeError::new("add at least one option to choose from"));
        }
        let scope = scope_with_input(&ctx.scope, &inputs);
        let message = template::render(&cfg.message, &scope)?;
        let since = crate::now_ms();
        let wait = Wait {
            key: ctx.wait_key(None),
            node: String::new(),
            iteration: None,
            kind: WaitKind::Approval,
            message: message.trim().to_string(),
            options,
            correlation: None,
            fields: serde_json::Value::Null,
            since,
            deadline: deadline(since, cfg.timeout_minutes),
        };
        let value = input(&inputs);
        match ctx.wait(wait).await {
            Some(answer) => {
                let choice = answer.choice.unwrap_or_default();
                ctx.log(format!("{choice} (via {})", answer.via));
                Ok(out(
                    &format!("{CHOICE_PORT_PREFIX}{choice}"),
                    json!({
                        "choice": choice,
                        "comment": answer.comment.unwrap_or_default(),
                        "via": answer.via,
                        "input": value,
                    }),
                ))
            }
            None => {
                ctx.log("no answer in time");
                Ok(out(TIMEOUT_PORT, json!({ "input": value })))
            }
        }
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        pause_policy(config)
    }
}

/// Pauses until one person fills in `fields` (designed like a Form
/// trigger's), in the app or at a signed link, then sends the typed
/// answers to `answers`, or the input to `timeout` if no one answers in
/// time.
pub struct Ask;

/// The port a Wait for answers node's answers go to.
pub const ANSWERS_PORT: &str = "answers";

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AskConfig {
    pub message: String,
    pub fields: Value,
    /// 0 waits until answered.
    pub timeout_minutes: f64,
}

impl Default for AskConfig {
    fn default() -> Self {
        Self {
            message: "A few details, please".into(),
            fields: Value::Array(Vec::new()),
            timeout_minutes: 0.0,
        }
    }
}

#[async_trait]
impl NodeExecutor for Ask {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: AskConfig = crate::config::parse(config)?;
        let fields = super::form::fields(&json!({ "fields": cfg.fields }));
        if fields.iter().all(|f| f.ty == "hidden") {
            return Err(NodeError::new("add at least one field to fill in"));
        }
        let scope = scope_with_input(&ctx.scope, &inputs);
        let message = template::render(&cfg.message, &scope)?;
        let since = crate::now_ms();
        let wait = Wait {
            key: ctx.wait_key(None),
            node: String::new(),
            iteration: None,
            kind: WaitKind::Form,
            message: message.trim().to_string(),
            options: Vec::new(),
            correlation: None,
            fields: cfg.fields.clone(),
            since,
            deadline: deadline(since, cfg.timeout_minutes),
        };
        let value = input(&inputs);
        match ctx.wait(wait).await {
            Some(answer) => {
                let given = answer.data.as_object().cloned().unwrap_or_default();
                // Checked when answered; typed again here so the output
                // is the same whichever way it came.
                let answers = super::form::validate(&fields, &given).unwrap_or(given);
                ctx.log(format!("answered (via {})", answer.via));
                Ok(out(
                    ANSWERS_PORT,
                    json!({ "answers": answers, "via": answer.via, "input": value }),
                ))
            }
            None => {
                ctx.log("no answer in time");
                Ok(out(TIMEOUT_PORT, json!({ "input": value })))
            }
        }
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        pause_policy(config)
    }
}

/// Pauses until a request arrives at the webhook server's
/// `/wait/<key>`, where `key` is templated from the run's data (an order
/// id, a ticket number). The request goes to `out`; no request in time
/// goes to `timeout`.
pub struct WaitForWebhook;

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WaitForWebhookConfig {
    pub key: String,
    /// 0 waits until a request comes.
    pub timeout_minutes: f64,
}

impl Default for WaitForWebhookConfig {
    fn default() -> Self {
        Self {
            key: "{{ input.id }}".into(),
            timeout_minutes: 60.0,
        }
    }
}

/// A webhook wait key as it appears in a URL path segment.
fn clean_key(key: &str) -> String {
    key.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

#[async_trait]
impl NodeExecutor for WaitForWebhook {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: WaitForWebhookConfig = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let key = clean_key(&as_text(template::eval(&cfg.key, &scope)?));
        if key.trim_matches('-').is_empty() {
            return Err(NodeError(format!(
                "the key “{}” is empty here; it should name something unique to this run, like {{{{ input.id }}}}",
                cfg.key
            )));
        }
        let since = crate::now_ms();
        let wait = Wait {
            key: ctx.wait_key(None),
            node: String::new(),
            iteration: None,
            kind: WaitKind::Webhook,
            message: format!("Waiting for a request to /wait/{key}"),
            options: Vec::new(),
            correlation: Some(key),
            fields: serde_json::Value::Null,
            since,
            deadline: deadline(since, cfg.timeout_minutes),
        };
        let value = input(&inputs);
        match ctx.wait(wait).await {
            Some(answer) => {
                let mut request = match answer.data {
                    Value::Object(m) => m,
                    other => serde_json::Map::from_iter([("body".to_string(), other)]),
                };
                request.insert("input".into(), value);
                Ok(out("out", Value::Object(request)))
            }
            None => {
                ctx.log("no request in time");
                Ok(out(TIMEOUT_PORT, json!({ "input": value })))
            }
        }
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        pause_policy(config)
    }
}

pub(crate) fn builtins() -> Vec<Builtin> {
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        crate::kinds::APPROVE,
                        "Approve",
                        Logic,
                        "Pause until someone approves",
                        "user-check",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port(TIMEOUT_PORT, "No answer", Object)],
                ),
                vec![
                    (
                        "message",
                        about(
                            text("Message", "Approve this?\n\n{{ input }}", Some("template")),
                            "What the person is asked. Shown in Preview, the notification and the approval link.",
                        ),
                    ),
                    (
                        "options",
                        about(
                            string_list("Options", &["Approve", "Reject"]),
                            "The choices. Each gets its own output, carrying { choice, comment, via, input }.",
                        ),
                    ),
                    (
                        "timeoutMinutes",
                        about(
                            number("Timeout (minutes)", 0.0, 525_600.0, 0.0),
                            "Give up after this long and send the input to No answer; 0 waits until answered.",
                        ),
                    ),
                ],
            )
            .outputs_from("options", CHOICE_PORT_PREFIX, Object)
            .summary("message"),
            |_| Arc::new(Approve),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        crate::kinds::ASK,
                        "Wait for answers",
                        Logic,
                        "Pause until someone fills in a few fields",
                        "clipboard-pen",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![
                        port(ANSWERS_PORT, "Answers", Object),
                        port(TIMEOUT_PORT, "No answer", Object),
                    ],
                ),
                vec![
                    (
                        "message",
                        about(
                            text("Question", "A few details, please", Some("template")),
                            "What the person is asked, above the fields. Shown in Preview, the Inbox and the answer link.",
                        ),
                    ),
                    (
                        "fields",
                        about(
                            super::form::fields_schema(json!([
                                { "label": "Room", "name": "room", "type": "select", "required": true, "options": "Studio A\nStudio B", "value": "Studio A" },
                                { "label": "Note", "name": "note", "type": "long_text", "required": false, "value": "" }
                            ])),
                            "Checked like a form's. Answers sends { answers, via, input }; answers are keyed by each field's key.",
                        ),
                    ),
                    (
                        "timeoutMinutes",
                        about(
                            number("Timeout (minutes)", 0.0, 525_600.0, 0.0),
                            "Give up after this long and send the input to No answer; 0 waits until answered.",
                        ),
                    ),
                ],
            )
            .summary("message"),
            |_| Arc::new(Ask),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        crate::kinds::WAIT_FOR_WEBHOOK,
                        "Wait for webhook",
                        Logic,
                        "Pause until a matching request arrives",
                        "webhook",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![
                        port("out", "Request", Object),
                        port(TIMEOUT_PORT, "No request", Object),
                    ],
                ),
                vec![
                    (
                        "key",
                        about(
                            text("Key", "{{ input.id }}", Some("template")),
                            "Unique to this run. The run resumes on any request to /wait/<key> on the webhook server (Settings → Triggers has its port).",
                        ),
                    ),
                    (
                        "timeoutMinutes",
                        about(
                            number("Timeout (minutes)", 0.0, 525_600.0, 60.0),
                            "Give up after this long and send the input to No request; 0 waits until a request comes.",
                        ),
                    ),
                ],
            ),
            |_| Arc::new(WaitForWebhook),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Waits;
    use flow_core::Answer;

    fn ctx(waits: &Waits) -> NodeContext {
        NodeContext::detached(json!({}))
            .with_waits(waits.clone())
            .with_iteration(Some(2))
    }

    async fn opened(waits: &Waits) -> (String, Wait) {
        loop {
            if let Some(w) = waits.open().into_iter().next() {
                return w;
            }
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn ask_checks_and_types_the_answers() {
        let waits = Waits::new();
        let c = ctx(&waits);
        let config = json!({
            "message": "Room for {{ input.group }}?",
            "fields": [
                { "name": "room", "type": "select", "options": "A\nB", "required": true },
                { "name": "seats", "type": "number" }
            ]
        });
        let task = tokio::spawn(async move {
            Ask.execute(out("in", json!({ "group": 7 })), &config, &c)
                .await
        });
        let (run, wait) = opened(&waits).await;
        assert_eq!(wait.kind, WaitKind::Form);
        assert_eq!(wait.message, "Room for 7?");
        let answer = |data: Value| Answer {
            via: "link".into(),
            data,
            ..Answer::default()
        };
        let wrong = waits
            .answer(
                &run,
                &wait.key,
                answer(json!({ "room": "C", "seats": "x" })),
            )
            .unwrap_err();
        assert_eq!(
            wrong,
            "Room: Choose one of the options; Seats: Enter a number"
        );
        waits
            .answer(
                &run,
                &wait.key,
                answer(json!({ "room": "B", "seats": "12" })),
            )
            .unwrap();
        let ports = task.await.unwrap().unwrap();
        assert_eq!(
            ports[ANSWERS_PORT],
            json!({ "answers": { "room": "B", "seats": 12 }, "via": "link", "input": { "group": 7 } })
        );
        assert!(
            waits
                .answer(&run, &wait.key, answer(json!({ "room": "A" })))
                .is_err(),
            "a second answer is refused"
        );
    }

    #[tokio::test]
    async fn ask_takes_the_timeout_port_when_no_one_answers() {
        let waits = Waits::new();
        let c = ctx(&waits);
        let config = json!({
            "fields": [{ "name": "room", "type": "text" }],
            "timeoutMinutes": 0.0005
        });
        let ports = Ask
            .execute(out("in", json!("x")), &config, &c)
            .await
            .unwrap();
        assert_eq!(ports[TIMEOUT_PORT], json!({ "input": "x" }));
        let empty = Ask
            .execute(Ports::new(), &json!({ "fields": [] }), &ctx(&waits))
            .await
            .unwrap_err();
        assert!(empty.0.contains("add at least one field"), "{empty:?}");
    }

    #[tokio::test]
    async fn approve_routes_to_the_picked_option() {
        let waits = Waits::new();
        let c = ctx(&waits);
        let config = json!({ "message": "Ship {{ input.v }}?", "options": ["Ship", "Hold"] });
        let task = tokio::spawn(async move {
            Approve
                .execute(out("in", json!({ "v": "1.2" })), &config, &c)
                .await
        });
        let (run, wait) = opened(&waits).await;
        assert_eq!(wait.key, "node#2");
        assert_eq!(wait.message, "Ship 1.2?");
        assert_eq!(wait.options, vec!["Ship", "Hold"]);
        assert_eq!(wait.deadline, None);
        waits
            .answer(
                &run,
                &wait.key,
                Answer {
                    choice: Some("Hold".into()),
                    comment: Some("after the freeze".into()),
                    via: "preview".into(),
                    data: Value::Null,
                },
            )
            .unwrap();
        let ports = task.await.unwrap().unwrap();
        assert_eq!(
            ports["choice:Hold"],
            json!({ "choice": "Hold", "comment": "after the freeze", "via": "preview", "input": { "v": "1.2" } })
        );
    }

    #[tokio::test]
    async fn approve_times_out_to_no_answer() {
        let waits = Waits::new();
        let config = json!({ "timeoutMinutes": 0.0005 });
        let ports = Approve
            .execute(out("in", json!(1)), &config, &ctx(&waits))
            .await
            .unwrap();
        assert_eq!(ports[TIMEOUT_PORT], json!({ "input": 1 }));
        let err = Approve
            .execute(Ports::new(), &json!({ "options": [" "] }), &ctx(&waits))
            .await
            .unwrap_err();
        assert!(err.0.contains("at least one option"), "{err}");
        assert_eq!(Approve.policy(&json!({})).timeout, None);
    }

    #[tokio::test]
    async fn wait_for_webhook_resumes_on_its_key() {
        let waits = Waits::new();
        let c = ctx(&waits);
        let task = tokio::spawn(async move {
            WaitForWebhook
                .execute(
                    out("in", json!({ "order": "A 7" })),
                    &json!({ "key": "order-{{ input.order }}" }),
                    &c,
                )
                .await
        });
        let (_, wait) = opened(&waits).await;
        assert_eq!(wait.correlation.as_deref(), Some("order-A-7"));
        assert!(wait.deadline.is_some(), "an hour by default");
        let (run, key) = waits.by_correlation("order-A-7").unwrap();
        waits
            .answer(
                &run,
                &key,
                Answer {
                    via: "webhook".into(),
                    data: json!({ "method": "POST", "body": { "paid": true } }),
                    ..Answer::default()
                },
            )
            .unwrap();
        let ports = task.await.unwrap().unwrap();
        assert_eq!(ports["out"]["body"]["paid"], json!(true));
        assert_eq!(ports["out"]["input"]["order"], json!("A 7"));

        let err = WaitForWebhook
            .execute(
                out("in", json!({ "id": " " })),
                &json!({ "key": "{{ input.id }}" }),
                &ctx(&waits),
            )
            .await
            .unwrap_err();
        assert!(err.0.contains("is empty here"), "{err}");
    }

    #[test]
    fn approve_ports_follow_its_options() {
        let d = crate::catalog()
            .into_iter()
            .find(|d| d.kind == crate::kinds::APPROVE)
            .unwrap();
        let ids: Vec<String> = d
            .outputs_for(&json!({ "options": ["Yes", "No"] }))
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, vec!["choice:Yes", "choice:No", "timeout"]);
    }
}
