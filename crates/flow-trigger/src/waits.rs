//! What the webhook server does for paused runs: a signed approval link
//! per open approval (`/approve/<run>/<key>?sig=…`, a small page with a
//! button per option), a signed answer link per Wait for answers node
//! (`/answer/<run>/<key>?sig=…`, its fields as a form), and `/wait/<key>`,
//! which resumes the run whose Wait for webhook node waits for that key.
//!
//! The server listens while any wait is open, not only while a workflow
//! has a Webhook trigger, so links and webhook waits work for runs picked
//! up after a restart too.

use std::sync::{Arc, Weak};

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use flow_core::run::{Answer, WaitKind};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::Inner;
use crate::form::{body as form_body, fields_html};
use crate::html::{escape, page};
use crate::webhook::{SECRET_HEADER, pairs, parse_body, problem, same};

/// HMAC-SHA256 of `message` under `key`, as lowercase hex.
fn hmac(key: &[u8], message: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut k = if key.len() > BLOCK {
        Sha256::digest(key).to_vec()
    } else {
        key.to_vec()
    };
    k.resize(BLOCK, 0);
    let pad = |byte: u8| k.iter().map(|b| b ^ byte).collect::<Vec<u8>>();
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    let outer = Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

/// The signature an approval link for `key` in `run_id` carries.
pub(crate) fn signature(secret: &[u8], run_id: &str, key: &str) -> String {
    hmac(secret, format!("approve\n{run_id}\n{key}").as_bytes())
}

/// `text` for a URL path segment.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The signature an answer link (a Wait for answers node's) carries.
/// Signed apart from approval links, so one can't stand in for the other.
pub(crate) fn answer_signature(secret: &[u8], run_id: &str, key: &str) -> String {
    hmac(secret, format!("answer\n{run_id}\n{key}").as_bytes())
}

pub(crate) fn answer_path(secret: &[u8], run_id: &str, key: &str) -> String {
    format!(
        "/answer/{}/{}?sig={}",
        encode(run_id),
        encode(key),
        answer_signature(secret, run_id, key)
    )
}

pub(crate) fn approval_path(secret: &[u8], run_id: &str, key: &str) -> String {
    format!(
        "/approve/{}/{}?sig={}",
        encode(run_id),
        encode(key),
        signature(secret, run_id, key)
    )
}

#[derive(serde::Deserialize)]
pub(crate) struct Signed {
    #[serde(default)]
    sig: String,
}

pub(crate) async fn approve(
    State(hub): State<Weak<Inner>>,
    Path((run_id, key)): Path<(String, String)>,
    Query(Signed { sig }): Query<Signed>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(hub) = hub.upgrade() else {
        return problem(StatusCode::SERVICE_UNAVAILABLE, "Shutting down");
    };
    let expected = signature(&hub.link_secret(), &run_id, &key);
    if !same(sig.as_bytes(), expected.as_bytes()) {
        return not_valid();
    }
    let wait = hub
        .runtime
        .waits()
        .open()
        .into_iter()
        .find(|(r, w)| r == &run_id && w.key == key && w.kind == WaitKind::Approval)
        .map(|(_, w)| w)
        .or_else(|| {
            // Saved before a restart and not picked up yet.
            hub.runtime
                .history_run(&run_id)
                .and_then(|r| r.waits.into_iter().find(|w| w.key == key))
        });
    let Some(wait) = wait else {
        return page(
            "Already answered",
            "<h1>Nothing to answer</h1><p class=muted>This was answered already, timed out, or the run ended.</p>",
        );
    };

    if method == Method::POST {
        let form = parse_body(&headers, &body);
        let text = |k: &str| form[k].as_str().map(str::to_string);
        let answer = Answer {
            choice: text("choice"),
            comment: text("comment").filter(|c| !c.trim().is_empty()),
            via: "link".into(),
            data: Value::Null,
        };
        let choice = answer.choice.clone().unwrap_or_default();
        return match hub.runtime.answer(&run_id, &key, answer, Arc::new(|_| {})) {
            Ok(()) => page(
                "Answered",
                &format!(
                    "<h1>{}</h1><p class=muted>The run carries on. You can close this page.</p>",
                    escape(&choice)
                ),
            ),
            Err(e) => (
                StatusCode::CONFLICT,
                page(
                    "Couldn't answer",
                    &format!("<h1>Couldn't answer</h1><p>{}</p>", escape(&e)),
                ),
            )
                .into_response(),
        };
    }

    let buttons: String = wait
        .options
        .iter()
        .map(|o| {
            format!(
                r#"<button name="choice" value="{0}">{0}</button>"#,
                escape(o)
            )
        })
        .collect();
    page(
        "Approval needed",
        &format!(
            r#"<h1>Approval needed</h1><pre>{}</pre><form method="post"><label class=muted for=c>Comment (optional)</label><textarea id=c name=comment rows=2></textarea>{buttons}</form>"#,
            escape(&wait.message)
        ),
    )
}

fn not_valid() -> Response {
    (
        StatusCode::FORBIDDEN,
        page(
            "Link not valid",
            "<h1>This link isn't valid</h1><p class=muted>Open the run in Minicoder to answer it there.</p>",
        ),
    )
        .into_response()
}

fn already_answered() -> Response {
    (
        StatusCode::CONFLICT,
        page(
            "Already answered",
            "<h1>This was already answered</h1><p class=muted>Or it timed out, or the run ended. Nothing more to do here.</p>",
        ),
    )
        .into_response()
}

/// A Wait for answers node's link: its question and fields as a form. A
/// submission is checked like a Form trigger's; one that passes resumes
/// the run with the typed answers.
pub(crate) async fn answer(
    State(hub): State<Weak<Inner>>,
    Path((run_id, key)): Path<(String, String)>,
    Query(Signed { sig }): Query<Signed>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(hub) = hub.upgrade() else {
        return problem(StatusCode::SERVICE_UNAVAILABLE, "Shutting down");
    };
    let expected = answer_signature(&hub.link_secret(), &run_id, &key);
    if !same(sig.as_bytes(), expected.as_bytes()) {
        return not_valid();
    }
    let open = hub
        .runtime
        .waits()
        .open()
        .into_iter()
        .find(|(r, w)| r == &run_id && w.key == key)
        .map(|(_, w)| w);
    let wait = open.or_else(|| {
        // Saved before a restart and not picked up yet.
        hub.runtime
            .history_run(&run_id)
            .filter(|r| r.status == flow_engine::RunStatus::Waiting)
            .and_then(|r| r.waits.into_iter().find(|w| w.key == key))
    });
    let Some(wait) = wait.filter(|w| w.kind == WaitKind::Form) else {
        return already_answered();
    };
    let fields = flow_nodes::nodes::form::fields(&json!({ "fields": wait.fields }));
    // Asked with a mini app: its name heads the page.
    let title = wait
        .mini_app
        .as_ref()
        .map_or("Your answers, please".to_string(), |a| a.name.clone());
    let show = |given: &Map<String, Value>, wrong: &[(String, String)]| {
        page(
            &title,
            &format!(
                r#"<h1>{}</h1><pre>{}</pre><form method="post">{}<button type="submit">Send</button></form>"#,
                escape(&title),
                escape(&wait.message),
                fields_html(&fields, given, wrong)
            ),
        )
    };
    if method != Method::POST {
        let mut start: Map<String, Value> = fields
            .iter()
            .filter(|f| !f.value.is_null() && f.ty == "hidden")
            .map(|f| (f.name.clone(), f.value.clone()))
            .collect();
        // What the run already knew (Ask with mini app's prefill).
        if let Some(Value::Object(known)) = wait.mini_app.as_ref().map(|a| &a.prefill) {
            start.extend(known.clone());
        }
        return show(&start, &[]);
    }
    let given = form_body(&headers, &body);
    let answers = match flow_nodes::nodes::form::validate(&fields, &given) {
        Ok(a) => a,
        Err(wrong) => {
            let mut r = show(&given, &wrong);
            *r.status_mut() = StatusCode::BAD_REQUEST;
            return r;
        }
    };
    let answer = Answer {
        choice: None,
        comment: None,
        via: "link".into(),
        data: Value::Object(answers),
    };
    match hub.runtime.answer(&run_id, &key, answer, Arc::new(|_| {})) {
        Ok(()) => page(
            "Answered",
            "<h1>Thanks — your answers were sent</h1><p class=muted>The run carries on. You can close this page.</p>",
        ),
        Err(_) => already_answered(),
    }
}

pub(crate) async fn webhook(
    State(hub): State<Weak<Inner>>,
    Path(key): Path<String>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let Some(hub) = hub.upgrade() else {
        return problem(StatusCode::SERVICE_UNAVAILABLE, "Shutting down");
    };
    let key = key.trim_matches('/');
    let Some((run_id, wait_key)) = hub.runtime.waits().by_correlation(key) else {
        return problem(StatusCode::NOT_FOUND, "No run is waiting for this key");
    };
    let mut header_map = Map::new();
    for (name, value) in &headers {
        if name.as_str() == SECRET_HEADER || name == header::AUTHORIZATION {
            continue; // never into run history
        }
        header_map.insert(
            name.as_str().into(),
            Value::String(String::from_utf8_lossy(value.as_bytes()).into_owned()),
        );
    }
    let answer = Answer {
        choice: None,
        comment: None,
        via: "webhook".into(),
        data: json!({
            "method": method.as_str(),
            "path": format!("/wait/{key}"),
            "headers": header_map,
            "query": pairs(&uri).unwrap_or_default(),
            "body": parse_body(&headers, &body),
        }),
    };
    match hub
        .runtime
        .answer(&run_id, &wait_key, answer, Arc::new(|_| {}))
    {
        Ok(()) => (
            StatusCode::OK,
            axum::Json(json!({ "ok": true, "runId": run_id })),
        )
            .into_response(),
        Err(e) => problem(StatusCode::CONFLICT, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_the_rfc_4231_vectors() {
        assert_eq!(
            hmac(&[0x0b; 20], b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hmac(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hmac(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            ),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn links_are_signed_per_run_and_key() {
        let path = approval_path(b"secret", "run 1", "node#2/tool:x");
        assert!(
            path.starts_with("/approve/run%201/node%232%2Ftool%3Ax?sig="),
            "{path}"
        );
        assert_ne!(
            signature(b"secret", "r", "a"),
            signature(b"secret", "r", "b")
        );
        assert_ne!(
            signature(b"secret", "r", "a"),
            signature(b"other", "r", "a")
        );
        assert_ne!(
            signature(b"secret", "r", "a"),
            answer_signature(b"secret", "r", "a"),
            "an approval link can't answer a form wait, or the other way"
        );
        assert!(answer_path(b"s", "r", "k").starts_with("/answer/r/k?sig="));
        assert_eq!(escape("<b>&\""), "&lt;b&gt;&amp;&quot;");
    }
}
