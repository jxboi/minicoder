//! App events: what the desktop app emits to its window (`run-saved`,
//! `waits-changed`, `trigger-status`, `trigger-run`), as SSE on
//! `GET /api/events`. Each SSE event carries the Tauri event's name and
//! payload.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use flow_app::OnRunSaved;
use flow_core::run::RunRecord;
use flow_runtime::Runtime;
use flow_trigger::{TriggerHost, WorkflowTriggers};
use futures::Stream;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

use crate::Shared;

/// Fans app events out to every `/api/events` stream.
pub struct Events {
    tx: broadcast::Sender<(&'static str, Value)>,
}

impl Events {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            tx: broadcast::channel(256).0,
        })
    }

    fn emit(&self, name: &'static str, payload: impl Serialize) {
        let payload = serde_json::to_value(payload).unwrap_or(Value::Null);
        // No listeners is fine.
        let _ = self.tx.send((name, payload));
    }

    /// A trigger host that emits `trigger-run` and `trigger-status`, then
    /// tells `also` (the CLI's printer, say).
    pub fn host(self: &Arc<Self>, also: Option<Arc<dyn TriggerHost>>) -> Arc<dyn TriggerHost> {
        Arc::new(Host {
            events: self.clone(),
            also,
        })
    }

    /// For `AppConfig::on_run_saved`: emits `run-saved` with the run's
    /// summary after each save.
    pub fn on_run_saved(self: &Arc<Self>) -> OnRunSaved {
        let events = self.clone();
        Arc::new(move |record: &RunRecord| events.emit("run-saved", record.summary()))
    }

    /// Emits `waits-changed` when a wait opens or closes.
    pub(crate) fn watch_waits(self: &Arc<Self>, runtime: &Runtime) {
        let events = self.clone();
        runtime
            .waits()
            .subscribe(move |_| events.emit("waits-changed", ()));
    }
}

struct Host {
    events: Arc<Events>,
    also: Option<Arc<dyn TriggerHost>>,
}

impl TriggerHost for Host {
    fn run_finished(&self, record: &RunRecord) {
        self.events.emit("trigger-run", record.summary());
        if let Some(also) = &self.also {
            also.run_finished(record);
        }
    }

    fn status_changed(&self, status: &WorkflowTriggers) {
        self.events.emit("trigger-status", status);
        if let Some(also) = &self.also {
            also.status_changed(status);
        }
    }
}

/// `GET /api/events`.
pub(crate) async fn stream(
    State(app): State<Shared>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = app.events.tx.subscribe();
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok((name, payload)) => {
                    let event = Event::default()
                        .event(name)
                        .json_data(payload)
                        .unwrap_or_else(|_| Event::default().event(name));
                    return Some((Ok(event), rx));
                }
                // These are "look again" signals: missing a few is harmless.
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
