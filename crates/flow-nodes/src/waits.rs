//! Pausing a node until it's answered. A node that needs a person (the
//! Approve node, an agent's "ask before calling") or an outside event (Wait
//! for webhook) opens a [`Wait`] here through [`crate::NodeContext::wait`]
//! and sleeps until [`Waits::answer`] is called for it, or its deadline
//! passes. The rest of the run carries on meanwhile.
//!
//! A run restored after the app restarted re-runs the nodes that hadn't
//! finished. Their waits come back with the same keys, so the hub keeps
//! the original start and deadline ([`Waits::remember`]) and hands over an
//! answer given before the node got there ([`Waits::preload`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::time::Instant;

use flow_core::run::{Answer, Wait, WaitKind};
use tokio::sync::oneshot;

/// A wait opening or closing, for whoever shows them (the app).
#[derive(Debug, Clone, PartialEq)]
pub enum WaitChange {
    Opened {
        run_id: String,
        wait: Wait,
    },
    /// Answered, timed out, or dropped with its run.
    Closed {
        run_id: String,
        key: String,
    },
}

type Listener = Arc<dyn Fn(&WaitChange) + Send + Sync>;
type Key = (String, String);

struct Open {
    wait: Wait,
    tx: oneshot::Sender<Answer>,
}

#[derive(Default)]
struct State {
    open: HashMap<Key, Open>,
    /// Answers for waits not open yet: a restored run's node gets there.
    ready: HashMap<Key, Answer>,
    /// Waits saved before a restart, for their original start and deadline.
    known: HashMap<Key, Wait>,
    listeners: Vec<Listener>,
}

/// Every open wait, across runs. Cheap to clone.
#[derive(Clone, Default)]
pub struct Waits(Arc<Mutex<State>>);

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

impl Waits {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        // Nothing here can be left half-updated by a panic.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tell(&self, change: WaitChange) {
        let listeners = self.state().listeners.clone();
        for l in listeners {
            l(&change);
        }
    }

    /// Calls `f` for every wait that opens or closes from now on.
    pub fn subscribe(&self, f: impl Fn(&WaitChange) + Send + Sync + 'static) {
        self.state().listeners.push(Arc::new(f));
    }

    /// `wait` as it will be opened: with the start and deadline of the same
    /// wait from before a restart, if there was one.
    pub fn prepare(&self, run_id: &str, mut wait: Wait) -> Wait {
        if let Some(before) = self
            .state()
            .known
            .get(&(run_id.to_string(), wait.key.clone()))
        {
            wait.since = before.since;
            wait.deadline = before.deadline;
            // Asked with a mini app: the same revision's fields and the
            // same prefill, even if the app changed while the app was
            // closed, so the answer is checked against what was asked.
            if before.mini_app.is_some() && wait.mini_app.is_some() {
                wait.fields = before.fields.clone();
                wait.mini_app = before.mini_app.clone();
            }
        }
        wait
    }

    /// Opens `wait` and resolves with its answer, or `None` once its
    /// deadline passes. Dropping the future (the run was cancelled) closes
    /// the wait.
    pub async fn wait(&self, run_id: &str, wait: Wait) -> Option<Answer> {
        let key = (run_id.to_string(), wait.key.clone());
        let rx = {
            let mut state = self.state();
            state.known.remove(&key);
            if let Some(answer) = state.ready.remove(&key) {
                return Some(answer);
            }
            if wait.deadline.is_some_and(|d| d <= now_ms()) {
                return None;
            }
            let (tx, rx) = oneshot::channel();
            state.open.insert(
                key.clone(),
                Open {
                    wait: wait.clone(),
                    tx,
                },
            );
            rx
        };
        self.tell(WaitChange::Opened {
            run_id: run_id.to_string(),
            wait: wait.clone(),
        });
        let _close = Close {
            waits: self.clone(),
            key,
        };
        match wait.deadline {
            Some(deadline) => {
                let left = Duration::from_millis((deadline - now_ms()).max(0) as u64);
                tokio::select! {
                    answer = rx => answer.ok(),
                    _ = tokio::time::sleep(left) => None,
                }
            }
            None => rx.await.ok(),
        }
    }

    /// Answers an open wait. Fails when there's no such wait, or the choice
    /// isn't one of an approval's options.
    pub fn answer(&self, run_id: &str, key: &str, answer: Answer) -> Result<(), String> {
        let open = {
            let mut state = self.state();
            let k = (run_id.to_string(), key.to_string());
            let open = state.open.get(&k).ok_or_else(|| not_waiting(key))?;
            check(&open.wait, &answer)?;
            state.open.remove(&k).expect("just found")
        };
        let _ = open.tx.send(answer);
        self.tell(WaitChange::Closed {
            run_id: run_id.into(),
            key: key.into(),
        });
        Ok(())
    }

    /// Keeps `answer` for the wait `key` of `run_id`, which opens later
    /// (the run is being restored). Checked against `wait` when given.
    pub fn preload(&self, run_id: &str, wait: &Wait, answer: Answer) -> Result<(), String> {
        check(wait, &answer)?;
        self.state()
            .ready
            .insert((run_id.into(), wait.key.clone()), answer);
        Ok(())
    }

    /// The waits a run had open before a restart, so they reopen with
    /// their original start and deadline.
    pub fn remember(&self, run_id: &str, waits: &[Wait]) {
        let mut state = self.state();
        for w in waits {
            state
                .known
                .insert((run_id.to_string(), w.key.clone()), w.clone());
        }
    }

    /// Drops what's kept for a run that ended.
    pub fn forget(&self, run_id: &str) {
        let mut state = self.state();
        state.ready.retain(|(r, _), _| r != run_id);
        state.known.retain(|(r, _), _| r != run_id);
    }

    /// Every open wait with its run id, oldest first.
    pub fn open(&self) -> Vec<(String, Wait)> {
        let mut all: Vec<(String, Wait)> = self
            .state()
            .open
            .iter()
            .map(|((run, _), o)| (run.clone(), o.wait.clone()))
            .collect();
        all.sort_by(|a, b| a.1.since.cmp(&b.1.since).then(a.1.key.cmp(&b.1.key)));
        all
    }

    /// The run and key of the open webhook wait for `correlation`.
    pub fn by_correlation(&self, correlation: &str) -> Option<(String, String)> {
        self.state()
            .open
            .iter()
            .find(|(_, o)| {
                o.wait.kind == WaitKind::Webhook
                    && o.wait.correlation.as_deref() == Some(correlation)
            })
            .map(|((run, key), _)| (run.clone(), key.clone()))
    }
}

fn not_waiting(key: &str) -> String {
    format!("nothing is waiting for “{key}” in this run (it may have been answered already)")
}

fn check(wait: &Wait, answer: &Answer) -> Result<(), String> {
    if wait.kind == WaitKind::Form {
        let fields = crate::nodes::form::fields(&serde_json::json!({ "fields": wait.fields }));
        let empty = serde_json::Map::new();
        let given = answer.data.as_object().unwrap_or(&empty);
        return crate::nodes::form::validate(&fields, given)
            .map(|_| ())
            .map_err(|wrong| crate::nodes::form::describe(&fields, &wrong));
    }
    if wait.kind != WaitKind::Approval {
        return Ok(());
    }
    match &answer.choice {
        Some(c) if wait.options.iter().any(|o| o == c) => Ok(()),
        Some(c) => Err(format!(
            "“{c}” isn't one of the options: {}",
            wait.options.join(", ")
        )),
        None => Err("pick one of the options".into()),
    }
}

/// Removes a wait that ended without an answer (timed out or dropped).
struct Close {
    waits: Waits,
    key: Key,
}

impl Drop for Close {
    fn drop(&mut self) {
        let removed = self.waits.state().open.remove(&self.key).is_some();
        if removed {
            self.waits.tell(WaitChange::Closed {
                run_id: self.key.0.clone(),
                key: self.key.1.clone(),
            });
        }
    }
}

/// Time a node spent paused, which doesn't count against its timeout.
#[derive(Clone, Default)]
pub struct PauseClock(Arc<Mutex<Paused>>);

#[derive(Default)]
struct Paused {
    total: Duration,
    open: usize,
    since: Option<Instant>,
}

impl PauseClock {
    fn lock(&self) -> std::sync::MutexGuard<'_, Paused> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts a pause; it lasts until the guard drops. Pauses may overlap
    /// (an agent asking about two calls at once).
    pub fn start(&self) -> PauseGuard {
        let mut p = self.lock();
        if p.open == 0 {
            p.since = Some(Instant::now());
        }
        p.open += 1;
        PauseGuard(self.clone())
    }

    /// Whether a pause is going on.
    pub fn is_paused(&self) -> bool {
        self.lock().open > 0
    }

    /// Paused time so far, including a pause in progress.
    pub fn total(&self) -> Duration {
        let p = self.lock();
        p.total + p.since.map(|s| s.elapsed()).unwrap_or_default()
    }
}

pub struct PauseGuard(PauseClock);

impl Drop for PauseGuard {
    fn drop(&mut self) {
        let mut p = self.0.lock();
        p.open = p.open.saturating_sub(1);
        if p.open == 0
            && let Some(since) = p.since.take()
        {
            p.total += since.elapsed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval(key: &str, deadline: Option<i64>) -> Wait {
        Wait {
            key: key.into(),
            node: key.into(),
            iteration: None,
            kind: WaitKind::Approval,
            message: "ok?".into(),
            options: vec!["Approve".into(), "Reject".into()],
            correlation: None,
            fields: serde_json::Value::Null,
            since: now_ms(),
            deadline,
            mini_app: None,
        }
    }

    fn pick(choice: &str) -> Answer {
        Answer {
            choice: Some(choice.into()),
            via: "test".into(),
            ..Answer::default()
        }
    }

    #[tokio::test]
    async fn an_answer_wakes_the_wait_and_closes_it() {
        let waits = Waits::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        waits.subscribe(move |c| log.lock().unwrap().push(c.clone()));
        let w = waits.clone();
        let task = tokio::spawn(async move { w.wait("r", approval("a", None)).await });
        while waits.open().is_empty() {
            tokio::task::yield_now().await;
        }
        let err = waits.answer("r", "a", pick("Maybe")).unwrap_err();
        assert!(err.contains("isn't one of the options"), "{err}");
        waits.answer("r", "a", pick("Approve")).unwrap();
        assert_eq!(task.await.unwrap(), Some(pick("Approve")));
        assert!(waits.open().is_empty());
        assert!(waits.answer("r", "a", pick("Approve")).is_err());
        let seen = seen.lock().unwrap();
        assert!(matches!(seen[0], WaitChange::Opened { .. }));
        assert!(matches!(&seen[1], WaitChange::Closed { key, .. } if key == "a"));
    }

    #[tokio::test]
    async fn a_deadline_ends_the_wait_without_an_answer() {
        let waits = Waits::new();
        let answer = waits.wait("r", approval("a", Some(now_ms() + 30))).await;
        assert_eq!(answer, None);
        assert!(waits.open().is_empty());
        let past = waits.wait("r", approval("b", Some(now_ms() - 1))).await;
        assert_eq!(past, None, "an expired deadline doesn't open the wait");
    }

    #[tokio::test]
    async fn preloaded_answers_and_remembered_deadlines_survive_a_restore() {
        let waits = Waits::new();
        let before = Wait {
            since: 5,
            deadline: Some(now_ms() + 60_000),
            ..approval("a", None)
        };
        waits.remember("r", std::slice::from_ref(&before));
        let again = waits.prepare("r", approval("a", None));
        assert_eq!((again.since, again.deadline), (5, before.deadline));
        waits.preload("r", &before, pick("Reject")).unwrap();
        assert_eq!(waits.wait("r", again).await, Some(pick("Reject")));
        assert!(waits.preload("r", &before, pick("Nope")).is_err());
    }

    #[tokio::test]
    async fn webhook_waits_are_found_by_correlation() {
        let waits = Waits::new();
        let w = waits.clone();
        let hook = Wait {
            kind: WaitKind::Webhook,
            correlation: Some("order-7".into()),
            options: vec![],
            ..approval("h", None)
        };
        let task = tokio::spawn(async move { w.wait("r", hook).await });
        while waits.open().is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(waits.by_correlation("order-8"), None);
        let (run, key) = waits.by_correlation("order-7").unwrap();
        waits
            .answer(
                &run,
                &key,
                Answer {
                    via: "webhook".into(),
                    data: serde_json::json!({ "body": 1 }),
                    ..Answer::default()
                },
            )
            .unwrap();
        assert_eq!(task.await.unwrap().unwrap().data["body"], 1);
    }

    #[tokio::test]
    async fn paused_time_adds_up_across_overlapping_pauses() {
        let clock = PauseClock::default();
        assert!(!clock.is_paused());
        let a = clock.start();
        let b = clock.start();
        std::thread::sleep(Duration::from_millis(10));
        drop(a);
        assert!(clock.is_paused());
        drop(b);
        assert!(!clock.is_paused());
        let total = clock.total();
        assert!(total >= Duration::from_millis(10), "{total:?}");
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(clock.total(), total, "the clock stops between pauses");
    }
}
