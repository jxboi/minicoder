//! Run event streams. A run's events are kept from the moment it starts,
//! so a client that subscribes after `run_workflow` returns the id still
//! gets every event from `runStarted` on. Each SSE event's id is its index
//! in the run, so a reconnecting `EventSource` (sending `Last-Event-ID`)
//! picks up where it left off. A finished run's events stay for a few
//! minutes, then go.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use flow_engine::{EventSink, RunEvent};
use futures::StreamExt;
use tokio::sync::mpsc;

use crate::Shared;

/// How long a finished run's events can still be streamed.
const KEEP_FINISHED: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(crate) struct RunStreams(Arc<Mutex<HashMap<String, Arc<RunStream>>>>);

#[derive(Default)]
pub(crate) struct RunStream {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    log: Vec<RunEvent>,
    finished: bool,
    listeners: Vec<mpsc::UnboundedSender<(usize, RunEvent)>>,
}

impl RunStreams {
    /// A stream for a run about to start, and the sink to start it with.
    /// Call [`RunStreams::insert`] with the run's id once it has one.
    pub fn sink(&self) -> (Arc<RunStream>, EventSink) {
        let stream = Arc::new(RunStream::default());
        let streams = self.0.clone();
        let rt = tokio::runtime::Handle::current();
        let sink = {
            let stream = stream.clone();
            Arc::new(move |event: RunEvent| {
                let finished = match &event {
                    RunEvent::RunFinished { run_id, .. } => Some(run_id.clone()),
                    _ => None,
                };
                stream.push(event);
                if let Some(run_id) = finished {
                    let streams = streams.clone();
                    rt.spawn(async move {
                        tokio::time::sleep(KEEP_FINISHED).await;
                        if let Ok(mut map) = streams.lock() {
                            map.remove(&run_id);
                        }
                    });
                }
            })
        };
        (stream, sink)
    }

    pub fn insert(&self, run_id: &str, stream: Arc<RunStream>) {
        if let Ok(mut map) = self.0.lock() {
            map.insert(run_id.to_string(), stream);
        }
    }

    fn get(&self, run_id: &str) -> Option<Arc<RunStream>> {
        self.0.lock().ok()?.get(run_id).cloned()
    }
}

impl RunStream {
    fn push(&self, event: RunEvent) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        let index = inner.log.len();
        if matches!(event, RunEvent::RunFinished { .. }) {
            inner.finished = true;
        }
        inner
            .listeners
            .retain(|tx| tx.send((index, event.clone())).is_ok());
        inner.log.push(event);
        if inner.finished {
            // Closing the channels ends the streams.
            inner.listeners.clear();
        }
    }

    /// The events so far (from `from`), and the rest as they come.
    fn subscribe(&self, from: usize) -> mpsc::UnboundedReceiver<(usize, RunEvent)> {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut inner) = self.inner.lock() {
            for (i, event) in inner.log.iter().enumerate().skip(from) {
                let _ = tx.send((i, event.clone()));
            }
            if !inner.finished {
                inner.listeners.push(tx);
            }
        }
        rx
    }
}

/// `GET /api/runs/<id>/events`: the run's events as SSE, ending after
/// `runFinished`.
pub(crate) async fn stream(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(run) = app.runs.get(&id) else {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(format!(
                "run `{id}` isn't streaming: it wasn't started here, or it ended a while ago"
            )),
        )
            .into_response();
    };
    let from = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .map_or(0, |last| last + 1);
    let rx = run.subscribe(from);
    let events = futures::stream::unfold(rx, |mut rx| async move {
        let (index, event) = rx.recv().await?;
        Some(((index, event), rx))
    })
    .map(|(index, event)| {
        Ok::<_, Infallible>(
            Event::default()
                .id(index.to_string())
                .json_data(event)
                .unwrap_or_default(),
        )
    });
    Sse::new(events)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}
