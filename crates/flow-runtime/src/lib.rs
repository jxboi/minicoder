//! The one place workflow runs are started from. Whoever starts a run (the
//! editor's Run button, a schedule, a webhook, a future HTTP API) goes
//! through [`Runtime::start`], which:
//!
//! - validates and starts the run on the [`Engine`],
//! - folds its events into a [`RunRecord`] and saves it to the
//!   [`RunHistory`] *before* the caller hears `RunFinished`, so a history
//!   refresh triggered by that event finds the run,
//! - keeps the run cancellable by id until it ends.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use flow_core::Workflow;
use flow_core::run::{RunRecord, RunTrigger};
use flow_engine::{Engine, EventSink, Invalid, Recorder, RunEvent, RunOptions};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Where finished runs are kept.
pub trait RunHistory: Send + Sync + 'static {
    /// Saves a finished run. Failures are the implementation's to report:
    /// a run that couldn't be saved still finished.
    fn save_run(&self, record: &RunRecord);
}

/// History that keeps nothing.
pub struct NoHistory;

impl RunHistory for NoHistory {
    fn save_run(&self, _: &RunRecord) {}
}

/// What to run.
pub struct RunRequest {
    pub workflow: Workflow,
    /// The run's payload (what the starting trigger emits).
    pub input: Value,
    pub options: RunOptions,
    /// Set when a schedule, webhook or file watcher started the run.
    pub trigger: Option<RunTrigger>,
}

impl RunRequest {
    pub fn new(workflow: Workflow, input: Value) -> Self {
        Self {
            workflow,
            input,
            options: RunOptions::default(),
            trigger: None,
        }
    }

    pub fn with_options(mut self, options: RunOptions) -> Self {
        self.options = options;
        self
    }

    pub fn triggered_by(mut self, trigger: RunTrigger) -> Self {
        self.trigger = Some(trigger);
        self
    }
}

/// A run that started.
pub struct Started {
    pub run_id: String,
    done: oneshot::Receiver<RunRecord>,
}

impl Started {
    /// Waits for the run to end and returns its record (already saved).
    /// `None` only if the engine stopped without finishing the run.
    pub async fn wait(self) -> Option<RunRecord> {
        self.done.await.ok()
    }
}

struct Inner {
    engine: Engine,
    history: Arc<dyn RunHistory>,
    active: Mutex<HashMap<String, CancellationToken>>,
}

/// Starts and tracks runs. Cheap to clone.
#[derive(Clone)]
pub struct Runtime(Arc<Inner>);

impl Runtime {
    pub fn new(engine: Engine, history: Arc<dyn RunHistory>) -> Self {
        Self(Arc::new(Inner {
            engine,
            history,
            active: Mutex::default(),
        }))
    }

    pub fn engine(&self) -> &Engine {
        &self.0.engine
    }

    /// Validates and starts a run on the current tokio runtime. Its events
    /// go to `on_event`, from `RunStarted` to `RunFinished`; by the time
    /// `RunFinished` arrives the run is in the history.
    pub fn start(&self, request: RunRequest, on_event: EventSink) -> Result<Started, Invalid> {
        let RunRequest {
            workflow,
            input,
            mut options,
            trigger,
        } = request;
        // A sub-workflow run: the engine needs the link for the call depth.
        if let Some(parent) = trigger.as_ref().and_then(|t| t.parent.clone()) {
            options.parent = Some(parent);
        }
        let mut recorder = Recorder::new(workflow.clone(), input.clone(), options.from.clone());
        if let Some(trigger) = trigger {
            recorder = recorder.triggered_by(trigger);
        }
        let recorder = Mutex::new(Some(recorder));
        let (done_tx, done_rx) = oneshot::channel();
        let done_tx = Mutex::new(Some(done_tx));
        let history = self.0.history.clone();
        let sink: EventSink = Arc::new(move |event: RunEvent| {
            let finished = if let Ok(mut slot) = recorder.lock() {
                if let Some(r) = slot.as_mut() {
                    r.apply(&event);
                }
                match event {
                    RunEvent::RunFinished { .. } => slot.take().map(Recorder::finish),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(record) = &finished {
                history.save_run(record);
            }
            on_event(event);
            if let Some(record) = finished
                && let Some(tx) = done_tx.lock().ok().and_then(|mut t| t.take())
            {
                let _ = tx.send(record);
            }
        });

        let handle = self.0.engine.start_with(&workflow, input, options, sink)?;
        let run_id = handle.run_id.clone();
        self.lock_active()
            .insert(run_id.clone(), handle.canceller());
        let inner = Arc::downgrade(&self.0);
        let id = run_id.clone();
        tokio::spawn(async move {
            handle.wait().await;
            if let Some(inner) = inner.upgrade() {
                Runtime(inner).lock_active().remove(&id);
            }
        });
        Ok(Started {
            run_id,
            done: done_rx,
        })
    }

    /// Cancels a run. Returns false if it isn't running (anymore).
    pub fn cancel(&self, run_id: &str) -> bool {
        match self.lock_active().get(run_id) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// Ids of the runs in progress.
    pub fn active(&self) -> Vec<String> {
        self.lock_active().keys().cloned().collect()
    }

    fn lock_active(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        // A panic while holding this lock can't leave the map inconsistent.
        self.0.active.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Where [`SubRuns`] finds saved workflows: the app's store.
#[async_trait::async_trait]
pub trait WorkflowSource: Send + Sync + 'static {
    /// The workflow with this id, else the one with this exact name.
    async fn load(&self, workflow: &str) -> Result<Workflow, String>;
}

/// Runs Call workflow nodes' sub-workflows through a [`Runtime`], so each
/// child run is recorded, saved with its parent link, and cancellable like
/// any other.
///
/// The runtime's engine is built from node deps that hold this caller, so
/// it is created first and [attached](SubRuns::attach) to the runtime
/// once that exists. It holds the runtime weakly: no reference cycle.
pub struct SubRuns {
    source: Arc<dyn WorkflowSource>,
    runtime: std::sync::OnceLock<std::sync::Weak<Inner>>,
}

impl SubRuns {
    pub fn new(source: Arc<dyn WorkflowSource>) -> Arc<Self> {
        Arc::new(Self {
            source,
            runtime: std::sync::OnceLock::new(),
        })
    }

    /// Sets the runtime child runs start on. Later calls are ignored.
    pub fn attach(&self, runtime: &Runtime) {
        let _ = self.runtime.set(Arc::downgrade(&runtime.0));
    }
}

#[async_trait::async_trait]
impl flow_nodes::WorkflowCaller for SubRuns {
    async fn load(&self, workflow: &str) -> Result<Workflow, String> {
        self.source.load(workflow).await
    }

    async fn run(&self, call: flow_nodes::ChildRun) -> Result<RunRecord, String> {
        let runtime = self
            .runtime
            .get()
            .and_then(std::sync::Weak::upgrade)
            .map(Runtime)
            .ok_or("the app is shutting down")?;
        let flow_nodes::ChildRun {
            workflow,
            input,
            parent,
            cancel,
        } = call;
        let trigger = RunTrigger {
            kind: flow_nodes::kinds::CALL_WORKFLOW.into(),
            node: parent.node_id.clone(),
            detail: format!("called by run {}", short_id(&parent.run_id)),
            parent: Some(parent),
        };
        let started = runtime
            .start(
                RunRequest::new(workflow, input).triggered_by(trigger),
                Arc::new(|_| {}),
            )
            .map_err(|e| e.to_string())?;
        let id = started.run_id.clone();
        let stop = {
            let runtime = runtime.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                cancel.cancelled().await;
                runtime.cancel(&id);
            })
        };
        let record = started.wait().await;
        stop.abort();
        record.ok_or_else(|| "the sub-workflow stopped without finishing".into())
    }
}

/// What one Display node showed in a finished run.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Shown {
    pub node: String,
    pub title: Value,
    pub value: Value,
}

/// What the run's Display nodes showed, in graph order. Display nodes that
/// didn't run are left out.
pub fn shown(record: &RunRecord) -> Vec<Shown> {
    record
        .workflow
        .nodes
        .iter()
        .filter(|n| n.kind == flow_nodes::kinds::DISPLAY)
        .filter_map(|n| {
            let shown = record.nodes.get(&n.id)?.outputs.as_ref()?.get("display")?;
            Some(Shown {
                node: n.id.clone(),
                title: shown["title"].clone(),
                value: shown["value"].clone(),
            })
        })
        .collect()
}

fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// A runtime that keeps no history.
impl From<Engine> for Runtime {
    fn from(engine: Engine) -> Self {
        Runtime::new(engine, Arc::new(NoHistory))
    }
}

#[cfg(test)]
mod tests;
