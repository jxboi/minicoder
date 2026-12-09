//! Trigger nodes. A Manual trigger emits its form. Schedule, Webhook,
//! Form and File watcher nodes are fired by `flow-trigger`, and then the engine
//! hands the event straight to their output; they only execute on a run
//! started by hand, where they emit a sample event of the same shape so
//! the rest of the workflow can be tried out.

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, TimeZone};
use serde_json::{Map, Value, json};

use super::{out, text};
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

fn iso<Tz: TimeZone>(t: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    t.to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// What a Schedule node emits when it fires at `time` (in the schedule's
/// time zone).
pub fn schedule_event<Tz: TimeZone>(time: &DateTime<Tz>, cron: &str, timezone: &str) -> Value
where
    Tz::Offset: std::fmt::Display,
{
    json!({
        "time": iso(time),
        "timestamp": time.timestamp_millis(),
        "cron": cron,
        "timezone": timezone,
    })
}

/// What a Webhook node emits for one request. `body` is parsed JSON when
/// it is JSON, else text (null when empty).
pub fn webhook_event(
    method: &str,
    path: &str,
    headers: Map<String, Value>,
    query: Map<String, Value>,
    body: Value,
) -> Value {
    json!({
        "method": method,
        "path": path,
        "headers": headers,
        "query": query,
        "body": body,
        "receivedAt": iso(&chrono::Local::now()),
    })
}

/// One changed file, as a File watcher reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub name: String,
    /// `create`, `modify` or `delete`.
    pub kind: &'static str,
}

/// What a File watcher emits for one (debounced) batch of changes. The
/// first change is repeated at the top level for the common one-file case.
pub fn file_event(folder: &str, changes: &[FileChange]) -> Value {
    let events: Vec<Value> = changes
        .iter()
        .map(|c| json!({ "path": c.path, "name": c.name, "kind": c.kind }))
        .collect();
    let first = changes.first();
    json!({
        "folder": folder,
        "path": first.map(|c| c.path.as_str()),
        "name": first.map(|c| c.name.as_str()),
        "kind": first.map(|c| c.kind),
        "count": changes.len(),
        "events": events,
    })
}

/// A schedule run by hand: the event it would emit right now.
pub struct Schedule;

#[async_trait]
impl NodeExecutor for Schedule {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let event = schedule_event(
            &chrono::Local::now(),
            text(config, "cron", ""),
            text(config, "timezone", "local"),
        );
        Ok(out("out", event))
    }
}

/// A webhook run by hand: a sample request carrying the node's test body.
pub struct Webhook;

#[async_trait]
impl NodeExecutor for Webhook {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let raw = text(config, "testBody", "");
        let body = match raw.trim() {
            "" => Value::Null,
            t => serde_json::from_str(t).unwrap_or_else(|_| Value::String(raw.into())),
        };
        let method = match text(config, "method", "POST") {
            "ANY" => "POST",
            m => m,
        };
        let path = format!("/hooks/{}", text(config, "path", "").trim_matches('/'));
        let headers = Map::from_iter([("content-type".into(), json!("application/json"))]);
        let event = webhook_event(method, &path, headers, Map::new(), body);
        Ok(out("out", event))
    }
}

/// A file watcher run by hand: one sample file created in its folder.
pub struct FileWatch;

#[async_trait]
impl NodeExecutor for FileWatch {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let folder = text(config, "folder", "~").trim_end_matches('/');
        let pattern = text(config, "pattern", "");
        let name = match pattern.rsplit('/').next().unwrap_or("") {
            "" | "*" => "example.txt".to_string(),
            p => p
                .replace("**", "")
                .replace('*', "example")
                .replace('?', "x"),
        };
        let change = FileChange {
            path: format!("{folder}/{name}"),
            name,
            kind: "create",
        };
        Ok(out("out", file_event(folder, &[change])))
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
|_| Arc::new(Manual),
),
Builtin::runs(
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
        )
.summary("cron"),
|_| Arc::new(Schedule),
),
Builtin::runs(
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
                    "deliveryIdHeader",
                    about(
                        placeholder(text("Delivery ID header", "", None), "None"),
                        "Published routines: the header that carries each delivery's id, e.g. X-Delivery-Id. Requests without it are refused (400); a retry with an id already received in the last 7 days gets the first run's answer and runs nothing.",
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
        )
.summary("path"),
|_| Arc::new(Webhook),
),
Builtin::runs(
cfg(
            io(
                def(
                    crate::kinds::FORM,
                    "Form",
                    Trigger,
                    "Run when someone submits a form you design",
                    "clipboard-list",
                ),
                vec![],
                vec![port("out", "Answers", Object)],
            ),
            vec![
                ("title", text("Title", "Tell us what you think", None)),
                (
                    "description",
                    about(
                        text("Description", "", Some("textarea")),
                        "Shown under the title.",
                    ),
                ),
                (
                    "fields",
                    about(
                        crate::nodes::form::fields_schema(json!([
                            { "label": "Name", "name": "name", "type": "text", "required": true, "value": "Ada" },
                            { "label": "Email", "name": "email", "type": "email", "required": false, "value": "ada@example.com" },
                            { "label": "Message", "name": "message", "type": "long_text", "required": true, "value": "Loving it so far." }
                        ])),
                        "Each submission starts a run; the answers, keyed by each field's key, are its input. Test values are used when you press Run.",
                    ),
                ),
                ("submitLabel", text("Button", "Submit", None)),
                (
                    "respond",
                    about(
                        choice(
                            "Respond",
                            &["right away", "with the result"],
                            "right away",
                        ),
                        "“with the result” waits up to 30 s for the run and shows what its Display nodes produced, as text and tables. A run that takes longer carries on, and the page says you'll follow up.",
                    ),
                ),
                (
                    "thanks",
                    about(
                        text("After submitting", "Thanks — your answers were sent.", None),
                        "Shown once the run has started (with the result: when it shows nothing, or takes too long).",
                    ),
                ),
                (
                    "contact",
                    about(
                        placeholder(text("Organizer contact", "", None), "Optional (email, phone, or URL)"),
                        "Optional. Shown to guests with their run reference if the workflow fails after receiving their answers.",
                    ),
                ),
                (
                    "accessCode",
                    about(
                        placeholder(text("Access code", "", Some("secret")), "None"),
                        "When set, the page asks for this code and a submission without it starts no run. Share it with the link.",
                    ),
                ),
                (
                    "maxPerMinute",
                    about(
                        integer("Submissions a minute", 0, 10_000, 0),
                        "More than this in a minute are refused with “Too many answers”. 0 for no limit.",
                    ),
                ),
                (
                    "path",
                    about(
                        placeholder(text("Path", "", None), "Workflow id"),
                        "Served at http://127.0.0.1:<port>/forms/<path> while triggers are on. `?<key>=<value>` in the link fills a field in; repeat the key (`?days=Mon&days=Tue`) to tick several multiple choices. Anyone who can reach that address can submit, so before sharing it through a tunnel set an access code and a limit.",
                    ),
                ),
            ],
        )
.summary("title"),
|_| Arc::new(super::form::Form),
),
Builtin::runs(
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
        )
.summary("folder"),
|_| Arc::new(FileWatch),
),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    fn ctx(input: Value) -> NodeContext {
        NodeContext::new(
            "r",
            "n",
            input,
            json!({}),
            CancellationToken::new(),
            Arc::new(|_| {}),
        )
    }

    #[tokio::test]
    async fn emits_typed_test_values_overridden_by_run_input() {
        let config = json!({ "fields": [
            { "name": "topic", "type": "text", "value": "rust" },
            { "name": "count", "type": "number", "value": "3" },
            { "name": "deep", "type": "boolean", "value": "yes" },
            { "name": "", "type": "text", "value": "ignored" }
        ]});
        let ctx = ctx(json!({ "topic": "tokio" }));
        let out = Manual.execute(Ports::new(), &config, &ctx).await.unwrap();
        assert_eq!(
            out["out"],
            json!({ "topic": "tokio", "count": 3, "deep": true })
        );
    }

    #[tokio::test]
    async fn triggers_run_by_hand_emit_sample_events() {
        let hook = Webhook
            .execute(
                Ports::new(),
                &json!({ "method": "ANY", "path": "/digest/", "testBody": "{\"a\": 1}" }),
                &ctx(Value::Null),
            )
            .await
            .unwrap();
        assert_eq!(hook["out"]["method"], "POST");
        assert_eq!(hook["out"]["path"], "/hooks/digest");
        assert_eq!(hook["out"]["body"], json!({ "a": 1 }));

        let text_body = Webhook
            .execute(
                Ports::new(),
                &json!({ "testBody": "plain" }),
                &ctx(Value::Null),
            )
            .await
            .unwrap();
        assert_eq!(text_body["out"]["body"], "plain");

        let tick = Schedule
            .execute(
                Ports::new(),
                &json!({ "cron": "0 9 * * *", "timezone": "UTC" }),
                &ctx(Value::Null),
            )
            .await
            .unwrap();
        assert_eq!(tick["out"]["cron"], "0 9 * * *");
        assert!(tick["out"]["timestamp"].as_i64().unwrap() > 0);

        let file = FileWatch
            .execute(
                Ports::new(),
                &json!({ "folder": "/tmp/in/", "pattern": "*.pdf" }),
                &ctx(Value::Null),
            )
            .await
            .unwrap();
        assert_eq!(file["out"]["path"], "/tmp/in/example.pdf");
        assert_eq!(file["out"]["count"], 1);
        assert_eq!(file["out"]["events"][0]["kind"], "create");
    }
}
