//! Form triggers on the webhook server: `GET /forms/<path>` shows the
//! form a Form node designs, and `POST` checks the answers and, when they
//! pass, starts a run with them as its input. A form that doesn't pass
//! comes back with what's wrong next to each field and the answers kept.
//!
//! The same pages serve a published routine's form on the runner's port
//! (`admission.rs`) and a Wait for answers node's link (`waits.rs`).
//!
//! Before a submission becomes a run it passes, in order: the form's
//! per-minute limit (429), the honeypot (a filled one gets the thank-you
//! page and starts nothing), the access code (403) and the fields' rules
//! (400).

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use flow_engine::{RunRecord, RunStatus};
use flow_nodes::nodes::form::{self, FormField, RATING_MAX, RESERVED_PREFIX};
use serde_json::{Map, Value};

use crate::html::{escape, page};
use crate::webhook::same;
use crate::{FireError, Inner};

/// The Form node a path belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormRoute {
    pub workflow: String,
    pub node: String,
}

pub fn url(port: u16, path: &str) -> String {
    format!("http://127.0.0.1:{port}/forms/{path}")
}

/// The page's own field for the access code.
pub(crate) const CODE_FIELD: &str = "_mc_code";
/// The honeypot: hidden from people, so only a bot fills it in.
pub(crate) const HONEYPOT_FIELD: &str = "_mc_website";

const _: () = assert!(CODE_FIELD.len() > RESERVED_PREFIX.len());

/// A Form node's settings, as the served page reads them.
pub(crate) struct FormConfig<'a> {
    config: &'a Value,
    pub fields: Vec<FormField>,
    /// "Respond with the result": wait for the run and show its Display
    /// outputs.
    pub with_result: bool,
    pub access_code: String,
    /// Submissions a minute; 0 for no limit.
    pub per_minute: u32,
}

impl<'a> FormConfig<'a> {
    pub(crate) fn new(config: &'a Value) -> Self {
        Self {
            config,
            fields: form::fields(config),
            with_result: config["respond"].as_str() == Some("with the result"),
            access_code: config["accessCode"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string(),
            per_minute: config["maxPerMinute"]
                .as_f64()
                .filter(|n| *n > 0.0)
                .map_or(0, |n| n.min(f64::from(u32::MAX)) as u32),
        }
    }

    fn text(&self, key: &str, default: &'a str) -> &'a str {
        self.config[key]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(default)
    }

    pub(crate) fn title(&self) -> &'a str {
        self.text("title", "Form")
    }

    pub(crate) fn thanks(&self) -> &'a str {
        self.text("thanks", "Thanks — your answers were sent.")
    }

    pub(crate) fn contact(&self) -> &'a str {
        self.config["contact"].as_str().unwrap_or("").trim()
    }
}

/// Submissions each form took in the last minute, to hold it to its
/// per-minute limit.
#[derive(Default)]
pub(crate) struct Limits(Mutex<HashMap<String, VecDeque<Instant>>>);

impl Limits {
    /// Counts a submission to `key` and says whether it is within `max` a
    /// minute (always, when `max` is 0).
    pub(crate) fn allow(&self, key: &str, max: u32) -> bool {
        if max == 0 {
            return true;
        }
        let now = Instant::now();
        let mut all = self.0.lock().expect("form limits");
        all.retain(|_, q| {
            q.back()
                .is_some_and(|t| now.duration_since(*t) < Duration::from_secs(60))
        });
        let q = all.entry(key.to_string()).or_default();
        while q
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            q.pop_front();
        }
        if q.len() >= max as usize {
            return false;
        }
        q.push_back(now);
        true
    }
}

pub(crate) fn closed() -> Response {
    (
        StatusCode::NOT_FOUND,
        page(
            "Form not found",
            "<h1>This form isn't open</h1><p class=muted>Its workflow's triggers are off, or the link is wrong.</p>",
        ),
    )
        .into_response()
}

/// A page with a heading and a line under it.
pub(crate) fn notice(status: StatusCode, heading: &str, text: &str) -> Response {
    (
        status,
        page(
            heading,
            &format!(
                "<h1>{}</h1><p class=muted>{}</p>",
                escape(heading),
                escape(text)
            ),
        ),
    )
        .into_response()
}

/// `notice` with a `Retry-After` of `after`.
pub(crate) fn retry_later(
    status: StatusCode,
    heading: &str,
    text: &str,
    after: Duration,
) -> Response {
    let mut r = notice(status, heading, text);
    if let Ok(v) = HeaderValue::from_str(&after.as_secs().max(1).to_string()) {
        r.headers_mut().insert(header::RETRY_AFTER, v);
    }
    r
}

pub(crate) fn busy() -> Response {
    retry_later(
        StatusCode::TOO_MANY_REQUESTS,
        "Busy",
        "Too many answers are being handled right now. Try again in a moment; your answers weren't sent.",
        Duration::from_secs(10),
    )
}

/// A form body: URL-encoded (a key sent more than once, like a multiple
/// choice's boxes, becomes a list) or JSON.
pub(crate) fn body(headers: &HeaderMap, bytes: &Bytes) -> Map<String, Value> {
    if bytes.is_empty() {
        return Map::new();
    }
    let is_form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|ct| ct.starts_with("application/x-www-form-urlencoded"));
    if is_form
        && let Ok(uri) = format!("/?{}", String::from_utf8_lossy(bytes)).parse::<Uri>()
        && let Ok(axum::extract::Query(list)) =
            axum::extract::Query::<Vec<(String, String)>>::try_from_uri(&uri)
    {
        return gather(list);
    }
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(o)) => o,
        _ => Map::new(),
    }
}

/// Key-value pairs as answers: a key given more than once becomes a list.
fn gather(list: Vec<(String, String)>) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in list {
        match out.get_mut(&k) {
            None => {
                out.insert(k, Value::String(v));
            }
            Some(Value::Array(a)) => a.push(Value::String(v)),
            Some(first) => *first = Value::Array(vec![first.take(), Value::String(v)]),
        }
    }
    out
}

/// What a `POST` to a form comes to.
pub(crate) enum Submitted {
    /// The typed answers, ready to start a run.
    Answers(Map<String, Value>),
    /// The page to answer with instead (what's wrong, too many, or the
    /// thank-you page a filled-in honeypot gets).
    Page(Response),
}

/// Checks a submission to the form at `/<path>` (`forms/<path>` or
/// `apps/<slug>`, which also keys its per-minute count): its limit,
/// honeypot, access code and fields.
pub(crate) fn submit(
    cfg: &FormConfig,
    path: &str,
    limits: &Limits,
    given: &Map<String, Value>,
) -> Submitted {
    if !limits.allow(path, cfg.per_minute) {
        return Submitted::Page(retry_later(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many answers",
            "This form has had a lot of answers in the last minute. Try again in a moment; your answers weren't sent.",
            Duration::from_secs(60),
        ));
    }
    let filled = given
        .get(HONEYPOT_FIELD)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if filled {
        return Submitted::Page(thanks_page(cfg, &format!("/{path}")));
    }
    if !cfg.access_code.is_empty() {
        let code = given.get(CODE_FIELD).and_then(Value::as_str).unwrap_or("");
        if !same(code.trim().as_bytes(), cfg.access_code.as_bytes()) {
            let wrong = [(
                CODE_FIELD.to_string(),
                if code.trim().is_empty() {
                    "Enter the access code you were given".to_string()
                } else {
                    "That access code isn't right".to_string()
                },
            )];
            let mut r = form_page(cfg, given, &wrong);
            *r.status_mut() = StatusCode::FORBIDDEN;
            return Submitted::Page(r);
        }
    }
    match form::validate(&cfg.fields, given) {
        Ok(answers) => Submitted::Answers(answers),
        Err(wrong) => {
            let mut r = form_page(cfg, given, &wrong);
            *r.status_mut() = StatusCode::BAD_REQUEST;
            Submitted::Page(r)
        }
    }
}

pub(crate) async fn handle(
    State(hub): State<Weak<Inner>>,
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    body_bytes: Bytes,
) -> Response {
    let Some(hub) = hub.upgrade() else {
        return notice(StatusCode::SERVICE_UNAVAILABLE, "Closed", "Shutting down");
    };
    let path = path.trim_matches('/').to_string();
    let Some(route) = hub.web.form(&path) else {
        return closed();
    };
    let Some(config) = hub.node_config(&route.workflow, &route.node) else {
        return closed();
    };
    let cfg = FormConfig::new(&config);

    if method == Method::GET || method == Method::HEAD {
        return prefilled_page(&cfg, &uri);
    }
    if method != Method::POST {
        return notice(
            StatusCode::METHOD_NOT_ALLOWED,
            "Not allowed",
            "Use the form to submit.",
        );
    }

    let given = body(&headers, &body_bytes);
    let answers = match submit(&cfg, &format!("forms/{path}"), &hub.web.limits, &given) {
        Submitted::Answers(a) => a,
        Submitted::Page(p) => return p,
    };
    let fired = match hub.fire(
        &route.workflow,
        &route.node,
        Value::Object(answers),
        format!("Form /forms/{path}"),
    ) {
        Ok(f) => f,
        Err(FireError::Busy) => return busy(),
        Err(FireError::Disabled) => return closed(),
        Err(FireError::Refused(reason)) => {
            return notice(StatusCode::CONFLICT, "Couldn't send", &reason);
        }
        Err(FireError::Invalid(msg)) => {
            return notice(StatusCode::INTERNAL_SERVER_ERROR, "Couldn't send", &msg);
        }
    };
    let link = format!("/forms/{path}");
    if !cfg.with_result {
        return thanks_page(&cfg, &link);
    }
    let limit = hub.after_run_timeout();
    match tokio::time::timeout(limit, fired.done).await {
        Ok(Ok(record)) => result_page(&cfg, &link, &record),
        _ => follow_up_page(&cfg, &link),
    }
}

/// The form for a `GET`, filled with the values the link gives that pass
/// their rules.
pub(crate) fn prefilled_page(cfg: &FormConfig, uri: &Uri) -> Response {
    prefilled(cfg, prefill_query(uri), &[])
}

/// Guest links use event IDs. Older name/slug links can preselect an event
/// when they identify one linked session and that session can take answers.
pub(crate) fn app_prefilled_page(
    cfg: &FormConfig,
    uri: &Uri,
    event: Option<&crate::admission::AppEventChoices>,
) -> (Response, &'static str, Option<String>) {
    let mut query = prefill_query(uri);
    for f in cfg.fields.iter().filter(|f| f.ty == "select") {
        if event.is_some_and(|e| e.field == f.name) {
            continue;
        }
        if let Some(Value::String(v)) = query.get(&f.name)
            && let Some(o) = choice_named(&f.options, v)
        {
            query.insert(f.name.clone(), Value::String(o.clone()));
        }
    }
    if let Some(event) = event
        && let Some(given) = query.remove(&event.field)
    {
        let selected = given
            .as_str()
            .and_then(|given| event.resolve(given, true))
            .filter(|id| {
                cfg.fields
                    .iter()
                    .any(|f| f.name == event.field && f.options.iter().any(|option| option == id))
            });
        if let Some(id) = selected {
            query.insert(event.field.clone(), Value::String(id.to_owned()));
            return (prefilled(cfg, query, &[]), "open", Some(id.to_owned()));
        } else {
            let warning = (
                event.field.clone(),
                "This link couldn't select an available event. Choose an event below.".into(),
            );
            return (prefilled(cfg, query, &[warning]), "event-unavailable", None);
        }
    }
    (prefilled(cfg, query, &[]), "open", None)
}

/// `Gala Night!` → `gala-night`.
pub(crate) fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if c.is_alphanumeric() || c == '_' {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// The choice of `options` that `given` names: itself, ignoring case, or
/// by its slug.
fn choice_named<'a>(options: &'a [String], given: &str) -> Option<&'a String> {
    let given = given.trim();
    options
        .iter()
        .find(|o| o.as_str() == given)
        .or_else(|| options.iter().find(|o| o.eq_ignore_ascii_case(given)))
        .or_else(|| {
            let wanted = slug(given);
            options
                .iter()
                .find(|o| !wanted.is_empty() && slug(o) == wanted)
        })
}

fn prefill_query(uri: &Uri) -> Map<String, Value> {
    // A key repeated in the link (`?days=Mon&days=Tue`) ticks each choice.
    axum::extract::Query::<Vec<(String, String)>>::try_from_uri(uri)
        .map(|q| gather(q.0))
        .unwrap_or_default()
}

fn prefilled(
    cfg: &FormConfig,
    mut query: Map<String, Value>,
    warnings: &[(String, String)],
) -> Response {
    // The access code never comes from a link.
    query.remove(CODE_FIELD);
    let mut start = form::prefill(&cfg.fields, &query);
    // Hidden fields carry the link's value as typed, else their test
    // value; prefill dropped neither unless it was empty.
    for f in cfg.fields.iter().filter(|f| f.ty == "hidden") {
        if !start.contains_key(&f.name) && !f.value.is_null() {
            start.insert(f.name.clone(), f.value.clone());
        }
    }
    form_page(cfg, &start, warnings)
}

/// The "Send another response" line, back to `link` (`/forms/<path>` or
/// `/apps/<slug>`).
fn another(link: &str) -> String {
    format!(
        r#"<p class=muted><a href="{}">Send another response</a></p>"#,
        escape(link)
    )
}

/// The thank-you page, for a form at `link`.
pub(crate) fn thanks_page(cfg: &FormConfig, link: &str) -> Response {
    message_page(cfg.thanks(), link)
}

/// A thank-you page with its own `message` (a mini app's, with its
/// confirmation number filled in).
pub(crate) fn message_page(message: &str, link: &str) -> Response {
    page(
        "Sent",
        &format!("<h1>{}</h1>{}", escape(message), another(link)),
    )
}

/// "With the result", when the run is still going at the time limit: it
/// carries on, and the person is told someone will follow up.
pub(crate) fn follow_up_page(cfg: &FormConfig, link: &str) -> Response {
    page(
        "Sent",
        &format!(
            "<h1>{}</h1><p>We'll follow up.</p>{}",
            escape(cfg.thanks()),
            another(link)
        ),
    )
}

fn contact_html(contact: &str) -> String {
    let escaped = escape(contact);
    if !contact.chars().any(char::is_whitespace)
        && (contact.starts_with("https://") || contact.starts_with("http://"))
    {
        return format!(r#"<a href="{escaped}" rel="noreferrer">{escaped}</a>"#);
    }
    if !contact.chars().any(char::is_whitespace)
        && let Some((user, domain)) = contact.split_once('@')
        && !user.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
    {
        return format!(r#"<a href="mailto:{escaped}">{escaped}</a>"#);
    }
    escaped
}

/// "With the result": what the run's Display nodes showed, as text and
/// tables, never as HTML. A run that didn't succeed shows a generic line
/// and its id, not its error, which can carry internal details.
pub(crate) fn result_page(cfg: &FormConfig, link: &str, record: &RunRecord) -> Response {
    if record.status != RunStatus::Succeeded {
        let contact_guidance = if cfg.contact().is_empty() {
            "Contact the organizer and share this reference so they can check what happened."
                .to_string()
        } else {
            format!(
                "Contact {} and share this reference so they can check what happened.",
                contact_html(cfg.contact())
            )
        };
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            page(
                "Something went wrong",
                &format!(
                    "<h1>Something went wrong; your answers were received</h1>\
                     <p>The workflow could not finish, so no result or booking was confirmed.</p>\
                     <p class=muted>Reference: run <code>{}</code></p>\
                     <p>{contact_guidance}</p>\
                     <p class=muted>Please do not submit the form again unless the organizer asks you to — your first answers have already been received.</p>",
                    escape(&record.id),
                ),
            ),
        )
            .into_response();
    }
    let shown = flow_runtime::shown(record);
    if shown.is_empty() {
        return thanks_page(cfg, link);
    }
    let mut body = format!("<h1>{}</h1>", escape(cfg.title()));
    for s in &shown {
        body += r#"<section class="result">"#;
        let title = text_of(&s.title);
        if !title.trim().is_empty() {
            body += &format!("<h2>{}</h2>", escape(&title));
        }
        body += &match (s.format.as_str(), &s.value) {
            ("table", Value::Array(rows)) => table(rows),
            (_, v @ (Value::Object(_) | Value::Array(_))) => format!(
                "<pre>{}</pre>",
                escape(&serde_json::to_string_pretty(v).unwrap_or_default())
            ),
            (_, v) => format!(r#"<div class="out">{}</div>"#, escape(&text_of(v))),
        };
        body += "</section>";
    }
    body += &another(link);
    page(cfg.title(), &body)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Rows as an HTML table, one column per key in the order first seen.
fn table(rows: &[Value]) -> String {
    let mut columns: Vec<String> = Vec::new();
    for r in rows {
        if let Value::Object(o) = r {
            for k in o.keys() {
                if !columns.contains(k) {
                    columns.push(k.clone());
                }
            }
        }
    }
    if columns.is_empty() {
        columns.push("value".into());
    }
    let mut html = String::from("<table><thead><tr>");
    for c in &columns {
        html += &format!("<th>{}</th>", escape(c));
    }
    html += "</tr></thead><tbody>";
    for r in rows {
        html += "<tr>";
        for c in &columns {
            let cell = match r {
                Value::Object(o) => o.get(c).map(text_of).unwrap_or_default(),
                other if c == "value" => text_of(other),
                _ => String::new(),
            };
            html += &format!("<td>{}</td>", escape(&cell));
        }
        html += "</tr>";
    }
    html + "</tbody></table>"
}

/// The form, filled with `given` and marked with what's `wrong`.
pub(crate) fn form_page(
    cfg: &FormConfig,
    given: &Map<String, Value>,
    wrong: &[(String, String)],
) -> Response {
    let title = cfg.title();
    let mut body = format!("<h1>{}</h1>", escape(title));
    let description = cfg.text("description", "");
    if !description.is_empty() {
        body += &format!(
            "<p class=muted>{}</p>",
            escape(description).replace('\n', "<br>")
        );
    }
    body += r#"<form method="post">"#;
    if !cfg.access_code.is_empty() {
        let code = FormField {
            name: CODE_FIELD.into(),
            label: "Access code".into(),
            ty: "text".into(),
            required: true,
            nonnegative_integer: false,
            options: Vec::new(),
            option_labels: Vec::new(),
            placeholder: String::new(),
            help: "The code you were given with this link.".into(),
            value: Value::Null,
        };
        let error = wrong
            .iter()
            .find(|(n, _)| n == CODE_FIELD)
            .map(|(_, e)| e.as_str());
        // The code typed is never sent back in the page.
        body += &field_html(usize::MAX, &code, None, error);
    }
    body += &fields_html(&cfg.fields, given, wrong);
    body += &format!(
        r#"<div class="hp" aria-hidden="true"><label>Leave this empty <input name="{HONEYPOT_FIELD}" tabindex="-1" autocomplete="off"></label></div><button type="submit">{}</button></form>"#,
        escape(cfg.text("submitLabel", "Submit"))
    );
    page(title, &body)
}

/// Each field's control, with `given` filled in and `wrong`'s errors, and
/// a line at the top when anything is wrong. No `<form>` around it.
pub(crate) fn fields_html(
    fields: &[FormField],
    given: &Map<String, Value>,
    wrong: &[(String, String)],
) -> String {
    let mut html = String::new();
    if !wrong.is_empty() {
        html += r#"<p class="error" role="alert" style="color:var(--danger)">Some answers need another look.</p>"#;
    }
    // What's wrong with the form as a whole (a mini app's event that is
    // full), not with one field.
    for (name, e) in wrong {
        if name != CODE_FIELD && !fields.iter().any(|f| &f.name == name) {
            html += &format!(
                r#"<p class="error" style="color:var(--danger)">{}</p>"#,
                escape(e)
            );
        }
    }
    for (i, f) in fields.iter().enumerate() {
        let error = wrong
            .iter()
            .find(|(n, _)| n == &f.name)
            .map(|(_, e)| e.as_str());
        html += &field_html(i, f, given.get(&f.name), error);
    }
    if fields.is_empty() {
        html += "<p class=muted>This form has no fields yet.</p>";
    }
    html
}

fn field_html(i: usize, f: &FormField, given: Option<&Value>, error: Option<&str>) -> String {
    let id = if i == usize::MAX {
        "code".to_string()
    } else {
        format!("f{i}")
    };
    let name = escape(&f.name);
    let value = match given {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    };
    let value = escape(&value);
    if f.ty == "hidden" {
        return format!(r#"<input type="hidden" name="{name}" value="{value}">"#);
    }
    let required = if f.required { " required" } else { "" };
    let star = if f.required {
        r#"<span class="req" aria-hidden="true">*</span>"#
    } else {
        ""
    };
    let placeholder = if f.placeholder.is_empty() {
        String::new()
    } else {
        format!(r#" placeholder="{}""#, escape(&f.placeholder))
    };
    let invalid = if error.is_some() {
        r#" aria-invalid="true""#
    } else {
        ""
    };
    let label = escape(&f.label);
    let cls = if error.is_some() { " invalid" } else { "" };

    let control = match f.ty.as_str() {
        "checkbox" => {
            let on = given.is_some_and(flow_nodes::template::truthy);
            return format!(
                r#"<div class="field{cls}"><label class="check"><input type="checkbox" id="{id}" name="{name}" value="on"{checked}{required}{invalid}>{label}{star}</label>{help}{err}</div>"#,
                checked = if on { " checked" } else { "" },
                help = help(f),
                err = err(error),
            );
        }
        "multiple" | "rating" => {
            let picked: Vec<String> = match given {
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                    .collect(),
                Some(Value::String(s)) => vec![s.clone()],
                Some(Value::Number(n)) => vec![n.to_string()],
                _ => Vec::new(),
            };
            let (input_type, choices): (&str, Vec<String>) = if f.ty == "rating" {
                ("radio", (1..=RATING_MAX).map(|n| n.to_string()).collect())
            } else {
                ("checkbox", f.options.clone())
            };
            let mut s = format!(
                r#"<fieldset class="field{cls}"{invalid}><legend>{label}{star}</legend><div class="choices{row}">"#,
                row = if f.ty == "rating" { " row" } else { "" },
            );
            for (j, o) in choices.iter().enumerate() {
                let on = if picked.iter().any(|p| p == o) {
                    " checked"
                } else {
                    ""
                };
                let o = escape(o);
                // A rating needs one picked; a multiple choice's "required"
                // is checked on submit (browsers can't require one box of many).
                let req = if f.ty == "rating" { required } else { "" };
                s += &format!(
                    r#"<label class="check"><input type="{input_type}" id="{id}-{j}" name="{name}" value="{o}"{on}{req}>{o}</label>"#
                );
            }
            s.push_str(&format!("</div>{}{}</fieldset>", help(f), err(error)));
            return s;
        }
        "long_text" => format!(
            r#"<textarea id="{id}" name="{name}" rows="4"{placeholder}{required}{invalid}>{value}</textarea>"#
        ),
        "select" => {
            let mut s = format!(
                r#"<select id="{id}" name="{name}"{required}{invalid}><option value="">Choose…</option>"#
            );
            for (j, o) in f.options.iter().enumerate() {
                let shown = escape(f.option_labels.get(j).unwrap_or(o));
                let o = escape(o);
                let sel = if o == value { " selected" } else { "" };
                s += &format!(r#"<option value="{o}"{sel}>{shown}</option>"#);
            }
            s + "</select>"
        }
        ty => {
            let (input_type, extra) = match ty {
                "email" => ("email", ""),
                "phone" => ("tel", r#" autocomplete="tel""#),
                "date" => ("date", ""),
                "url" => ("url", ""),
                "number" => ("text", r#" inputmode="decimal""#),
                _ if f.name == CODE_FIELD => ("password", r#" autocomplete="off""#),
                _ => ("text", ""),
            };
            format!(
                r#"<input type="{input_type}" id="{id}" name="{name}" value="{value}"{extra}{placeholder}{required}{invalid}>"#
            )
        }
    };
    format!(
        r#"<div class="field{cls}"><label for="{id}">{label}{star}</label>{control}{help}{err}</div>"#,
        help = help(f),
        err = err(error),
    )
}

fn help(f: &FormField) -> String {
    if f.help.is_empty() {
        String::new()
    } else {
        format!(r#"<p class="help muted">{}</p>"#, escape(&f.help))
    }
}

fn err(error: Option<&str>) -> String {
    error.map_or(String::new(), |e| {
        format!(r#"<p class="error">{}</p>"#, escape(e))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeated_keys_become_lists() {
        let mut h = HeaderMap::new();
        h.insert(
            header::CONTENT_TYPE,
            "application/x-www-form-urlencoded".parse().unwrap(),
        );
        let b = body(&h, &Bytes::from_static(b"d=Mon&d=Tue&d=Wed&n=Ada+L"));
        assert_eq!(
            Value::Object(b),
            json!({ "d": ["Mon", "Tue", "Wed"], "n": "Ada L" })
        );
    }

    #[test]
    fn limits_count_per_form_and_minute() {
        let l = Limits::default();
        assert!(l.allow("a", 2));
        assert!(l.allow("a", 2));
        assert!(!l.allow("a", 2));
        assert!(l.allow("b", 2), "each form has its own count");
        assert!((0..100).all(|_| l.allow("c", 0)), "0 is no limit");
    }

    #[test]
    fn choices_in_a_mini_app_link_match_by_slug_or_case() {
        let options = vec!["Gala Night".to_string(), "Workshop".to_string()];
        assert_eq!(slug("Gala Night!"), "gala-night");
        assert_eq!(choice_named(&options, "gala-night").unwrap(), "Gala Night");
        assert_eq!(choice_named(&options, "WORKSHOP").unwrap(), "Workshop");
        assert_eq!(choice_named(&options, "Gala Night").unwrap(), "Gala Night");
        assert!(choice_named(&options, "gala").is_none());
        assert!(choice_named(&options, "").is_none());
    }

    #[test]
    fn tables_escape_every_cell() {
        let html = table(&[json!({ "a": "<b>", "b": 1 }), json!({ "c": true })]);
        assert_eq!(
            html,
            "<table><thead><tr><th>a</th><th>b</th><th>c</th></tr></thead><tbody><tr><td>&lt;b&gt;</td><td>1</td><td></td></tr><tr><td></td><td></td><td>true</td></tr></tbody></table>"
        );
    }

    #[tokio::test]
    async fn failed_result_page_omits_confirmation_and_resubmit_and_shows_contact_safely() {
        use axum::body::to_bytes;
        use std::collections::BTreeMap;

        let failed = RunRecord {
            id: "run_fail_42".into(),
            workflow_id: "wf-1".into(),
            started_at: 1,
            duration_ms: 2,
            status: RunStatus::Failed,
            error: Some("SQLITE_BUSY /Users/alice/secret.db".into()),
            input: Value::Null,
            from_node: None,
            trigger: None,
            workflow: Default::default(),
            nodes: BTreeMap::new(),
            waits: Vec::new(),
        };

        let raw_cfg = json!({ "title": "Workshop", "respond": "with the result" });
        let cfg = FormConfig::new(&raw_cfg);
        let resp = result_page(&cfg, "workshop", &failed);
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = String::from_utf8(
            to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(
            body.contains("no result or booking was confirmed"),
            "{body}"
        );
        assert!(body.contains("run_fail_42"), "{body}");
        assert!(body.contains("Contact the organizer"), "{body}");
        assert!(body.contains("do not submit the form again"), "{body}");
        assert!(!body.contains("Send another response"), "{body}");
        assert!(!body.contains("SQLITE_BUSY"), "{body}");
        assert!(!body.contains("/Users/alice/secret.db"), "{body}");

        let email_cfg = json!({
            "respond": "with the result",
            "contact": "events@example.org",
        });
        let email_body = String::from_utf8(
            to_bytes(
                result_page(&FormConfig::new(&email_cfg), "workshop", &failed).into_body(),
                usize::MAX,
            )
            .await
            .unwrap()
            .to_vec(),
        )
        .unwrap();
        assert!(
            email_body.contains(r#"<a href="mailto:events@example.org">events@example.org</a>"#),
            "{email_body}"
        );

        let unsafe_cfg = json!({
            "respond": "with the result",
            "contact": "<script>alert(1)</script>",
        });
        let safe_body = String::from_utf8(
            to_bytes(
                result_page(&FormConfig::new(&unsafe_cfg), "workshop", &failed).into_body(),
                usize::MAX,
            )
            .await
            .unwrap()
            .to_vec(),
        )
        .unwrap();
        assert!(
            safe_body.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "{safe_body}"
        );
        assert!(
            !safe_body.contains("<script>alert(1)</script>"),
            "{safe_body}"
        );
    }
}
