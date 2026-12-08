//! The published runner's webhook server (docs/PUBLISHED-ROUTINES-PLAN.md,
//! Phase 4): durable admission. Each request to `/hooks/<path>` is checked
//! like the editor's webhooks (method, `X-Webhook-Secret`), then handed to
//! an [`Admitter`], which saves it (the event, the pinned revision and a
//! queued run, in one transaction) before the request is answered. Only
//! then does it get its acknowledgement: the run happens later, from the
//! queue, even if the runner stops in between.
//!
//! A full queue answers 429 with `Retry-After`; a paused routine 503 with
//! `Retry-After`. "After run" webhooks wait for the admitted run to end
//! and answer with what it showed, as the editor's do. If it hasn't ended
//! within [`Admitter::after_run_timeout`] (30 s; dispatch is behind, or the runner is
//! stopping), the answer is 202 with its `runId` and `"status": "queued"`:
//! the request is saved and will run, so the caller shouldn't send it
//! again (the editor's webhooks answer 504 there, having saved nothing).
//!
//! The stored event keeps no authentication header ([`AUTH_HEADERS`]) and
//! no header or query value that contains the route's secret.
//!
//! Phase 5: a webhook with a delivery-id header ([`Route::delivery_header`])
//! requires it (400 without it) and deduplicates by it. A retry whose id
//! the routine admitted within the deduplication window gets the original
//! run's answer: the same acknowledgement and `runId` (with
//! `Idempotent-Replayed: true`), or, for "after run", that run's output.
//! It is never queued again, even when the queue is full or the routine is
//! paused.
//!
//! FORMS-PLAN Phase 4: published Form triggers are served here too, at
//! `/forms/<path>`. `GET` shows the published revision's form; a valid
//! `POST` passes the same checks as the editor's (`form.rs`: limit,
//! honeypot, access code, fields) and is then admitted like a webhook
//! delivery and answered with the thank-you page. "Respond with the
//! result" waits for the run only when the routine had nothing queued or
//! going; otherwise it shows the thank-you message, since the run may not
//! start for a while. A full queue gets a 429 page, a paused routine a
//! 503 page that says so.
//!
//! MINI-APPS-PLAN Phase 5: published mini apps are served at
//! `/apps/<slug>`, from the app's current revision, with the same page,
//! limit, honeypot and access code as a form. A valid `POST` is handed to
//! [`Admitter::add_to_app`], which adds the record (source `page`) and
//! admits the runs of every published routine listening to the app. An app
//! whose **Published** switch is off answers 503 before anyone fills it in.
//! With **Local network** on, a second listener on the computer's network
//! address serves `/apps/*` and nothing else ([`AdmissionServer::listen_network`]).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use flow_engine::RunRecord;
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;

use crate::form::{self, FormConfig, Limits, Submitted};
pub use crate::webhook::{AFTER_RUN_TIMEOUT, AUTH_HEADERS, Route};
use crate::webhook::{
    BODY_LIMIT, Listening, acknowledge, after_run, event, listen, listen_at, problem, refusal,
};

/// A checked request, as the event its trigger emits.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    pub workflow_id: String,
    pub node: String,
    /// What the Webhook trigger emits, without authentication.
    pub event: Value,
    /// A one-line description for History (`POST /hooks/<path>`).
    pub detail: String,
    /// The path it was sent to, below `/hooks/`: the webhook's binding.
    pub path: String,
    /// Its id, from the route's delivery-id header, when it has one.
    pub delivery_id: Option<String>,
    /// The trigger's kind: `trigger.webhook` or `trigger.form`.
    pub kind: String,
}

/// A published Form trigger, as its active revision has it.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedForm {
    pub workflow_id: String,
    pub node: String,
    /// The node's config in the published revision (not the draft's).
    pub config: Value,
    /// The routine is paused: the page says so instead of showing the
    /// form, so no one fills it in for nothing.
    pub paused: bool,
}

/// Identifies the app and its registration state on guest GET responses.
pub const APP_ID_HEADER: &str = "x-minicoder-app-id";
pub const APP_STATUS_HEADER: &str = "x-minicoder-app-status";
pub const APP_EVENT_HEADER: &str = "x-minicoder-app-event";

#[derive(Debug, Clone, PartialEq)]
pub struct AppEventChoices {
    pub field: String,
    /// Include unavailable events so an old ambiguous link never selects
    /// a different session just because one of the matches closed.
    pub names_by_id: Vec<(String, String)>,
}

impl AppEventChoices {
    pub(crate) fn resolve(&self, given: &str, allow_slug: bool) -> Option<&str> {
        let given = given.trim();
        if let Some((id, _)) = self.names_by_id.iter().find(|(id, _)| id == given) {
            return Some(id);
        }
        if given.is_empty() {
            return None;
        }
        let slug = form::slug(given);
        let given = given.to_lowercase();
        let mut matches = self.names_by_id.iter().filter(|(_, name)| {
            name.trim().to_lowercase() == given
                || (allow_slug && !slug.is_empty() && form::slug(name) == slug)
        });
        let (id, _) = matches.next()?;
        matches.next().is_none().then_some(id)
    }
}

/// A mini app's page, as the runner serves it at `/apps/<slug>`.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedApp {
    pub app_id: String,
    /// The page as a Form trigger's config: `title`, `description`,
    /// `fields` (an Event field as a Choice of the open events),
    /// `submitLabel`, `thanks`, `respond`, `accessCode`, `maxPerMinute`.
    pub config: Value,
    /// Its **Published** switch is on.
    pub published: bool,
    pub event_choices: Option<AppEventChoices>,
    /// Shown in place of the form when there is no eligible event.
    pub closed: Option<String>,
}

/// What [`Admitter::add_to_app`] did with a page submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppAdded {
    /// The record was saved and its runs admitted. `message` is the
    /// thank-you message with its confirmation number (or "Sorry, … is
    /// full"); `wait` is the run to show for **Respond: with the result**
    /// (exactly one published routine listens).
    Added {
        message: String,
        wait: Option<String>,
    },
    /// The answers passed the fields' rules but not the app's own (its
    /// event is full and refuses, or is unknown): nothing saved.
    Refused(String),
    /// The app isn't published (anymore): nothing saved.
    NotPublished,
    /// Saving failed: nothing saved.
    Failed(String),
}

/// What an [`Admitter`] did with a delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admit {
    /// Saved, with its run queued: it will run, whatever happens next.
    Queued { run_id: String },
    /// A retry: its delivery id was admitted already, as this run.
    Duplicate { run_id: String },
    /// The routine's queue is full: nothing saved. Retry after a while.
    Full { retry_after: Duration },
    /// The routine is paused: nothing saved.
    Paused,
    /// No published routine has this webhook (anymore).
    NotPublished,
    /// Saving failed: nothing saved.
    Failed(String),
}

/// What the server asks of the runner. `route` and `admit` may block (they
/// read and write the database); the server calls them off the async
/// threads.
pub trait Admitter: Send + Sync + 'static {
    /// The published webhook served at `/hooks/<path>`, if any.
    fn route(&self, path: &str) -> Option<Route>;
    /// Saves the delivery and queues its run, durably, before returning
    /// [`Admit::Queued`].
    fn admit(&self, delivery: Delivery) -> Admit;
    /// Resolves with the run's record once it ends (at once if it has).
    fn wait(&self, run_id: &str) -> oneshot::Receiver<RunRecord>;
    /// How long an "after run" request waits for its run.
    fn after_run_timeout(&self) -> Duration {
        AFTER_RUN_TIMEOUT
    }
    /// The published form served at `/forms/<path>`, if any.
    fn form(&self, _path: &str) -> Option<PublishedForm> {
        None
    }
    /// Whether the routine has no run queued or going.
    fn idle(&self, _workflow_id: &str) -> bool {
        false
    }
    /// The mini app served at `/apps/<slug>`, published or not; `None` if
    /// no app has the slug.
    fn app(&self, _slug: &str) -> Option<PublishedApp> {
        None
    }
    /// Adds a page submission's checked answers to the app as a record,
    /// and admits the runs it owes, durably, before returning
    /// [`AppAdded::Added`].
    fn add_to_app(&self, _app_id: &str, _answers: Map<String, Value>) -> AppAdded {
        AppAdded::NotPublished
    }
}

#[derive(Clone)]
struct Served {
    admitter: Arc<dyn Admitter>,
    limits: Arc<Limits>,
}

/// The longest delivery id accepted.
pub const DELIVERY_ID_MAX: usize = 200;

/// The header a replayed (duplicate) delivery's answer carries.
pub const REPLAYED: &str = "idempotent-replayed";

/// How long a paused routine's caller is told to wait.
pub const PAUSED_RETRY_AFTER: Duration = Duration::from_secs(60);

/// The runner's webhook listener. Serves nothing until [`listen`](Self::listen).
pub struct AdmissionServer {
    admitter: Arc<dyn Admitter>,
    limits: Arc<Limits>,
    listening: tokio::sync::Mutex<Option<Listening>>,
    /// The local network listener (`/apps/*` only), and its address.
    network: tokio::sync::Mutex<Option<(IpAddr, Listening)>>,
}

impl AdmissionServer {
    pub fn new(admitter: Arc<dyn Admitter>) -> Self {
        Self {
            admitter,
            limits: Arc::default(),
            listening: tokio::sync::Mutex::new(None),
            network: tokio::sync::Mutex::new(None),
        }
    }

    /// Listens on 127.0.0.1:`port` (0 picks a free one) unless already
    /// listening there. Returns the port actually bound.
    pub async fn listen(&self, port: u16) -> Result<u16, String> {
        let mut listening = self.listening.lock().await;
        if let Some(l) = listening.as_ref() {
            if port == 0 || l.port == port {
                return Ok(l.port);
            }
            if let Some(l) = listening.take() {
                l.shut().await;
            }
        }
        let served = Served {
            admitter: self.admitter.clone(),
            limits: self.limits.clone(),
        };
        let app = Router::new()
            .route("/hooks/{*path}", any(handle))
            .route("/forms/{*path}", any(handle_form))
            .route("/apps/{*slug}", any(handle_app))
            .fallback(|| async { problem(StatusCode::NOT_FOUND, "No webhook here") })
            .layer(DefaultBodyLimit::max(BODY_LIMIT))
            .with_state(served);
        let l = listen(port, app).await?;
        let bound = l.port;
        *listening = Some(l);
        Ok(bound)
    }

    /// Also listens on `ip:port`, the computer's address on the local
    /// network, for `/apps/*` only: every other route (`/hooks`, `/forms`)
    /// answers 404 there. `None` stops it. Moves when the address or port
    /// changes. Returns the address and port it listens on.
    pub async fn listen_network(
        &self,
        at: Option<(IpAddr, u16)>,
    ) -> Result<Option<SocketAddr>, String> {
        let mut network = self.network.lock().await;
        if let (Some((ip, port)), Some((now, l))) = (at, network.as_ref())
            && *now == ip
            && (port == 0 || l.port == port)
        {
            return Ok(Some(SocketAddr::new(ip, l.port)));
        }
        if let Some((_, l)) = network.take() {
            l.shut().await;
        }
        let Some((ip, port)) = at else {
            return Ok(None);
        };
        let served = Served {
            admitter: self.admitter.clone(),
            limits: self.limits.clone(),
        };
        let app = Router::new()
            .route("/apps/{*slug}", any(handle_app))
            .fallback(|| async {
                form::notice(StatusCode::NOT_FOUND, "Not found", "There's nothing here.")
            })
            .layer(DefaultBodyLimit::max(BODY_LIMIT))
            .with_state(served);
        let l = listen_at(SocketAddr::new(ip, port), app).await?;
        let bound = SocketAddr::new(ip, l.port);
        *network = Some((ip, l));
        Ok(Some(bound))
    }

    /// Where the local network listener is, while it listens.
    pub async fn network_addr(&self) -> Option<SocketAddr> {
        self.network
            .lock()
            .await
            .as_ref()
            .map(|(ip, l)| SocketAddr::new(*ip, l.port))
    }

    /// The port it listens on, while it does.
    pub async fn port(&self) -> Option<u16> {
        self.listening.lock().await.as_ref().map(|l| l.port)
    }

    /// Stops listening (requests in flight finish, for up to a second),
    /// on the local network too.
    pub async fn stop(&self) {
        let taken = self.listening.lock().await.take();
        if let Some(l) = taken {
            l.shut().await;
        }
        let _ = self.listen_network(None).await;
    }
}

fn retry_after(status: StatusCode, message: &str, after: Duration) -> Response {
    let mut r = problem(status, message);
    let secs = after.as_secs().max(1);
    if let Ok(v) = HeaderValue::from_str(&secs.to_string()) {
        r.headers_mut().insert(header::RETRY_AFTER, v);
    }
    r
}

async fn handle(
    State(Served { admitter, .. }): State<Served>,
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let path = path.trim_matches('/').to_string();
    let route = {
        let (admitter, path) = (admitter.clone(), path.clone());
        tokio::task::spawn_blocking(move || admitter.route(&path))
            .await
            .ok()
            .flatten()
    };
    let Some(route) = route else {
        return problem(StatusCode::NOT_FOUND, "No webhook here");
    };
    if let Some(refused) = refusal(&route, &method, &headers) {
        return refused;
    }
    let delivery_id = match &route.delivery_header {
        None => None,
        Some(name) => {
            let id = headers
                .get(name.as_str())
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .unwrap_or_default();
            if id.is_empty() {
                return problem(
                    StatusCode::BAD_REQUEST,
                    &format!("Missing the {name} header: this webhook needs each delivery's id"),
                );
            }
            if id.len() > DELIVERY_ID_MAX {
                return problem(
                    StatusCode::BAD_REQUEST,
                    &format!("The {name} header is longer than {DELIVERY_ID_MAX} characters"),
                );
            }
            Some(id.to_string())
        }
    };
    let (event, detail) = event(&path, &method, &headers, &uri, &body, Some(&route.secret));
    let delivery = Delivery {
        workflow_id: route.workflow.clone(),
        node: route.node.clone(),
        event,
        detail,
        path: path.clone(),
        delivery_id,
        kind: flow_nodes::kinds::WEBHOOK.into(),
    };
    let admitted = {
        let admitter = admitter.clone();
        tokio::task::spawn_blocking(move || admitter.admit(delivery))
            .await
            .unwrap_or_else(|e| Admit::Failed(e.to_string()))
    };
    let (run_id, replayed) = match admitted {
        Admit::Queued { run_id } => (run_id, false),
        Admit::Duplicate { run_id } => (run_id, true),
        Admit::Full { retry_after: after } => {
            return retry_after(
                StatusCode::TOO_MANY_REQUESTS,
                "This routine's queue is full; try again shortly",
                after,
            );
        }
        Admit::Paused => {
            return retry_after(
                StatusCode::SERVICE_UNAVAILABLE,
                "This routine is paused",
                PAUSED_RETRY_AFTER,
            );
        }
        Admit::NotPublished => return problem(StatusCode::NOT_FOUND, "No webhook here"),
        Admit::Failed(e) => {
            return retry_after(
                StatusCode::SERVICE_UNAVAILABLE,
                &format!("Couldn't save the request: {e}"),
                Duration::from_secs(5),
            );
        }
    };
    let mut answer = answer(admitter.as_ref(), &route, &run_id, replayed).await;
    if replayed {
        answer
            .headers_mut()
            .insert(REPLAYED, HeaderValue::from_static("true"));
    }
    answer
}

async fn handle_form(
    State(Served { admitter, limits }): State<Served>,
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let path = path.trim_matches('/').to_string();
    let published = {
        let (admitter, path) = (admitter.clone(), path.clone());
        tokio::task::spawn_blocking(move || admitter.form(&path))
            .await
            .ok()
            .flatten()
    };
    let Some(published) = published else {
        return form::closed();
    };
    let cfg = FormConfig::new(&published.config);
    if published.paused {
        return paused_page(method == Method::POST);
    }
    if method == Method::GET || method == Method::HEAD {
        return form::prefilled_page(&cfg, &uri);
    }
    if method != Method::POST {
        return form::notice(
            StatusCode::METHOD_NOT_ALLOWED,
            "Not allowed",
            "Use the form to submit.",
        );
    }
    let given = form::body(&headers, &body);
    let answers = match form::submit(&cfg, &format!("forms/{path}"), &limits, &given) {
        Submitted::Answers(a) => a,
        Submitted::Page(p) => return p,
    };
    // Waiting for the result makes sense only when the run starts now.
    let wait_for_it = cfg.with_result && {
        let (admitter, wf) = (admitter.clone(), published.workflow_id.clone());
        tokio::task::spawn_blocking(move || admitter.idle(&wf))
            .await
            .unwrap_or(false)
    };
    let delivery = Delivery {
        workflow_id: published.workflow_id.clone(),
        node: published.node.clone(),
        event: Value::Object(answers),
        detail: format!("Form /forms/{path}"),
        path: format!("forms/{path}"),
        delivery_id: None,
        kind: flow_nodes::kinds::FORM.into(),
    };
    let admitted = {
        let admitter = admitter.clone();
        tokio::task::spawn_blocking(move || admitter.admit(delivery))
            .await
            .unwrap_or_else(|e| Admit::Failed(e.to_string()))
    };
    match admitted {
        Admit::Queued { run_id } | Admit::Duplicate { run_id } => {
            let link = format!("/forms/{path}");
            if !wait_for_it {
                return form::thanks_page(&cfg, &link);
            }
            let done = admitter.wait(&run_id);
            match tokio::time::timeout(admitter.after_run_timeout(), done).await {
                Ok(Ok(record)) => form::result_page(&cfg, &link, &record),
                _ => form::follow_up_page(&cfg, &link),
            }
        }
        Admit::Full { retry_after: after } => form::retry_later(
            StatusCode::TOO_MANY_REQUESTS,
            "Busy",
            "This form has more answers waiting than it can take right now. Try again in a moment; your answers weren't sent.",
            after,
        ),
        Admit::Paused => paused_page(true),
        Admit::NotPublished => form::closed(),
        Admit::Failed(_) => form::retry_later(
            StatusCode::SERVICE_UNAVAILABLE,
            "Couldn't save your answers",
            "Something went wrong on our side. Try again in a moment; your answers weren't sent.",
            Duration::from_secs(5),
        ),
    }
}

/// `/apps/<slug>`: a mini app's page (MINI-APPS-PLAN Phase 5).
async fn handle_app(
    State(Served { admitter, limits }): State<Served>,
    Path(slug): Path<String>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let slug = slug.trim_matches('/').to_string();
    let app = {
        let (admitter, slug) = (admitter.clone(), slug.clone());
        tokio::task::spawn_blocking(move || admitter.app(&slug))
            .await
            .ok()
            .flatten()
    };
    let Some(app) = app else {
        return form::notice(
            StatusCode::NOT_FOUND,
            "Page not found",
            "There's no page at this link. Check it with whoever gave it to you.",
        );
    };
    let cfg = FormConfig::new(&app.config);
    let link = format!("/apps/{slug}");
    if method == Method::GET || method == Method::HEAD {
        let (mut response, state, event_id) = if !app.published {
            (not_taking_answers(false), "unpublished", None)
        } else if let Some(closed) = &app.closed {
            (
                form::notice(StatusCode::OK, cfg.title(), closed),
                "closed",
                None,
            )
        } else {
            form::app_prefilled_page(&cfg, &uri, app.event_choices.as_ref())
        };
        if let Ok(id) = HeaderValue::from_str(&app.app_id) {
            response.headers_mut().insert(APP_ID_HEADER, id);
        }
        response
            .headers_mut()
            .insert(APP_STATUS_HEADER, HeaderValue::from_static(state));
        if let Some(event_id) = event_id
            && let Ok(event) = HeaderValue::from_str(&event_id)
        {
            response.headers_mut().insert(APP_EVENT_HEADER, event);
        }
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    }
    if !app.published {
        return not_taking_answers(method == Method::POST);
    }
    if let Some(closed) = &app.closed {
        return form::notice(StatusCode::OK, cfg.title(), closed);
    }
    if method != Method::POST {
        return form::notice(
            StatusCode::METHOD_NOT_ALLOWED,
            "Not allowed",
            "Use the form to submit.",
        );
    }
    let mut given = form::body(&headers, &body);
    if let Some(choices) = &app.event_choices
        && let Some(Value::String(answer)) = given.get_mut(&choices.field)
        && let Some(id) = choices.resolve(answer, false)
    {
        *answer = id.to_owned();
    }
    let answers = match form::submit(&cfg, &format!("apps/{slug}"), &limits, &given) {
        Submitted::Answers(a) => a,
        Submitted::Page(p) => return p,
    };
    let added = {
        let (admitter, id) = (admitter.clone(), app.app_id.clone());
        tokio::task::spawn_blocking(move || admitter.add_to_app(&id, answers))
            .await
            .unwrap_or_else(|e| AppAdded::Failed(e.to_string()))
    };
    match added {
        AppAdded::Added { message, wait } => {
            let Some(run_id) = wait.filter(|_| cfg.with_result) else {
                return form::message_page(&message, &link);
            };
            let done = admitter.wait(&run_id);
            match tokio::time::timeout(admitter.after_run_timeout(), done).await {
                Ok(Ok(record)) => form::result_page(&cfg, &link, &record),
                _ => form::follow_up_page(&cfg, &link),
            }
        }
        AppAdded::Refused(why) => {
            let mut r = form::form_page(&cfg, &given, &[(String::new(), why)]);
            *r.status_mut() = StatusCode::CONFLICT;
            r
        }
        AppAdded::NotPublished => not_taking_answers(true),
        AppAdded::Failed(_) => form::retry_later(
            StatusCode::SERVICE_UNAVAILABLE,
            "Couldn't save your answers",
            "Something went wrong on our side. Try again in a moment; your answers weren't sent.",
            Duration::from_secs(5),
        ),
    }
}

/// A mini app whose **Published** switch is off (503).
fn not_taking_answers(sent: bool) -> Response {
    form::retry_later(
        StatusCode::SERVICE_UNAVAILABLE,
        "This form isn't taking answers",
        if sent {
            "It isn't open right now. Try again later; your answers weren't sent."
        } else {
            "It isn't open right now. Try again later."
        },
        PAUSED_RETRY_AFTER,
    )
}

/// `sent`: someone submitted, so the page says their answers didn't go.
fn paused_page(sent: bool) -> Response {
    form::retry_later(
        StatusCode::SERVICE_UNAVAILABLE,
        "This form is paused",
        if sent {
            "It isn't taking answers right now. Try again later; your answers weren't sent."
        } else {
            "It isn't taking answers right now. Try again later."
        },
        PAUSED_RETRY_AFTER,
    )
}

/// The answer for an admitted delivery (or a retry of one).
async fn answer(admitter: &dyn Admitter, route: &Route, run_id: &str, replayed: bool) -> Response {
    if route.after_run {
        let done = admitter.wait(run_id);
        return match tokio::time::timeout(admitter.after_run_timeout(), done).await {
            Ok(Ok(record)) => after_run(&record),
            // A retry of a run that has left History: its id is all there is.
            Ok(Err(_)) if replayed => acknowledge(route, run_id),
            _ => (
                StatusCode::ACCEPTED,
                axum::Json(json!({
                    "ok": true,
                    "runId": run_id,
                    "status": "queued",
                    "message": "Saved; the run hasn't finished yet",
                })),
            )
                .into_response(),
        };
    }
    acknowledge(route, run_id)
}
