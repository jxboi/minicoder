//! The local webhook server: one axum server on 127.0.0.1 for every
//! enabled workflow, routing `/hooks/<path>` to the Webhook node that owns
//! the path. It also serves paused runs (see `waits.rs`) and Form
//! triggers' pages (see `form.rs`). It runs while at
//! least one route or wait exists.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{RwLock, Weak};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use flow_engine::{RunRecord, RunStatus};
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::{FireError, Inner};

/// The header that carries a webhook's shared secret.
pub const SECRET_HEADER: &str = "x-webhook-secret";
/// How long an "after run" webhook waits before answering anyway.
pub const AFTER_RUN_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const BODY_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Route {
    pub workflow: String,
    pub node: String,
    /// `POST`, `GET`, `PUT` or `ANY`.
    pub method: String,
    pub secret: String,
    pub after_run: bool,
    pub status: u16,
    pub body: String,
    /// Published routines (Phase 5): the request header (lower case) that
    /// carries each delivery's id. When set, the runner requires it and
    /// answers a retry with the same id with its first run. The editor's
    /// webhooks don't use it.
    pub delivery_header: Option<String>,
}

impl Route {
    pub fn from_config(workflow: &str, node: &str, config: &Value) -> Self {
        let text = |k: &str, d: &str| config[k].as_str().unwrap_or(d).to_string();
        Self {
            workflow: workflow.into(),
            node: node.into(),
            method: text("method", "POST").to_uppercase(),
            secret: text("secret", ""),
            after_run: config["respond"].as_str() == Some("after run"),
            status: config["responseStatus"]
                .as_u64()
                .and_then(|s| u16::try_from(s).ok())
                .filter(|s| (200..300).contains(s))
                .unwrap_or(202),
            body: text("responseBody", ""),
            delivery_header: Some(text("deliveryIdHeader", "").trim().to_ascii_lowercase())
                .filter(|h| !h.is_empty()),
        }
    }
}

/// The path a Webhook node is served at, below `/hooks/`: its configured
/// path (a leading `/hooks/` is dropped), else the workflow id's first
/// eight characters.
pub fn route_path(configured: &str, workflow_id: &str) -> String {
    let p = configured.trim().trim_matches('/');
    let p = p.strip_prefix("hooks/").unwrap_or(p);
    let p = if p.is_empty() || p == "hooks" {
        workflow_id.chars().take(8).collect::<String>()
    } else {
        p.to_string()
    };
    p.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_./".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

pub fn url(port: u16, path: &str) -> String {
    format!("http://127.0.0.1:{port}/hooks/{path}")
}

pub(crate) struct Listening {
    pub(crate) port: u16,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Listening {
    /// Stops serving and waits until the port is released: graceful for
    /// up to a second (requests in flight finish), then forced.
    pub(crate) async fn shut(self) {
        self.stop.cancel();
        let mut task = self.task;
        if tokio::time::timeout(Duration::from_secs(1), &mut task)
            .await
            .is_err()
        {
            task.abort();
            let _ = task.await;
        }
    }
}

#[derive(Default)]
pub struct Server {
    routes: RwLock<HashMap<String, Route>>,
    forms: RwLock<HashMap<String, crate::FormRoute>>,
    /// Forms' per-minute submission counts.
    pub(crate) limits: crate::form::Limits,
    listening: tokio::sync::Mutex<Option<Listening>>,
}

impl Server {
    /// Claims `path` for a node. Fails if another node has it.
    pub fn add(&self, path: &str, route: Route) -> Result<(), String> {
        let mut routes = self.routes.write().expect("routes lock");
        if let Some(other) = routes.get(path)
            && (other.workflow != route.workflow || other.node != route.node)
        {
            return Err(format!(
                "/hooks/{path} is already used by another {}",
                if other.workflow == route.workflow {
                    "Webhook node in this workflow"
                } else {
                    "workflow"
                }
            ));
        }
        routes.insert(path.into(), route);
        Ok(())
    }

    /// Claims `path` below `/forms/` for a Form node. Fails if another
    /// node has it.
    pub fn add_form(&self, path: &str, route: crate::FormRoute) -> Result<(), String> {
        let mut forms = self.forms.write().expect("forms lock");
        if let Some(other) = forms.get(path)
            && other != &route
        {
            return Err(format!(
                "/forms/{path} is already used by another {}",
                if other.workflow == route.workflow {
                    "Form node in this workflow"
                } else {
                    "workflow"
                }
            ));
        }
        forms.insert(path.into(), route);
        Ok(())
    }

    pub(crate) fn remove_form(&self, path: &str, workflow: &str, node: &str) {
        let mut forms = self.forms.write().expect("forms lock");
        if forms
            .get(path)
            .is_some_and(|route| route.workflow == workflow && route.node == node)
        {
            forms.remove(path);
        }
    }

    pub(crate) fn form(&self, path: &str) -> Option<crate::FormRoute> {
        self.forms.read().expect("forms lock").get(path).cloned()
    }

    pub fn remove_workflow(&self, workflow: &str) {
        self.routes
            .write()
            .expect("routes lock")
            .retain(|_, r| r.workflow != workflow);
        self.forms
            .write()
            .expect("forms lock")
            .retain(|_, r| r.workflow != workflow);
    }

    pub fn is_empty(&self) -> bool {
        self.routes.read().expect("routes lock").is_empty()
            && self.forms.read().expect("forms lock").is_empty()
    }

    fn route(&self, path: &str) -> Option<Route> {
        self.routes.read().expect("routes lock").get(path).cloned()
    }

    /// Starts listening on `port` (0 picks a free one) unless already
    /// listening there. Returns the port actually bound.
    pub async fn ensure(&self, hub: Weak<Inner>, port: u16) -> Result<u16, String> {
        let mut listening = self.listening.lock().await;
        if let Some(l) = listening.as_ref() {
            if port == 0 || l.port == port {
                return Ok(l.port);
            }
            if let Some(l) = listening.take() {
                l.shut().await;
            }
        }
        let app = Router::new()
            .route("/hooks/{*path}", any(handle))
            .route(
                "/approve/{run}/{key}",
                axum::routing::get(crate::waits::approve).post(crate::waits::approve),
            )
            .route(
                "/answer/{run}/{key}",
                axum::routing::get(crate::waits::answer).post(crate::waits::answer),
            )
            .route("/wait/{*key}", any(crate::waits::webhook))
            .route("/forms/{*path}", any(crate::form::handle))
            .fallback(|| async { problem(StatusCode::NOT_FOUND, "No webhook here") })
            .layer(DefaultBodyLimit::max(BODY_LIMIT))
            .with_state(hub);
        let l = listen(port, app).await?;
        let bound = l.port;
        *listening = Some(l);
        Ok(bound)
    }

    pub async fn port(&self) -> Option<u16> {
        self.listening.lock().await.as_ref().map(|l| l.port)
    }

    pub async fn stop(&self) {
        let taken = self.listening.lock().await.take();
        if let Some(l) = taken {
            l.shut().await;
        }
    }
}

/// Serves `app` on 127.0.0.1:`port` (0 picks a free one) until shut.
pub(crate) async fn listen(port: u16, app: Router) -> Result<Listening, String> {
    listen_at(SocketAddr::from(([127, 0, 0, 1], port)), app).await
}

/// Serves `app` on `addr` (port 0 picks a free one) until shut.
pub(crate) async fn listen_at(addr: SocketAddr, app: Router) -> Result<Listening, String> {
    let port = addr.port();
    let ip = addr.ip();
    let listener = TcpListener::bind(addr).await.map_err(|e| match e.kind() {
        std::io::ErrorKind::AddrInUse => {
            format!("Port {port} is in use by another app; choose another webhook port in Settings")
        }
        _ => format!("Couldn't listen on {ip}:{port}: {e}"),
    })?;
    let bound = listener.local_addr().map_err(|e| e.to_string())?.port();
    let stop = CancellationToken::new();
    let shutdown = stop.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await;
    });
    Ok(Listening {
        port: bound,
        stop,
        task,
    })
}

pub(crate) fn problem(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({ "ok": false, "error": message }))).into_response()
}

/// Equal-time comparison, so the secret can't be guessed byte by byte.
pub(crate) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub(crate) fn parse_body(headers: &HeaderMap, bytes: &Bytes) -> Value {
    if bytes.is_empty() {
        return Value::Null;
    }
    let is_form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("application/x-www-form-urlencoded"));
    if is_form
        && let Some(form) = format!("/?{}", String::from_utf8_lossy(bytes))
            .parse()
            .ok()
            .and_then(|uri| pairs(&uri))
    {
        return Value::Object(form);
    }
    serde_json::from_slice(bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()))
}

/// A URI's query string as an object (later keys win).
pub(crate) fn pairs(uri: &Uri) -> Option<Map<String, Value>> {
    let Query(pairs) = Query::<Vec<(String, String)>>::try_from_uri(uri).ok()?;
    Some(
        pairs
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect(),
    )
}

async fn handle(
    State(hub): State<Weak<Inner>>,
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let Some(hub) = hub.upgrade() else {
        return problem(StatusCode::SERVICE_UNAVAILABLE, "Shutting down");
    };
    let path = path.trim_matches('/').to_string();
    let Some(route) = hub.web.route(&path) else {
        return problem(StatusCode::NOT_FOUND, "No webhook here");
    };
    if let Some(refused) = refusal(&route, &method, &headers) {
        return refused;
    }
    let (event, detail) = event(&path, &method, &headers, &uri, &body, None);

    let fired = match hub.fire(&route.workflow, &route.node, event, detail) {
        Ok(f) => f,
        Err(FireError::Busy) => {
            return problem(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many runs in progress; try again shortly",
            );
        }
        Err(FireError::Disabled) => return problem(StatusCode::NOT_FOUND, "No webhook here"),
        Err(FireError::Refused(reason)) => return problem(StatusCode::CONFLICT, &reason),
        Err(FireError::Invalid(msg)) => {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, &msg);
        }
    };

    if route.after_run {
        return match tokio::time::timeout(AFTER_RUN_TIMEOUT, fired.done).await {
            Ok(Ok(record)) => after_run(&record),
            _ => still_going(&fired.run_id),
        };
    }
    acknowledge(&route, &fired.run_id)
}

/// The answer to a request its route doesn't take (the wrong method, or
/// a missing or wrong secret); `None` if it takes it.
pub(crate) fn refusal(route: &Route, method: &Method, headers: &HeaderMap) -> Option<Response> {
    if route.method != "ANY" && route.method != method.as_str() {
        let mut r = problem(
            StatusCode::METHOD_NOT_ALLOWED,
            &format!("This webhook takes {}", route.method),
        );
        if let Ok(v) = route.method.parse() {
            r.headers_mut().insert(header::ALLOW, v);
        }
        return Some(r);
    }
    if !route.secret.is_empty() {
        let given = headers
            .get(SECRET_HEADER)
            .map(|v| v.as_bytes())
            .unwrap_or_default();
        if !same(given, route.secret.as_bytes()) {
            return Some(problem(
                StatusCode::UNAUTHORIZED,
                "Missing or wrong X-Webhook-Secret",
            ));
        }
    }
    None
}

/// Request headers that authenticate it. A stored event (a published
/// routine's queued delivery) never keeps them.
pub const AUTH_HEADERS: &[&str] = &[
    SECRET_HEADER,
    "authorization",
    "proxy-authorization",
    "cookie",
    "x-api-key",
    "x-auth-token",
    "x-hub-signature",
    "x-hub-signature-256",
];

/// A request as a Webhook trigger's event, with a one-line detail for the
/// history. The secret header never goes in. With `redact` (the route's
/// secret, for an event that is stored before it runs), no authentication
/// header goes in either ([`AUTH_HEADERS`]), nor any header or query value
/// that contains the secret.
pub(crate) fn event(
    path: &str,
    method: &Method,
    headers: &HeaderMap,
    uri: &Uri,
    body: &Bytes,
    redact: Option<&str>,
) -> (Value, String) {
    let leaks =
        |value: &str| redact.is_some_and(|secret| !secret.is_empty() && value.contains(secret));
    let mut header_map = Map::new();
    for (name, value) in headers {
        let skip = match redact {
            Some(_) => AUTH_HEADERS.contains(&name.as_str()),
            None => name.as_str() == SECRET_HEADER, // never into run history
        };
        let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
        if skip || leaks(&value) {
            continue;
        }
        header_map.insert(name.as_str().into(), Value::String(value));
    }
    let mut query = pairs(uri).unwrap_or_default();
    query.retain(|_, v| !v.as_str().is_some_and(leaks));
    let event = flow_nodes::nodes::webhook_event(
        method.as_str(),
        &format!("/hooks/{path}"),
        header_map,
        query,
        parse_body(headers, body),
    );
    (event, format!("{method} /hooks/{path}"))
}

/// The reply once a run is admitted: the route's status and body (with
/// `{{ runId }}` filled in), or `{ ok, runId }`.
pub(crate) fn acknowledge(route: &Route, run_id: &str) -> Response {
    let status = StatusCode::from_u16(route.status).unwrap_or(StatusCode::ACCEPTED);
    if route.body.trim().is_empty() {
        return (status, axum::Json(json!({ "ok": true, "runId": run_id }))).into_response();
    }
    let body = route
        .body
        .replace("{{ runId }}", run_id)
        .replace("{{runId}}", run_id);
    let content_type = if serde_json::from_str::<Value>(&body).is_ok() {
        "application/json"
    } else {
        "text/plain; charset=utf-8"
    };
    (status, [(header::CONTENT_TYPE, content_type)], body).into_response()
}

/// The reply for "after run" when the run didn't end in time.
pub(crate) fn still_going(run_id: &str) -> Response {
    (
        StatusCode::GATEWAY_TIMEOUT,
        axum::Json(json!({ "ok": false, "runId": run_id, "error": "The run is still going" })),
    )
        .into_response()
}

/// The reply for "after run": the run's status and its Display outputs.
pub(crate) fn after_run(record: &RunRecord) -> Response {
    let outputs = flow_runtime::shown(record);
    let ok = record.status == RunStatus::Succeeded;
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    (
        status,
        axum::Json(json!({
            "ok": ok,
            "runId": record.id,
            "status": record.status,
            "error": record.error,
            "outputs": outputs,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_default_to_the_workflow_and_are_cleaned() {
        assert_eq!(route_path("", "3f2a9c01-aaaa"), "3f2a9c01");
        assert_eq!(route_path("/hooks/my-flow/", "x"), "my-flow");
        assert_eq!(route_path("github push", "x"), "github-push");
        assert_eq!(route_path("a/b", "x"), "a/b");
        assert_eq!(url(8787, "a"), "http://127.0.0.1:8787/hooks/a");
    }

    #[test]
    fn bodies_parse_as_json_form_or_text() {
        let mut h = HeaderMap::new();
        assert_eq!(parse_body(&h, &Bytes::from_static(b"")), Value::Null);
        assert_eq!(
            parse_body(&h, &Bytes::from_static(b"{\"a\":1}")),
            json!({ "a": 1 })
        );
        assert_eq!(parse_body(&h, &Bytes::from_static(b"hi")), json!("hi"));
        h.insert(
            header::CONTENT_TYPE,
            "application/x-www-form-urlencoded".parse().unwrap(),
        );
        assert_eq!(
            parse_body(&h, &Bytes::from_static(b"a=1&b=x+y")),
            json!({ "a": "1", "b": "x y" })
        );
    }

    #[test]
    fn secrets_compare_in_full() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"ab"));
    }

    #[test]
    fn routes_read_their_config() {
        let r = Route::from_config(
            "wf",
            "n",
            &json!({ "method": "put", "respond": "after run", "responseStatus": 500 }),
        );
        assert_eq!(r.method, "PUT");
        assert!(r.after_run);
        assert_eq!(r.status, 202, "only 2xx statuses are allowed");
    }
}
