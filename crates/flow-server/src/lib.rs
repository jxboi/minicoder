//! The app's commands over HTTP. Each Tauri command is `POST
//! /api/<command>` with the same arguments as a JSON object, and answers
//! with the same value (or the same error, with a 4xx status). Run events
//! stream over SSE from `GET /api/runs/<id>/events`, app events (the ones
//! the desktop app emits to its window) from `GET /api/events`.
//!
//! Like the CLI it's an adapter over [`flow_app::AppServices`]: no
//! workflow logic lives here. Secrets stay on the server: connection and
//! key values go in and never come back out, and run events are masked by
//! the engine before they reach a stream.

mod commands;
mod events;
mod runs;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use flow_app::AppServices;
use tokio::net::TcpListener;

pub use events::Events;

/// How the server is reached.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// When set, every `/api` request must carry it, as `Authorization:
    /// Bearer <token>` or (for `EventSource`, which can't set headers)
    /// `?token=<token>`.
    pub token: Option<String>,
    /// A built UI (`pnpm build:ui`'s `dist/`) to serve at `/`.
    pub ui_dir: Option<PathBuf>,
}

/// What every handler can reach.
pub(crate) struct App {
    pub services: Arc<AppServices>,
    pub events: Arc<Events>,
    pub runs: runs::RunStreams,
}

type Shared = Arc<App>;

/// The server's routes over `services`. Build the services with
/// `events.host(..)` as their trigger host and `events.on_run_saved()`, so
/// `/api/events` hears what the desktop window would.
pub fn router(services: Arc<AppServices>, events: Arc<Events>, options: Options) -> Router {
    events.watch_waits(&services.runtime);
    let app = Arc::new(App {
        services,
        events,
        runs: runs::RunStreams::default(),
    });
    let api = Router::new()
        .route("/health", get(health))
        .route("/events", get(events::stream))
        .route("/runs/{id}/events", get(runs::stream))
        // A plugin's .wasm arrives as base64 in `plugin_install`.
        .route(
            "/{command}",
            post(commands::invoke).layer(axum::extract::DefaultBodyLimit::max(48 << 20)),
        )
        .route_layer(middleware::from_fn_with_state(
            Arc::new(options.token.clone()),
            authorize,
        ))
        .with_state(app);
    let router = Router::new().nest("/api", api);
    match options.ui_dir {
        Some(dir) => {
            let index = dir.join("index.html");
            router.fallback_service(
                tower_http::services::ServeDir::new(dir)
                    .fallback(tower_http::services::ServeFile::new(index)),
            )
        }
        None => router,
    }
}

/// Serves `router` on `listener` until `shutdown` resolves.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await
}

/// Binds `addr`. A server reachable from other machines must have a token.
pub async fn bind(addr: SocketAddr, options: &Options) -> Result<TcpListener, String> {
    if !addr.ip().is_loopback() && options.token.is_none() {
        return Err(format!(
            "{addr} is reachable from other machines: set a token (--token or MINICODER_SERVER_TOKEN)"
        ));
    }
    TcpListener::bind(addr)
        .await
        .map_err(|e| format!("couldn't listen on {addr}: {e}"))
}

async fn health() -> impl IntoResponse {
    axum::Json(serde_json::json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") }))
}

async fn authorize(
    State(token): State<Arc<Option<String>>>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    let Some(token) = token.as_deref() else {
        return next.run(request).await;
    };
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let query = request.uri().query().and_then(|q| {
        q.split('&')
            .find_map(|pair| pair.strip_prefix("token="))
            .map(str::to_string)
    });
    let given = bearer.map(str::to_string).or(query);
    if given.is_some_and(|g| same(g.as_bytes(), token.as_bytes())) {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            axum::Json("a valid token is needed"),
        )
            .into_response()
    }
}

/// Compares in time that depends only on the lengths.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
