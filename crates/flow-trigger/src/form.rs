//! Form triggers on the webhook server: `GET /forms/<path>` shows the
//! form a Form node designs, and `POST` checks the answers and, when they
//! pass, starts a run with them as its input. A form that doesn't pass
//! comes back with what's wrong next to each field and the answers kept.

use std::sync::Weak;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use flow_nodes::nodes::form::{self, FormField};
use serde_json::{Map, Value};

use crate::html::{escape, page};
use crate::webhook::parse_body;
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

fn closed() -> Response {
    (
        StatusCode::NOT_FOUND,
        page(
            "Form not found",
            "<h1>This form isn't open</h1><p class=muted>Its workflow's triggers are off, or the link is wrong.</p>",
        ),
    )
        .into_response()
}

pub(crate) async fn handle(
    State(hub): State<Weak<Inner>>,
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(hub) = hub.upgrade() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("Closed", "<h1>Shutting down</h1>"),
        )
            .into_response();
    };
    let path = path.trim_matches('/').to_string();
    let Some(route) = hub.web.form(&path) else {
        return closed();
    };
    let Some(config) = hub.node_config(&route.workflow, &route.node) else {
        return closed();
    };
    let fields = form::fields(&config);

    if method == Method::GET || method == Method::HEAD {
        return page_for(&config, &fields, &Map::new(), &[]);
    }
    if method != Method::POST {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            page("Not allowed", "<h1>Use the form to submit</h1>"),
        )
            .into_response();
    }

    let given = match parse_body(&headers, &body) {
        Value::Object(o) => o,
        _ => Map::new(),
    };
    let answers = match form::validate(&fields, &given) {
        Ok(a) => a,
        Err(wrong) => {
            let mut r = page_for(&config, &fields, &given, &wrong);
            *r.status_mut() = StatusCode::BAD_REQUEST;
            return r;
        }
    };
    let failed = |status: StatusCode, heading: &str, text: &str| {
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
    };
    match hub.fire(
        &route.workflow,
        &route.node,
        Value::Object(answers),
        format!("Form /forms/{path}"),
    ) {
        Ok(_) => {
            let thanks = text(&config, "thanks", "Thanks — your answers were sent.");
            page(
                "Sent",
                &format!(
                    r#"<h1>{}</h1><p class=muted><a href="/forms/{}">Send another response</a></p>"#,
                    escape(thanks),
                    escape(&path)
                ),
            )
        }
        Err(FireError::Busy) => failed(
            StatusCode::TOO_MANY_REQUESTS,
            "Busy",
            "Too many answers are being handled right now. Try again in a moment; your answers weren't sent.",
        ),
        Err(FireError::Disabled) => closed(),
        Err(FireError::Refused(reason)) => failed(StatusCode::CONFLICT, "Couldn't send", &reason),
        Err(FireError::Invalid(msg)) => {
            failed(StatusCode::INTERNAL_SERVER_ERROR, "Couldn't send", &msg)
        }
    }
}

fn text<'a>(config: &'a Value, key: &str, default: &'a str) -> &'a str {
    config[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default)
}

/// The form, filled with `given` and marked with what's `wrong`.
fn page_for(
    config: &Value,
    fields: &[FormField],
    given: &Map<String, Value>,
    wrong: &[(String, String)],
) -> Response {
    let title = text(config, "title", "Form");
    let mut body = format!("<h1>{}</h1>", escape(title));
    let description = text(config, "description", "");
    if !description.is_empty() {
        body += &format!(
            "<p class=muted>{}</p>",
            escape(description).replace('\n', "<br>")
        );
    }
    if !wrong.is_empty() {
        body += r#"<p class="error" role="alert" style="color:var(--danger)">Some answers need another look.</p>"#;
    }
    body += r#"<form method="post">"#;
    for (i, f) in fields.iter().enumerate() {
        let error = wrong
            .iter()
            .find(|(n, _)| n == &f.name)
            .map(|(_, e)| e.as_str());
        body += &field_html(i, f, given.get(&f.name), error);
    }
    if fields.is_empty() {
        body += "<p class=muted>This form has no fields yet.</p>";
    }
    body += &format!(
        r#"<button type="submit">{}</button></form>"#,
        escape(text(config, "submitLabel", "Submit"))
    );
    page(title, &body)
}

fn field_html(i: usize, f: &FormField, given: Option<&Value>, error: Option<&str>) -> String {
    let id = format!("f{i}");
    let name = escape(&f.name);
    let value = match given {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    };
    let value = escape(&value);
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

    let control = match f.ty.as_str() {
        "checkbox" => {
            let on = given.is_some_and(flow_nodes::template::truthy);
            return format!(
                r#"<div class="field{cls}"><label class="check"><input type="checkbox" id="{id}" name="{name}" value="on"{checked}{required}{invalid}>{label}{star}</label>{help}{err}</div>"#,
                cls = if error.is_some() { " invalid" } else { "" },
                checked = if on { " checked" } else { "" },
                help = help(f),
                err = err(error),
            );
        }
        "long_text" => format!(
            r#"<textarea id="{id}" name="{name}" rows="4"{placeholder}{required}{invalid}>{value}</textarea>"#
        ),
        "select" => {
            let mut s = format!(
                r#"<select id="{id}" name="{name}"{required}{invalid}><option value="">Choose…</option>"#
            );
            for o in &f.options {
                let o = escape(o);
                let sel = if o == value { " selected" } else { "" };
                s += &format!(r#"<option value="{o}"{sel}>{o}</option>"#);
            }
            s + "</select>"
        }
        ty => {
            let (input_type, extra) = match ty {
                "email" => ("email", ""),
                "date" => ("date", ""),
                "number" => ("text", r#" inputmode="decimal""#),
                _ => ("text", ""),
            };
            format!(
                r#"<input type="{input_type}" id="{id}" name="{name}" value="{value}"{extra}{placeholder}{required}{invalid}>"#
            )
        }
    };
    format!(
        r#"<div class="field{cls}"><label for="{id}">{label}{star}</label>{control}{help}{err}</div>"#,
        cls = if error.is_some() { " invalid" } else { "" },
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
