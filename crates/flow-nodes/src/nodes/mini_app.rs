//! Mini apps in a workflow (docs/MINI-APPS-PLAN.md, Phases 1c and 3):
//! **Mini app submitted** starts a run for each new record, **Add to mini
//! app** adds one through the same checks as the page, **Event
//! availability** reads an event's seats without taking any, and **Mini
//! app summary** gives a workflow the numbers a mini app's Overview shows
//! (with an event picked, that event across every mini app linked to it).
//! **Find records** (Phase 4) looks up an app's records, such as an earlier
//! sign-up from the same email.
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
use crate::mini_apps::{AddError, EmailRequest, MiniAppData, RunRef};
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

/// **Email the patron**'s templates when the node is added: a confirmed
/// record (or one with no event) and one that got no seat.
pub const CONFIRMED_SUBJECT: &str =
    "You're registered{% if event %} for {{ event.name }}{% endif %}";
pub const CONFIRMED_BODY: &str = "Hi,\n\nYou're registered{% if event %} for **{{ event.name }}** on {{ event.starts }}{% endif %}. Your confirmation number is **{{ confirmation }}**.\n\nSee you there.";
pub const FULL_SUBJECT: &str =
    "Sorry, {% if event %}{{ event.name }}{% else %}it{% endif %} is full";
pub const WAITLISTED_SUBJECT: &str =
    "You're on the waitlist{% if event %} for {{ event.name }}{% endif %}";
pub const WAITLISTED_BODY: &str = "Hi,\n\n{% if event %}{{ event.name }}{% else %}The event{% endif %} is full, so you're on the waitlist{% if position %}, number **{{ position }}** in line{% endif %}. We'll email you if a seat frees up.";
pub const FULL_BODY: &str = "Hi,\n\nSorry, {% if event %}{{ event.name }}{% else %}the event{% endif %} is full, so we couldn't register you.";

/// `output.mini_app_email`'s `onFailure`: fail the step (default), or send
/// the reason to `error`.
pub const ON_FAILURE_FAIL: &str = "fail";
pub const ON_FAILURE_CONTINUE: &str = "continue";

/// `v` with every text in it Markdown-escaped, so a patron's answer is
/// shown as typed and never formats the email.
fn escaped(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(super::outlook::send::markdown_escape(s)),
        Value::Array(a) => Value::Array(a.iter().map(escaped).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), escaped(v))).collect()),
        v => v.clone(),
    }
}

/// The subject and body of the email for `submission` (a record as **Mini
/// app submitted** emits it): the full templates when its status is
/// `full`, else the confirmed ones. Each template can use the record's
/// fields by key, `confirmation`, `status`, `source` and `event` (`name`,
/// `starts`, `ends`, `location`, …). The subject is one line of plain
/// text; in the body (simple Markdown) every value is escaped, so what a
/// patron typed is never formatting, and the send escapes it into HTML.
pub fn compose(
    submission: &Value,
    confirmed: (&str, &str),
    full: (&str, &str),
) -> Result<(String, String), NodeError> {
    compose_all(
        submission,
        confirmed,
        full,
        (WAITLISTED_SUBJECT, WAITLISTED_BODY),
    )
}

/// [`compose`] with the templates for a `waitlisted` record too
/// (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4), which can use `position`.
pub fn compose_all(
    submission: &Value,
    confirmed: (&str, &str),
    full: (&str, &str),
    waitlisted: (&str, &str),
) -> Result<(String, String), NodeError> {
    let (subject, body) = match submission["status"].as_str() {
        Some("full") => full,
        Some("waitlisted") => waitlisted,
        _ => confirmed,
    };
    let mut scope = submission.clone();
    if let Some(o) = scope.as_object_mut() {
        o.remove("record");
    }
    let subject = template::render(subject, &scope)?
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let body = template::render(body, &escaped(&scope))?;
    Ok((subject, body))
}

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MiniAppEmailConfig {
    pub mini_app: String,
    pub connection: String,
    pub to: String,
    pub subject: String,
    pub body: String,
    pub full_subject: String,
    pub full_body: String,
    pub waitlist_subject: String,
    pub waitlist_body: String,
    pub approve: bool,
    pub on_failure: String,
}

/// **Email the patron**: one email about the `record` it's given, to the
/// record's own Email field and nowhere else, at most once per record and
/// node. Sent automatically (default) or put in the Inbox to approve.
pub struct MiniAppEmail(pub Arc<dyn MiniAppData>);

#[async_trait]
impl NodeExecutor for MiniAppEmail {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: MiniAppEmailConfig = crate::config::parse(config)?;
        let carry_on = cfg.on_failure == ON_FAILURE_CONTINUE;
        let failed = |message: String| -> Result<Ports, NodeError> {
            if carry_on {
                Ok(out("error", Value::String(message)))
            } else {
                Err(NodeError(message))
            }
        };
        let app = app_of(config)?.to_string();
        let record = match inputs.get("record") {
            Some(r) => r,
            None => {
                return failed(
                    "Connect a record (from Mini app submitted or Add to mini app)".into(),
                );
            }
        };
        // A whole record, or Mini app submitted's output with it inside.
        let id = record["id"]
            .as_str()
            .or_else(|| record["record"]["id"].as_str())
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            return failed(
                "Record should be a mini app record (from Mini app submitted or Add to mini app)"
                    .into(),
            );
        }
        if cfg.connection.trim().is_empty() {
            return Err(NodeError("Pick the Outlook connection to send with".into()));
        }
        let or = |s: String, d: &str| {
            if s.trim().is_empty() {
                d.to_string()
            } else {
                s
            }
        };
        let req = EmailRequest {
            app,
            record: id,
            to: cfg.to.trim().to_string(),
            connection: cfg.connection.trim().to_string(),
            subject: or(cfg.subject, CONFIRMED_SUBJECT),
            body: or(cfg.body, CONFIRMED_BODY),
            full_subject: or(cfg.full_subject, FULL_SUBJECT),
            full_body: or(cfg.full_body, FULL_BODY),
            waitlist_subject: or(cfg.waitlist_subject, WAITLISTED_SUBJECT),
            waitlist_body: or(cfg.waitlist_body, WAITLISTED_BODY),
            approve: cfg.approve,
            run: RunRef {
                run_id: ctx.run_id.clone(),
                workflow_id: ctx.workflow_id.clone(),
            },
            node_id: ctx.node_id.clone(),
        };
        match self.0.email(req).await {
            Ok(row) if row["state"] == "failed" => failed(
                row["outcome"]
                    .as_str()
                    .unwrap_or("Outlook didn't send it")
                    .to_string(),
            ),
            Ok(row) => Ok(out("sent", row)),
            Err(e) => failed(e),
        }
    }
}

/// **Find records**' filters as the Inspector keeps them: a field, how to
/// compare (`equals`, `contains`, `is_empty`) and a value template.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FindFilterConfig {
    pub field: String,
    pub op: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MiniAppFindConfig {
    pub mini_app: String,
    pub filters: Vec<FindFilterConfig>,
    /// Templates: a date (`2027-01-12`, the computer's time zone), a date
    /// and time (RFC 3339) or milliseconds since the epoch. Empty: no bound.
    pub created_after: String,
    pub created_before: String,
    /// `newest` (default) or `oldest` first.
    pub sort: String,
    pub limit: f64,
}

impl Default for MiniAppFindConfig {
    fn default() -> Self {
        Self {
            mini_app: String::new(),
            filters: Vec::new(),
            created_after: String::new(),
            created_before: String::new(),
            sort: SORT_NEWEST.into(),
            limit: FIND_DEFAULT_LIMIT as f64,
        }
    }
}

pub const SORT_NEWEST: &str = "newest";
pub const SORT_OLDEST: &str = "oldest";
/// The filter operators, as `flow_store::mini_apps::FindOp` names them.
pub const FIND_OPS: &[&str] = &["equals", "contains", "is_empty"];
/// **Find records**' limit when none is set, and the most it may be
/// (the store's `FIND_DEFAULT` and `FIND_MAX`).
pub const FIND_DEFAULT_LIMIT: u32 = 20;
pub const FIND_MAX_LIMIT: u32 = 500;

/// A **Find records** time bound, in ms since the epoch: `None` when blank.
pub fn time_bound(text: &str, which: &str) -> Result<Option<i64>, NodeError> {
    use chrono::{Local, NaiveDate, TimeZone};
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if let Ok(ms) = t.parse::<i64>() {
        return Ok(Some(ms));
    }
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(t) {
        return Ok(Some(at.timestamp_millis()));
    }
    if let Ok(day) = NaiveDate::parse_from_str(t, "%Y-%m-%d")
        && let Some(at) = Local
            .from_local_datetime(&day.and_hms_opt(0, 0, 0).expect("midnight"))
            .earliest()
    {
        return Ok(Some(at.timestamp_millis()));
    }
    Err(NodeError(format!(
        "{which} should be a date like 2027-01-12, a date and time like 2027-01-12T19:00:00+08:00, or milliseconds; got “{t}”"
    )))
}

/// **Find records**: a mini app's records matching every filter, through
/// the store's index on when they arrived. Outputs `records` (up to the
/// limit) and `count` (every match).
pub struct MiniAppFind(pub Arc<dyn MiniAppData>);

#[async_trait]
impl NodeExecutor for MiniAppFind {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: MiniAppFindConfig = crate::config::parse(config)?;
        let app = app_of(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let mut filters = Vec::new();
        for f in &cfg.filters {
            let field = f.field.trim();
            if field.is_empty() {
                continue;
            }
            let op = if f.op.is_empty() {
                "equals"
            } else {
                f.op.as_str()
            };
            if !FIND_OPS.contains(&op) {
                return Err(NodeError(format!(
                    "“{op}” isn't a filter: use equals, contains or is_empty"
                )));
            }
            let value = if op == "is_empty" {
                String::new()
            } else {
                template::render(&f.value, &scope)?
            };
            filters.push(json!({ "field": field, "op": op, "value": value }));
        }
        let after = time_bound(
            &template::render(&cfg.created_after, &scope)?,
            "Created after",
        )?;
        let before = time_bound(
            &template::render(&cfg.created_before, &scope)?,
            "Created before",
        )?;
        let limit = if cfg.limit.is_finite() && cfg.limit >= 1.0 {
            (cfg.limit as u32).min(FIND_MAX_LIMIT)
        } else {
            FIND_DEFAULT_LIMIT
        };
        let query = json!({
            "filters": filters,
            "createdAfter": after,
            "createdBefore": before,
            "oldestFirst": cfg.sort == SORT_OLDEST,
            "limit": limit,
        });
        let found = self.0.find(app, query).await.map_err(NodeError)?;
        let records = found["records"].clone();
        let count = found["count"].as_i64().unwrap_or(0);
        ctx.log(format!(
            "{count} {} found",
            if count == 1 { "record" } else { "records" }
        ));
        let mut ports = Ports::new();
        ports.insert("records".into(), records);
        ports.insert("count".into(), json!(count));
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
    use crate::kinds::{EVENT_AVAILABILITY, MINI_APP, MINI_APP_ADD, MINI_APP_EMAIL, MINI_APP_FIND};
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
                        MINI_APP_EMAIL,
                        "Email the patron",
                        Output,
                        "Email a record's own address once through Outlook: confirmed, or full",
                        "mail-check",
                    ),
                    vec![port("record", "Record", Object)],
                    vec![port("sent", "Sent", Object), port("error", "Error", Text)],
                ),
                vec![
                    ("miniApp", app()),
                    (
                        "connection",
                        about(
                            placeholder(text("Outlook connection", "", Some("connection")), "Choose"),
                            "An Outlook connection with Also send mail (Settings → Connections). It sends only to the record's own address: no CC, BCC or attachments.",
                        ),
                    ),
                    (
                        "to",
                        about(
                            json!({ "type": "string", "title": "To", "default": "", "x-widget": "mini_app_email_field" }),
                            "One of the mini app's Email fields. Empty: its first.",
                        ),
                    ),
                    (
                        "approve",
                        about(
                            boolean("Approve each email in the Inbox", false),
                            "Off: Send automatically, at most once per record. On: each email waits in the Inbox with its recipient, subject and text, and an edit needs a new approval.",
                        ),
                    ),
                    (
                        "subject",
                        about(
                            text("Subject (confirmed)", CONFIRMED_SUBJECT, Some("template")),
                            "Sent when the record got a seat, or has no event. Use the record's fields by key, {{ confirmation }} and {{ event.name }}, {{ event.starts }}.",
                        ),
                    ),
                    (
                        "body",
                        about(
                            text("Message (confirmed)", CONFIRMED_BODY, Some("textarea")),
                            "Plain text or simple Markdown (**bold**, *italic*, [links](https://…), - lists). Values are escaped.",
                        ),
                    ),
                    (
                        "fullSubject",
                        about(
                            text("Subject (full)", FULL_SUBJECT, Some("template")),
                            "Sent when the event was full: the record's status is full.",
                        ),
                    ),
                    (
                        "fullBody",
                        about(
                            text("Message (full)", FULL_BODY, Some("textarea")),
                            "No confirmation number: the patron isn't registered.",
                        ),
                    ),
                    (
                        "waitlistSubject",
                        about(
                            text("Subject (waitlisted)", WAITLISTED_SUBJECT, Some("template")),
                            "Sent when the event was full and the record joined its waitlist: its status is waitlisted.",
                        ),
                    ),
                    (
                        "waitlistBody",
                        about(
                            text("Message (waitlisted)", WAITLISTED_BODY, Some("textarea")),
                            "Use {{ position }} for their place in line.",
                        ),
                    ),
                    (
                        "onFailure",
                        about(
                            choice(
                                "On failure",
                                &[ON_FAILURE_FAIL, ON_FAILURE_CONTINUE],
                                ON_FAILURE_FAIL,
                            ),
                            "fail: the step fails with the reason. continue: the reason goes to Error.",
                        ),
                    ),
                ],
            )
            .summary("miniApp"),
            |deps| Arc::new(MiniAppEmail(deps.mini_apps.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        MINI_APP_FIND,
                        "Find records",
                        Data,
                        "Look up a mini app's records, such as an earlier sign-up from the same email",
                        "search",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![
                        port("records", "Records", List),
                        port("count", "Count", Number),
                    ],
                ),
                vec![
                    ("miniApp", app()),
                    (
                        "filters",
                        about(
                            json!({
                                "type": "array",
                                "title": "Filters",
                                "default": [],
                                "x-widget": "mini_app_filters",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "field": { "type": "string", "title": "Field" },
                                        "op": { "type": "string", "title": "Is", "enum": FIND_OPS },
                                        "value": { "type": "string", "title": "Value", "x-widget": "template" }
                                    }
                                }
                            }),
                            "Every filter must match. Equals ignores case; values can use templates, e.g. {{ nodes.trigger.output.email }}.",
                        ),
                    ),
                    (
                        "createdAfter",
                        about(
                            text("Created after", "", Some("template")),
                            "A date (2027-01-12), a date and time, or milliseconds. Empty: any time.",
                        ),
                    ),
                    (
                        "createdBefore",
                        about(
                            text("Created before", "", Some("template")),
                            "Records that arrived before this. Empty: up to now.",
                        ),
                    ),
                    (
                        "sort",
                        about(
                            choice("Sort", &[SORT_NEWEST, SORT_OLDEST], SORT_NEWEST),
                            "By when each record arrived.",
                        ),
                    ),
                    (
                        "limit",
                        about(
                            number("Limit", 1.0, FIND_MAX_LIMIT as f64, FIND_DEFAULT_LIMIT as f64),
                            "The most records to output (up to 500). Count is every match.",
                        ),
                    ),
                ],
            )
            .summary("miniApp"),
            |deps| Arc::new(MiniAppFind(deps.mini_apps.clone())),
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

    #[test]
    fn compose_picks_the_template_by_status_and_escapes_values() {
        let record = json!({ "values": { "patron_name": "<b>**Bo**</b>" }, "confirmation": "GALA-7K3QX", "source": "page", "status": "confirmed" });
        let event = json!({ "name": "Gala Night", "starts": "Tue 12 Jan 2027, 19:00 +08" });
        let sub = crate::mini_apps::submission(&record, event);
        let confirmed = (
            "Hi {{ patron_name }}: {{ event.name }}",
            "Dear {{ patron_name }}, **{{ confirmation }}**.",
        );
        let full = (FULL_SUBJECT, FULL_BODY);
        let (subject, body) = compose(&sub, confirmed, full).unwrap();
        assert_eq!(
            subject, "Hi <b>**Bo**</b>: Gala Night",
            "the subject is plain text"
        );
        assert_eq!(body, "Dear <b>\\*\\*Bo\\*\\*</b>, **GALA-7K3QX**.");
        let html = crate::nodes::outlook::send::markdown_html(&body);
        assert_eq!(
            html,
            "<div><p>Dear &lt;b&gt;**Bo**&lt;/b&gt;, <strong>GALA-7K3QX</strong>.</p></div>"
        );

        let mut gone = record.clone();
        gone["status"] = json!("full");
        let sub = crate::mini_apps::submission(&gone, json!({ "name": "Gala Night" }));
        let (subject, body) = compose(&sub, (CONFIRMED_SUBJECT, CONFIRMED_BODY), full).unwrap();
        assert_eq!(subject, "Sorry, Gala Night is full");
        assert!(!body.contains("GALA-"), "{body}");
        let none = crate::mini_apps::submission(&record, Value::Null);
        let (subject, body) = compose(&none, (CONFIRMED_SUBJECT, CONFIRMED_BODY), full).unwrap();
        assert_eq!(subject, "You're registered");
        assert!(body.contains("**GALA-7K3QX**"), "{body}");
        // A waitlisted record gets the waitlist email, with its place.
        let waiting = json!({ "values": { "patron_name": "Ada" }, "confirmation": "GALA-7K3QX", "source": "page",
            "status": "waitlisted", "event": { "name": "Gala Night" }, "position": 2 });
        let (subject, body) = compose(&waiting, (CONFIRMED_SUBJECT, CONFIRMED_BODY), full).unwrap();
        assert_eq!(subject, "You're on the waitlist for Gala Night");
        assert!(body.contains("number **2** in line"), "{body}");
    }

    #[tokio::test]
    async fn email_names_the_record_node_and_run_and_can_carry_on() {
        #[derive(Default)]
        struct Outbox(Mutex<Vec<EmailRequest>>);
        #[async_trait]
        impl MiniAppData for Outbox {
            async fn summary(&self, _: &str, _: &str) -> Result<Value, String> {
                unreachable!()
            }
            async fn add(
                &self,
                _: &str,
                _: Map<String, Value>,
                _: RunRef,
            ) -> Result<Value, AddError> {
                unreachable!()
            }
            async fn latest(&self, _: &str) -> Result<Option<Value>, String> {
                unreachable!()
            }
            async fn availability(&self, _: &str) -> Result<Value, String> {
                unreachable!()
            }
            async fn email(&self, req: EmailRequest) -> Result<Value, String> {
                let n = self.0.lock().unwrap().len();
                self.0.lock().unwrap().push(req);
                if n == 0 {
                    Ok(json!({ "state": "accepted" }))
                } else {
                    Err("connection `outlook` may not send mail".into())
                }
            }
        }
        let book = Arc::new(Outbox::default());
        let node = MiniAppEmail(book.clone());
        let mut inputs = Ports::new();
        inputs.insert(
            "record".into(),
            json!({ "id": "rec-1", "status": "confirmed" }),
        );
        let config = json!({ "miniApp": "gala-rsvp", "connection": "outlook" });
        let mut c = ctx(json!({}));
        c.node_id = "email_confirmed".into();
        let got = node.execute(inputs.clone(), &config, &c).await.unwrap();
        assert_eq!(got["sent"]["state"], "accepted");
        let req = book.0.lock().unwrap()[0].clone();
        assert_eq!(
            (
                req.record.as_str(),
                req.node_id.as_str(),
                req.run.run_id.as_str()
            ),
            ("rec-1", "email_confirmed", "run-1")
        );
        assert_eq!(
            (req.subject.as_str(), req.approve),
            (CONFIRMED_SUBJECT, false)
        );
        let err = node.execute(inputs.clone(), &config, &c).await.unwrap_err();
        assert!(err.0.contains("may not send"), "{}", err.0);
        let mut carry_on = config.clone();
        carry_on["onFailure"] = json!("continue");
        let got = node.execute(inputs, &carry_on, &c).await.unwrap();
        assert!(got["error"].as_str().unwrap().contains("may not send"));
        let none = node.execute(Ports::new(), &config, &c).await.unwrap_err();
        assert!(none.0.contains("Connect a record"), "{}", none.0);
    }

    #[tokio::test]
    async fn find_fills_filter_values_from_templates_and_caps_the_limit() {
        #[derive(Default)]
        struct Records(Mutex<Vec<(String, Value)>>);
        #[async_trait]
        impl MiniAppData for Records {
            async fn summary(&self, _: &str, _: &str) -> Result<Value, String> {
                unreachable!()
            }
            async fn add(
                &self,
                _: &str,
                _: Map<String, Value>,
                _: RunRef,
            ) -> Result<Value, AddError> {
                unreachable!()
            }
            async fn latest(&self, _: &str) -> Result<Option<Value>, String> {
                unreachable!()
            }
            async fn availability(&self, _: &str) -> Result<Value, String> {
                unreachable!()
            }
            async fn find(&self, app: &str, query: Value) -> Result<Value, String> {
                self.0.lock().unwrap().push((app.into(), query));
                Ok(json!({ "records": [{ "id": "r1" }, { "id": "r2" }], "count": 2 }))
            }
        }
        let book = Arc::new(Records::default());
        let node = MiniAppFind(book.clone());
        let config = json!({
            "miniApp": "gala-rsvp",
            "filters": [
                { "field": "email", "op": "equals", "value": "{{ input.email }}" },
                { "field": "phone", "op": "is_empty", "value": "{{ ignored }}" },
                { "field": "", "op": "equals", "value": "skipped" }
            ],
            "createdAfter": "2027-01-12T00:00:00Z",
            "sort": "oldest",
            "limit": 9999
        });
        let got = node
            .execute(
                out("in", json!({ "email": "ada@example.com" })),
                &config,
                &ctx(json!({})),
            )
            .await
            .unwrap();
        assert_eq!(
            (got["count"].clone(), got["records"][1]["id"].clone()),
            (json!(2), json!("r2"))
        );
        let (app, query) = book.0.lock().unwrap()[0].clone();
        assert_eq!(app, "gala-rsvp");
        assert_eq!(
            query,
            json!({
                "filters": [
                    { "field": "email", "op": "equals", "value": "ada@example.com" },
                    { "field": "phone", "op": "is_empty", "value": "" }
                ],
                "createdAfter": 1_799_712_000_000_i64,
                "createdBefore": null,
                "oldestFirst": true,
                "limit": 500
            })
        );
        node.execute(
            Ports::new(),
            &json!({ "miniApp": "gala-rsvp" }),
            &ctx(json!({})),
        )
        .await
        .unwrap();
        assert_eq!(
            book.0.lock().unwrap()[1].1["limit"],
            20,
            "the default limit"
        );
        let bad = node
            .execute(
                Ports::new(),
                &json!({ "miniApp": "x", "createdBefore": "soon" }),
                &ctx(json!({})),
            )
            .await
            .unwrap_err();
        assert!(bad.0.contains("Created before"), "{}", bad.0);
        let op = node
            .execute(
                Ports::new(),
                &json!({ "miniApp": "x", "filters": [{ "field": "a", "op": "like" }] }),
                &ctx(json!({})),
            )
            .await
            .unwrap_err();
        assert!(op.0.contains("isn't a filter"), "{}", op.0);
        assert!(
            node.execute(Ports::new(), &json!({}), &ctx(json!({})))
                .await
                .is_err()
        );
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
