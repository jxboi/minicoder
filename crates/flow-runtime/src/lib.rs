//! The one place workflow runs are started from. Whoever starts a run (the
//! editor's Run button, a schedule, a webhook, a future HTTP API) goes
//! through [`Runtime::start`], which:
//!
//! - validates and starts the run on the [`Engine`],
//! - folds its events into a [`RunRecord`] and saves it to the
//!   [`RunHistory`] *before* the caller hears `RunFinished`, so a history
//!   refresh triggered by that event finds the run,
//! - keeps the run cancellable by id until it ends,
//! - saves a checkpoint after each node settles and whenever a wait opens
//!   or closes, so a run paused on an approval (status `waiting`) survives
//!   the app quitting: [`Runtime::restore`] picks such runs up on the next
//!   start, and [`Runtime::answer`] resumes one whether or not it was
//!   restored yet.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use flow_core::Workflow;
use flow_core::run::{Answer, NodeStatus, RunRecord, RunStatus, RunTrigger};
use flow_engine::{Engine, EventSink, Invalid, Recorder, Resume, RunEvent, RunOptions, Waits};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Where runs are kept: finished ones, and checkpoints of those still
/// going (status `running` or `waiting`).
pub trait RunHistory: Send + Sync + 'static {
    /// Saves a run, replacing an earlier save of it. Failures are the
    /// implementation's to report: a run that couldn't be saved still ran.
    fn save_run(&self, record: &RunRecord);

    /// A saved run, if there is one.
    fn load_run(&self, _id: &str) -> Option<RunRecord> {
        None
    }

    /// Runs saved as `running` or `waiting`, oldest first.
    fn unfinished_runs(&self) -> Vec<RunRecord> {
        Vec::new()
    }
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

    /// A saved run from the history.
    pub fn history_run(&self, id: &str) -> Option<RunRecord> {
        self.0.history.load_run(id)
    }

    /// Where this runtime's runs open their waits.
    pub fn waits(&self) -> &Waits {
        self.0.engine.waits()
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
        self.launch(&workflow, input, options, recorder, on_event)
    }

    /// Picks up a run saved part-way (`waiting` or `running`): the nodes
    /// that had settled keep their results, the others run again, and the
    /// waits it had open reopen with their original deadlines. The record
    /// carries on under the same id.
    pub fn resume(&self, record: RunRecord, on_event: EventSink) -> Result<Started, Invalid> {
        if self.lock_active().contains_key(&record.id) {
            return Err(Invalid(vec!["this run is already going".into()]));
        }
        self.waits().remember(&record.id, &record.waits);
        let settled = record
            .nodes
            .iter()
            .filter(|(_, t)| {
                t.duration_ms.is_some()
                    && matches!(
                        t.status,
                        NodeStatus::Done | NodeStatus::Skipped | NodeStatus::Failed
                    )
            })
            .map(|(id, t)| {
                (
                    id.clone(),
                    (t.status, t.outputs.clone().unwrap_or_default()),
                )
            })
            .collect();
        let options = RunOptions {
            parent: record.trigger.as_ref().and_then(|t| t.parent.clone()),
            resume: Some(Resume {
                run_id: record.id.clone(),
                settled,
            }),
            ..RunOptions::default()
        };
        let workflow = record.workflow.clone();
        let input = record.input.clone();
        self.launch(
            &workflow,
            input,
            options,
            Recorder::resume(record),
            on_event,
        )
    }

    fn launch(
        &self,
        workflow: &Workflow,
        input: Value,
        options: RunOptions,
        recorder: Recorder,
        on_event: EventSink,
    ) -> Result<Started, Invalid> {
        let recorder = Mutex::new(Some(recorder));
        let (done_tx, done_rx) = oneshot::channel();
        let completion = Arc::new(Mutex::new(None));
        let engine_completion = completion.clone();
        let progress = on_event.clone();
        let history = self.0.history.clone();
        let sink: EventSink = Arc::new(move |event: RunEvent| {
            // Saved under the lock, so a checkpoint never lands after the
            // final save.
            let finished = match recorder.lock() {
                Ok(mut slot) => match slot.as_mut() {
                    Some(r) => {
                        r.apply(&event);
                        if let RunEvent::RunFinished { .. } = event {
                            let record = slot.take().map(Recorder::finish);
                            if let Some(record) = &record {
                                history.save_run(record);
                            }
                            record
                        } else {
                            if is_checkpoint(&event) {
                                history.save_run(&r.checkpoint());
                            }
                            None
                        }
                    }
                    None => None,
                },
                Err(_) => None,
            };
            if let Some(record) = finished {
                *engine_completion.lock().unwrap() = Some((event, record));
            } else {
                progress(event);
            }
        });

        let handle = self.0.engine.start_with(workflow, input, options, sink)?;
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
            // A client may immediately query or cancel the run from this event.
            let finished = completion.lock().unwrap().take();
            if let Some((event, record)) = finished {
                on_event(event);
                let _ = done_tx.send(record);
            }
        });
        Ok(Started {
            run_id,
            done: done_rx,
        })
    }

    /// Answers a wait of a run: resumes the paused node. A run saved as
    /// `waiting` that isn't going (the app restarted and it wasn't
    /// restored) is picked up from its checkpoint with the answer ready.
    pub fn answer(
        &self,
        run_id: &str,
        key: &str,
        answer: Answer,
        on_event: EventSink,
    ) -> Result<(), String> {
        let open = self
            .waits()
            .open()
            .into_iter()
            .any(|(r, w)| r == run_id && w.key == key);
        if open || self.lock_active().contains_key(run_id) {
            return self.waits().answer(run_id, key, answer);
        }
        let record = self
            .0
            .history
            .load_run(run_id)
            .filter(|r| r.status == RunStatus::Waiting)
            .ok_or("this run isn't waiting for anything")?;
        let wait = record
            .waits
            .iter()
            .find(|w| w.key == key)
            .ok_or_else(|| format!("this run isn't waiting for “{key}”"))?
            .clone();
        self.waits().preload(run_id, &wait, answer)?;
        self.resume(record, on_event)
            .map(|_| ())
            .map_err(|e| e.0.join("; "))
    }

    /// On startup: picks up the runs saved as `waiting`, and those whose
    /// sub-workflow is (the child is then picked up by its parent's Call
    /// workflow node), and
    /// marks the ones saved as `running` as cancelled: the app quit in
    /// the middle of a step, which may or may not have taken effect, so
    /// it isn't repeated without someone deciding to. Returns the ids of
    /// the runs picked up.
    pub fn restore(&self, on_event: EventSink) -> Vec<String> {
        let unfinished = self.0.history.unfinished_runs();
        let parent_of = |r: &RunRecord| {
            r.trigger
                .as_ref()
                .and_then(|t| t.parent.as_ref())
                .map(|p| p.run_id.clone())
        };
        // Paused runs, and the runs that called them (their Call workflow
        // node waits on the child): all of these are picked up.
        let mut paused: std::collections::HashSet<String> = unfinished
            .iter()
            .filter(|r| r.status == RunStatus::Waiting)
            .map(|r| r.id.clone())
            .collect();
        loop {
            let callers: Vec<String> = unfinished
                .iter()
                .filter(|r| paused.contains(&r.id))
                .filter_map(parent_of)
                .filter(|p| !paused.contains(p) && unfinished.iter().any(|r| &r.id == p))
                .collect();
            if callers.is_empty() {
                break;
            }
            paused.extend(callers);
        }
        let mut restored = Vec::new();
        for record in unfinished {
            if self.lock_active().contains_key(&record.id) {
                continue;
            }
            if !paused.contains(&record.id) {
                self.0.history.save_run(&interrupted(record));
                continue;
            }
            // A child is picked up by its parent's Call workflow node.
            if parent_of(&record).is_some_and(|p| paused.contains(&p)) {
                continue;
            }
            let id = record.id.clone();
            match self.resume(record, on_event.clone()) {
                Ok(_) => restored.push(id),
                Err(e) => eprintln!("couldn't pick up run {id}: {e}"),
            }
        }
        restored
    }

    /// Cancels a run, or a saved `waiting` run that isn't going. Returns
    /// false if it isn't running (anymore).
    pub fn cancel(&self, run_id: &str) -> bool {
        if let Some(token) = self.lock_active().get(run_id) {
            token.cancel();
            return true;
        }
        match self.0.history.load_run(run_id) {
            Some(record) if !record.status.is_finished() => {
                let mut record = interrupted(record);
                record.error = None;
                self.0.history.save_run(&record);
                true
            }
            _ => false,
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
        // The parent is being picked up after a restart and its child was
        // paused: carry on with that child rather than start another.
        let paused = runtime.0.history.unfinished_runs().into_iter().find(|r| {
            r.status == RunStatus::Waiting
                && !runtime.lock_active().contains_key(&r.id)
                && r.trigger
                    .as_ref()
                    .and_then(|t| t.parent.as_ref())
                    .is_some_and(|p| {
                        let wanted = trigger.parent.as_ref().expect("set above");
                        p.run_id == wanted.run_id && p.node_id == wanted.node_id
                    })
        });
        let started = match paused {
            Some(child) => runtime.resume(child, Arc::new(|_| {})),
            None => runtime.start(
                RunRequest::new(workflow, input).triggered_by(trigger),
                Arc::new(|_| {}),
            ),
        }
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
    /// How to show it: `text`, `markdown`, `json` or `table`. Not part of
    /// a webhook's respond-after-run answer, which callers parse.
    #[serde(skip)]
    pub format: String,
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
                format: shown["format"].as_str().unwrap_or("text").to_string(),
            })
        })
        .collect()
}

/// Events after which a run's progress is saved.
fn is_checkpoint(event: &RunEvent) -> bool {
    match event {
        RunEvent::NodeFinished {
            iteration,
            iterations,
            ..
        } => iteration.is_none() || iterations.is_some(),
        RunEvent::NodeStarted { iteration, .. } => iteration.is_none(),
        RunEvent::NodeWaiting { .. } | RunEvent::NodeResumed { .. } => true,
        _ => false,
    }
}

/// A run that was still going when the app quit, as cancelled.
fn interrupted(mut record: RunRecord) -> RunRecord {
    record.status = RunStatus::Cancelled;
    record.error = Some("Minicoder quit while this run was going".into());
    record.waits.clear();
    for n in record.nodes.values_mut() {
        if n.duration_ms.is_none() && (n.started_ms.is_some() || n.status == NodeStatus::Waiting) {
            n.status = NodeStatus::Cancelled;
        }
    }
    record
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
