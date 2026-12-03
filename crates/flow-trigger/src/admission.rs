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

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use flow_engine::RunRecord;
use serde_json::{Value, json};
use tokio::sync::oneshot;

pub use crate::webhook::{AFTER_RUN_TIMEOUT, AUTH_HEADERS, Route};
use crate::webhook::{
    BODY_LIMIT, Listening, acknowledge, after_run, event, listen, problem, refusal,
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
}

/// What an [`Admitter`] did with a delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admit {
    /// Saved, with its run queued: it will run, whatever happens next.
    Queued { run_id: String },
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
}

/// How long a paused routine's caller is told to wait.
pub const PAUSED_RETRY_AFTER: Duration = Duration::from_secs(60);

/// The runner's webhook listener. Serves nothing until [`listen`](Self::listen).
pub struct AdmissionServer {
    admitter: Arc<dyn Admitter>,
    listening: tokio::sync::Mutex<Option<Listening>>,
}

impl AdmissionServer {
    pub fn new(admitter: Arc<dyn Admitter>) -> Self {
        Self {
            admitter,
            listening: tokio::sync::Mutex::new(None),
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
        let app = Router::new()
            .route("/hooks/{*path}", any(handle))
            .fallback(|| async { problem(StatusCode::NOT_FOUND, "No webhook here") })
            .layer(DefaultBodyLimit::max(BODY_LIMIT))
            .with_state(self.admitter.clone());
        let l = listen(port, app).await?;
        let bound = l.port;
        *listening = Some(l);
        Ok(bound)
    }

    /// The port it listens on, while it does.
    pub async fn port(&self) -> Option<u16> {
        self.listening.lock().await.as_ref().map(|l| l.port)
    }

    /// Stops listening (requests in flight finish, for up to a second).
    pub async fn stop(&self) {
        let taken = self.listening.lock().await.take();
        if let Some(l) = taken {
            l.shut().await;
        }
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
    State(admitter): State<Arc<dyn Admitter>>,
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
    let (event, detail) = event(&path, &method, &headers, &uri, &body, Some(&route.secret));
    let delivery = Delivery {
        workflow_id: route.workflow.clone(),
        node: route.node.clone(),
        event,
        detail,
    };
    let admitted = {
        let admitter = admitter.clone();
        tokio::task::spawn_blocking(move || admitter.admit(delivery))
            .await
            .unwrap_or_else(|e| Admit::Failed(e.to_string()))
    };
    let run_id = match admitted {
        Admit::Queued { run_id } => run_id,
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
    if route.after_run {
        let done = admitter.wait(&run_id);
        return match tokio::time::timeout(admitter.after_run_timeout(), done).await {
            Ok(Ok(record)) => after_run(&record),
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
    acknowledge(&route, &run_id)
}
