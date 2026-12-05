//! Published routines (docs/PUBLISHED-ROUTINES-PLAN.md): immutable
//! workflow revisions, the active revision pointer, each published
//! schedule's cursor, and the run queue the background runner admits work
//! into and dispatches from.
//!
//! The `workflows` row stays the draft: saving it never touches a
//! revision. Publishing writes a revision and moves the pointer in one
//! transaction; admitting a scheduled run writes its queue row (with its
//! run id and pinned revision) and advances the cursor in one transaction.
//! A webhook delivery (Phase 4) is admitted the same way, with the event as
//! the run's input, before its request is answered; the queue refuses it
//! when the routine already has [`Admission::capacity`] runs waiting or
//! going.
//!
//! Finished queue rows are kept exactly as long as their run is in History
//! ([`Store::prune_queue`], called when [`Store::save_run`] prunes runs):
//! nothing else refers to them. Queued and running rows are never pruned.
//!
//! Phase 5: a delivery that carries a delivery id ([`DeliveryKey`]) also
//! writes a row to `delivery_keys`, keyed by the workflow, the webhook's
//! binding (its path) and the id, in the same transaction as its queued
//! run. A retry of it inside the key's window is answered with the
//! original run ([`Admitted::Duplicate`]) before anything else is looked
//! at, so even a paused routine or a full queue gives the retry its run id.
//! Keys live for their window, whatever History or the queue pruning does:
//! only a later admission (once they've expired) or deleting the workflow
//! drops them.

use std::path::Path;

use flow_core::Workflow;
use flow_core::run::{NodeStatus, RunRecord, RunStatus, RunTrigger};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cases::StoredCase;
use crate::{GRAPH_VERSION, Graph, Result, Store, StoreError, graph_json, now_ms};

/// A published snapshot of a workflow. Never changes once written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Revision {
    pub id: String,
    pub workflow_id: String,
    /// 1 for a workflow's first revision, then 2, 3…
    pub number: i64,
    /// The workflow as published.
    pub workflow: Workflow,
    /// Milliseconds since the Unix epoch.
    pub created_at: i64,
}

/// A workflow's active revision: the one its published triggers run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Published {
    pub workflow_id: String,
    pub revision_id: String,
    pub number: i64,
    pub published_at: i64,
    /// When it was paused (ms since the epoch); `None` while it runs.
    /// A paused routine admits nothing and its queued runs wait.
    pub paused_at: Option<i64>,
}

/// Where a queued run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueueState {
    /// Admitted, waiting for the runner to dispatch it.
    Queued,
    /// Claimed by the runner and handed to the runtime.
    Running,
    /// Ended (its run record says how).
    Done,
    /// The runner stopped while it was going. Not retried on its own.
    Interrupted,
}

impl QueueState {
    fn from_name(name: &str) -> Self {
        match name {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "interrupted" => Self::Interrupted,
            _ => Self::Done,
        }
    }
}

/// A run admitted by a published trigger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedRun {
    pub run_id: String,
    pub workflow_id: String,
    /// The revision it runs, pinned when it was admitted.
    pub revision_id: String,
    /// The trigger node, and its kind.
    pub node: String,
    pub kind: String,
    /// What the trigger emits: the run's input.
    pub input: Value,
    /// A one-line description for the history.
    pub detail: String,
    /// For a schedule: the time it was due (ms since the epoch).
    pub scheduled_at: Option<i64>,
    pub state: QueueState,
    pub admitted_at: i64,
    /// For a rerun: the interrupted run it reruns.
    pub rerun_of: Option<String>,
}

/// An event a published trigger wants to admit.
#[derive(Debug, Clone)]
pub struct Admission {
    pub workflow_id: String,
    pub node: String,
    pub kind: String,
    pub input: Value,
    pub detail: String,
    /// For a schedule: the due time this admits; the cursor moves here.
    pub scheduled_at: Option<i64>,
    /// Fold this event into a run of the same trigger that is still
    /// queued, instead of queuing another (schedules: missed times are one
    /// run). Webhook deliveries are each their own run.
    pub coalesce: bool,
    /// Refuse the event ([`Admitted::Full`]) when the routine already has
    /// this many runs queued or going. `None`: no limit.
    pub capacity: Option<usize>,
    /// A delivery's id: a second delivery with the same key, inside its
    /// window, is the same delivery ([`Admitted::Duplicate`]).
    pub key: Option<DeliveryKey>,
}

/// What makes two webhook deliveries the same one (Phase 5): the same id,
/// from the configured delivery-id header, sent to the same binding of the
/// same workflow within `window_ms` of the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryKey {
    /// The webhook binding: the path it is served at, below `/hooks/`. It
    /// stays the same when a draft that keeps the path is republished.
    pub binding: String,
    /// The delivery id the sender gave.
    pub id: String,
    /// How long the key is remembered (ms) after the first delivery.
    pub window_ms: i64,
}

impl Admission {
    /// A schedule's due time: folded into a run still queued, never
    /// refused for capacity (it is one run however many times pass).
    pub fn schedule(
        workflow_id: &str,
        node: &str,
        kind: &str,
        input: Value,
        detail: String,
        scheduled_at: i64,
    ) -> Self {
        Self {
            workflow_id: workflow_id.into(),
            node: node.into(),
            kind: kind.into(),
            input,
            detail,
            scheduled_at: Some(scheduled_at),
            coalesce: true,
            capacity: None,
            key: None,
        }
    }

    /// A delivery (a webhook request): its own run, refused when the
    /// routine has `capacity` runs queued or going.
    pub fn delivery(
        workflow_id: &str,
        node: &str,
        kind: &str,
        input: Value,
        detail: String,
        capacity: usize,
    ) -> Self {
        Self {
            workflow_id: workflow_id.into(),
            node: node.into(),
            kind: kind.into(),
            input,
            detail,
            scheduled_at: None,
            coalesce: false,
            capacity: Some(capacity),
            key: None,
        }
    }

    /// Deduplicates the delivery by `key`.
    pub fn keyed(mut self, key: Option<DeliveryKey>) -> Self {
        self.key = key;
        self
    }
}

/// What [`Store::admit`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admitted {
    /// A new queued run, with its id and pinned revision.
    Queued { run_id: String, revision_id: String },
    /// The trigger already had a run waiting to be dispatched; that one
    /// stands for this event too. The cursor still moved.
    Coalesced { run_id: String },
    /// The workflow isn't published (anymore): nothing was written.
    NotPublished,
    /// The routine is paused: nothing was written, and the cursor stayed.
    Paused,
    /// The routine already has this many runs queued or going (its
    /// [`Admission::capacity`]): nothing was written. Retry later.
    Full { waiting: usize },
    /// The delivery's key was admitted already, inside its window: this is
    /// a retry, and that run (with the revision it was pinned to) stands
    /// for it. Nothing was written.
    Duplicate { run_id: String, revision_id: String },
}

/// What [`Store::recover_queue`] found after a runner stopped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recovered {
    /// Runs still waiting to be dispatched, oldest first.
    pub queued: Vec<String>,
    /// Runs that were going, now saved as interrupted.
    pub interrupted: Vec<String>,
}

/// Why the runner stopped mid-run, as History shows it.
pub const INTERRUPTED: &str = "The background runner stopped while this run was going";

/// What [`Store::publish_checked`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum CheckedPublish {
    Published(Revision),
    /// The draft, the saved tests or both changed since they were
    /// checked; nothing was written.
    Changed {
        draft: bool,
        tests: bool,
    },
}

/// Writes `workflow` as its next revision and points `published` at it,
/// inside `tx` (see [`Store::publish`]).
fn write_revision(
    tx: &Transaction,
    workflow: &Workflow,
    schedules: &[String],
    now: i64,
) -> Result<Revision> {
    let exists: bool = tx
        .query_row(
            "SELECT 1 FROM workflows WHERE id = ?1",
            [&workflow.id],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !exists {
        return Err(StoreError::NotFound(workflow.id.clone()));
    }
    let number: i64 = tx.query_row(
        "SELECT COALESCE(MAX(number), 0) + 1 FROM workflow_revisions WHERE workflow_id = ?1",
        [&workflow.id],
        |r| r.get(0),
    )?;
    let revision = Revision {
        id: uuid::Uuid::new_v4().to_string(),
        workflow_id: workflow.id.clone(),
        number,
        workflow: workflow.clone(),
        created_at: now,
    };
    tx.execute(
        "INSERT INTO workflow_revisions (id, workflow_id, number, name, graph, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            revision.id,
            revision.workflow_id,
            number,
            workflow.name,
            graph_json(workflow)?,
            now
        ],
    )?;
    tx.execute(
        "INSERT INTO published (workflow_id, revision_id, published_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (workflow_id) DO UPDATE SET revision_id = excluded.revision_id,
           published_at = excluded.published_at",
        params![workflow.id, revision.id, now],
    )?;
    let keep = serde_json::to_string(schedules)?;
    tx.execute(
        "DELETE FROM trigger_cursors WHERE workflow_id = ?1
           AND node_id NOT IN (SELECT value FROM json_each(?2))",
        params![workflow.id, keep],
    )?;
    for node in schedules {
        tx.execute(
            "INSERT OR IGNORE INTO trigger_cursors (workflow_id, node_id, cursor)
             VALUES (?1, ?2, ?3)",
            params![workflow.id, node, now],
        )?;
    }
    Ok(revision)
}

impl Store {
    /// Publishes `workflow` (a validated snapshot of its draft): writes it
    /// as the workflow's next revision and makes that the active one, in
    /// one transaction. `schedules` are its schedule trigger nodes: each
    /// new one gets a cursor at `now`, so times before publication are
    /// never run; nodes that were schedules before keep their cursor, and
    /// cursors of nodes that are gone are dropped.
    pub fn publish(&self, workflow: &Workflow, schedules: &[String], now: i64) -> Result<Revision> {
        let tx = self.conn.unchecked_transaction()?;
        let revision = write_revision(&tx, workflow, schedules, now)?;
        tx.commit()?;
        Ok(revision)
    }

    /// Publishes `workflow` like [`Store::publish`], but only if the
    /// stored draft still equals `workflow` and the workflow's saved tests
    /// still equal `tests`: the versions a publish check ran (Phase 7).
    /// Both are compared and the revision written in one transaction that
    /// holds the write lock from the start (`BEGIN IMMEDIATE`), so no edit
    /// from this process or another can land between the comparison and
    /// the write. If either changed, nothing is written and the active
    /// revision stays.
    pub fn publish_checked(
        &self,
        workflow: &Workflow,
        tests: &[StoredCase],
        schedules: &[String],
        now: i64,
    ) -> Result<CheckedPublish> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let draft_changed = self.load(&workflow.id)? != *workflow;
        let tests_changed = self.cases(&workflow.id)? != tests;
        if draft_changed || tests_changed {
            // Dropping the transaction rolls it back: nothing was written.
            return Ok(CheckedPublish::Changed {
                draft: draft_changed,
                tests: tests_changed,
            });
        }
        let revision = write_revision(&tx, workflow, schedules, now)?;
        tx.commit()?;
        Ok(CheckedPublish::Published(revision))
    }

    /// The active revision of a workflow, if it is published.
    pub fn published(&self, workflow_id: &str) -> Result<Option<Published>> {
        Ok(self
            .conn
            .query_row(
                "SELECT p.workflow_id, p.revision_id, r.number, p.published_at, p.paused_at
                 FROM published p JOIN workflow_revisions r ON r.id = p.revision_id
                 WHERE p.workflow_id = ?1",
                [workflow_id],
                published_row,
            )
            .optional()?)
    }

    /// Every published workflow, oldest publication first.
    pub fn published_all(&self) -> Result<Vec<Published>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.workflow_id, p.revision_id, r.number, p.published_at, p.paused_at
             FROM published p JOIN workflow_revisions r ON r.id = p.revision_id
             ORDER BY p.published_at, p.workflow_id",
        )?;
        let rows = stmt.query_map([], published_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether the background runner owns this workflow's triggers.
    pub fn is_published(&self, workflow_id: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM published WHERE workflow_id = ?1",
                [workflow_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn revision(&self, id: &str) -> Result<Revision> {
        self.conn
            .query_row(
                "SELECT id, workflow_id, number, name, graph, created_at
                 FROM workflow_revisions WHERE id = ?1",
                [id],
                revision_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::Invalid(format!("revision `{id}` not found")))?
    }

    /// A workflow's revisions, newest first.
    pub fn revisions(&self, workflow_id: &str) -> Result<Vec<Revision>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, workflow_id, number, name, graph, created_at
             FROM workflow_revisions WHERE workflow_id = ?1 ORDER BY number DESC",
        )?;
        let rows = stmt.query_map([workflow_id], revision_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// The last due time a published schedule admitted (or its
    /// publication time, before its first), in ms since the epoch.
    pub fn trigger_cursor(&self, workflow_id: &str, node: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT cursor FROM trigger_cursors WHERE workflow_id = ?1 AND node_id = ?2",
                [workflow_id, node],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Admits a trigger event in one transaction: pins the workflow's
    /// active revision, queues a run with a new id and the event as its
    /// input (unless it coalesces and the trigger already has one queued,
    /// which then stands for this event too), and moves the trigger's
    /// cursor to `scheduled_at`. When it returns `Queued`, all of that is
    /// committed: the event survives the runner stopping.
    ///
    /// A keyed delivery ([`Admission::key`]) is looked up first, before
    /// the pause and capacity checks: a retry gets its original run back
    /// even from a paused routine or a full queue. The transaction takes
    /// the write lock up front (`BEGIN IMMEDIATE`) and the key is unique
    /// (`delivery_keys`' primary key), so of two copies sent at once, from
    /// this connection or another, exactly one is queued and the other is
    /// its duplicate.
    pub fn admit(&self, event: &Admission) -> Result<Admitted> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let now = now_ms();
        let revision: Option<(String, Option<i64>)> = tx
            .query_row(
                "SELECT revision_id, paused_at FROM published WHERE workflow_id = ?1",
                [&event.workflow_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((revision_id, paused_at)) = revision else {
            return Ok(Admitted::NotPublished);
        };
        if let Some(key) = &event.key {
            if let Some(duplicate) = delivered(&tx, &event.workflow_id, key, now - key.window_ms)? {
                return Ok(duplicate);
            }
            // Expired keys of this workflow (this one's, if it had one) go.
            tx.execute(
                "DELETE FROM delivery_keys WHERE workflow_id = ?1 AND received_at <= ?2",
                params![event.workflow_id, now - key.window_ms],
            )?;
        }
        if paused_at.is_some() {
            return Ok(Admitted::Paused);
        }
        let waiting: Option<String> = if event.coalesce {
            tx.query_row(
                "SELECT run_id FROM run_queue
                 WHERE workflow_id = ?1 AND node_id = ?2 AND state = 'queued'
                 ORDER BY admitted_at LIMIT 1",
                [&event.workflow_id, &event.node],
                |r| r.get(0),
            )
            .optional()?
        } else {
            None
        };
        if let (None, Some(capacity)) = (&waiting, event.capacity) {
            let unfinished: i64 = tx.query_row(
                "SELECT count(*) FROM run_queue
                 WHERE workflow_id = ?1 AND state IN ('queued', 'running')",
                [&event.workflow_id],
                |r| r.get(0),
            )?;
            let unfinished = usize::try_from(unfinished).unwrap_or(usize::MAX);
            if unfinished >= capacity {
                return Ok(Admitted::Full {
                    waiting: unfinished,
                });
            }
        }
        let admitted = match waiting {
            Some(run_id) => Admitted::Coalesced { run_id },
            None => {
                let run_id = uuid::Uuid::new_v4().to_string();
                if let Some(key) = &event.key {
                    let inserted = tx.execute(
                        "INSERT INTO delivery_keys
                           (workflow_id, binding, delivery_id, run_id, revision_id, received_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                         ON CONFLICT DO NOTHING",
                        params![
                            event.workflow_id,
                            key.binding,
                            key.id,
                            run_id,
                            revision_id,
                            now
                        ],
                    )?;
                    if inserted == 0 {
                        // Taken since the lookup (the unique key backs up
                        // the write lock): that delivery stands for this one.
                        return delivered(&tx, &event.workflow_id, key, i64::MIN)?.ok_or_else(
                            || StoreError::Invalid("a delivery key conflicted".into()),
                        );
                    }
                }
                tx.execute(
                    "INSERT INTO run_queue (run_id, workflow_id, revision_id, node_id, kind, input,
                       detail, scheduled_at, state, admitted_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'queued', ?9)",
                    params![
                        run_id,
                        event.workflow_id,
                        revision_id,
                        event.node,
                        event.kind,
                        serde_json::to_string(&event.input)?,
                        event.detail,
                        event.scheduled_at,
                        now,
                    ],
                )?;
                Admitted::Queued {
                    run_id,
                    revision_id,
                }
            }
        };
        if let Some(at) = event.scheduled_at {
            tx.execute(
                "INSERT INTO trigger_cursors (workflow_id, node_id, cursor) VALUES (?1, ?2, ?3)
                 ON CONFLICT (workflow_id, node_id) DO UPDATE SET cursor = MAX(cursor, excluded.cursor)",
                params![event.workflow_id, event.node, at],
            )?;
        }
        tx.commit()?;
        Ok(admitted)
    }

    /// Claims the oldest queued run for `runner`, atomically: one runner
    /// gets it, and it is `running` from then on.
    pub fn claim_next(&self, runner: &str) -> Result<Option<QueuedRun>> {
        self.conn
            .query_row(
                "UPDATE run_queue SET state = 'running', claimed_at = ?1, claimed_by = ?2
                 WHERE run_id = (SELECT q.run_id FROM run_queue q
                                 WHERE q.state = 'queued' AND NOT EXISTS (
                                   SELECT 1 FROM published p
                                   WHERE p.workflow_id = q.workflow_id AND p.paused_at IS NOT NULL)
                                 ORDER BY q.admitted_at, q.rowid LIMIT 1)
                   AND state = 'queued'
                 RETURNING run_id, workflow_id, revision_id, node_id, kind, input, detail,
                   scheduled_at, state, admitted_at, rerun_of",
                params![now_ms(), runner],
                queued_row,
            )
            .optional()?
            .transpose()
    }

    /// Marks a claimed run as ended; its run record says how.
    pub fn finish_queued(&self, run_id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE run_queue SET state = 'done' WHERE run_id = ?1",
            [run_id],
        )?;
        Ok(())
    }

    /// Drops a workflow's finished queue rows (done or interrupted) whose
    /// run is no longer in History: a queue row is kept as long as its run
    /// is listed, and not longer. Queued and running rows always stay.
    /// [`Store::save_run`] calls it after pruning History. Returns how
    /// many rows went.
    pub fn prune_queue(&self, workflow_id: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM run_queue WHERE workflow_id = ?1
               AND state IN ('done', 'interrupted')
               AND NOT EXISTS (SELECT 1 FROM runs WHERE runs.id = run_queue.run_id)",
            [workflow_id],
        )?)
    }

    /// A queued run, by its run id.
    pub fn queued_run(&self, run_id: &str) -> Result<Option<QueuedRun>> {
        self.conn
            .query_row(
                "SELECT run_id, workflow_id, revision_id, node_id, kind, input, detail,
                   scheduled_at, state, admitted_at, rerun_of FROM run_queue WHERE run_id = ?1",
                [run_id],
                queued_row,
            )
            .optional()?
            .transpose()
    }

    /// Every queued run of a workflow (all of them for `None`), in the
    /// order they were admitted.
    pub fn queue(&self, workflow_id: Option<&str>) -> Result<Vec<QueuedRun>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT run_id, workflow_id, revision_id, node_id, kind, input, detail,
               scheduled_at, state, admitted_at, rerun_of FROM run_queue
             WHERE ?1 IS NULL OR workflow_id = ?1 ORDER BY admitted_at, rowid",
        )?;
        let rows = stmt.query_map([workflow_id], queued_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Pauses (or resumes) a published routine. Paused, it admits nothing
    /// and its queued runs wait (they stay listed). Resuming moves its
    /// schedules' cursors to `now`: times that passed while it was paused
    /// are skipped, not run. Republishing keeps it paused.
    pub fn set_paused(&self, workflow_id: &str, paused: bool, now: i64) -> Result<Published> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = if paused {
            tx.execute(
                "UPDATE published SET paused_at = COALESCE(paused_at, ?2) WHERE workflow_id = ?1",
                params![workflow_id, now],
            )?
        } else {
            let was_paused: bool = tx
                .query_row(
                    "SELECT paused_at IS NOT NULL FROM published WHERE workflow_id = ?1",
                    [workflow_id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(false);
            if was_paused {
                tx.execute(
                    "UPDATE trigger_cursors SET cursor = MAX(cursor, ?2) WHERE workflow_id = ?1",
                    params![workflow_id, now],
                )?;
            }
            tx.execute(
                "UPDATE published SET paused_at = NULL WHERE workflow_id = ?1",
                [workflow_id],
            )?
        };
        if changed == 0 {
            return Err(StoreError::Invalid(not_published(workflow_id)));
        }
        tx.commit()?;
        self.published(workflow_id)?
            .ok_or_else(|| StoreError::Invalid(not_published(workflow_id)))
    }

    /// Takes a routine out of the runner: the editor's triggers own the
    /// workflow again. Its revisions and History stay; runs still queued
    /// are dropped (they never started), and their ids returned. A run
    /// already going finishes.
    pub fn unpublish(&self, workflow_id: &str) -> Result<Vec<String>> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "DELETE FROM published WHERE workflow_id = ?1",
            [workflow_id],
        )?;
        if changed == 0 {
            return Err(StoreError::Invalid(not_published(workflow_id)));
        }
        let dropped = {
            let mut stmt = tx.prepare(
                "DELETE FROM run_queue WHERE workflow_id = ?1 AND state = 'queued' RETURNING run_id",
            )?;
            let rows = stmt.query_map([workflow_id], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        tx.execute(
            "DELETE FROM trigger_cursors WHERE workflow_id = ?1",
            [workflow_id],
        )?;
        // Its failures stop waiting on anyone: nothing will run it again.
        tx.execute(
            "UPDATE failure_groups SET closed_at = ?2, closed_by = 'retired'
             WHERE workflow_id = ?1 AND closed_at IS NULL",
            params![workflow_id, now_ms()],
        )?;
        // So do its possible replies: nothing will mark them again.
        tx.execute(
            "UPDATE reply_items SET state = 'retired', updated_at = ?2
             WHERE workflow_id = ?1 AND state = 'open'",
            params![workflow_id, now_ms()],
        )?;
        // And its flagged Notion pages: nothing will flag them again.
        tx.execute(
            "UPDATE page_items SET state = 'retired', updated_at = ?2
             WHERE workflow_id = ?1 AND state = 'open'",
            params![workflow_id, now_ms()],
        )?;
        tx.commit()?;
        Ok(dropped)
    }

    /// Queues a new run for an interrupted one: the same trigger, input
    /// and pinned revision, under a new id, marked as its rerun. Refused
    /// if the run wasn't interrupted, was rerun already, or its workflow
    /// is no longer published.
    pub fn rerun(&self, run_id: &str) -> Result<QueuedRun> {
        let tx = self.conn.unchecked_transaction()?;
        let old = self.queued_run(run_id)?.ok_or_else(|| {
            StoreError::Invalid(format!(
                "run `{run_id}` wasn't run by the background runner"
            ))
        })?;
        if old.state != QueueState::Interrupted {
            return Err(StoreError::Invalid(
                "only runs that were interrupted can be rerun".into(),
            ));
        }
        let taken: Option<String> = tx
            .query_row(
                "SELECT run_id FROM run_queue WHERE rerun_of = ?1",
                [run_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(taken) = taken {
            return Err(StoreError::Invalid(format!(
                "this run was rerun already, as run {}",
                &taken[..8.min(taken.len())]
            )));
        }
        if !self.is_published(&old.workflow_id)? {
            return Err(StoreError::Invalid(
                "the workflow isn't published anymore: publish it to run it again".into(),
            ));
        }
        let run = QueuedRun {
            run_id: uuid::Uuid::new_v4().to_string(),
            state: QueueState::Queued,
            admitted_at: now_ms(),
            rerun_of: Some(old.run_id.clone()),
            detail: format!(
                "rerun of {} · {}",
                &old.run_id[..8.min(old.run_id.len())],
                old.detail
            ),
            ..old
        };
        tx.execute(
            "INSERT INTO run_queue (run_id, workflow_id, revision_id, node_id, kind, input,
               detail, scheduled_at, state, admitted_at, rerun_of)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'queued', ?9, ?10)",
            params![
                run.run_id,
                run.workflow_id,
                run.revision_id,
                run.node,
                run.kind,
                serde_json::to_string(&run.input)?,
                run.detail,
                run.scheduled_at,
                run.admitted_at,
                run.rerun_of,
            ],
        )?;
        tx.commit()?;
        Ok(run)
    }

    /// The queue rows of these runs (runs the background runner admitted);
    /// ids it didn't admit are left out.
    pub fn queued_runs(&self, run_ids: &[String]) -> Result<Vec<QueuedRun>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT run_id, workflow_id, revision_id, node_id, kind, input, detail,
               scheduled_at, state, admitted_at, rerun_of FROM run_queue
             WHERE run_id IN (SELECT value FROM json_each(?1))",
        )?;
        let ids = serde_json::to_string(run_ids)?;
        let rows = stmt.query_map([ids], queued_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Which of these runs have been rerun.
    pub fn reruns_of(&self, run_ids: &[String]) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rerun_of FROM run_queue
             WHERE rerun_of IN (SELECT value FROM json_each(?1))",
        )?;
        let ids = serde_json::to_string(run_ids)?;
        let rows = stmt.query_map([ids], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// On a runner's start: runs it had claimed were cut off. Each is
    /// saved as [`RunStatus::Interrupted`] (a record is written from its
    /// revision if it had none yet) and left for someone to rerun; queued
    /// runs stay queued, with their ids and revisions.
    pub fn recover_queue(&self) -> Result<Recovered> {
        let tx = self.conn.unchecked_transaction()?;
        let claimed = {
            let mut stmt = tx.prepare(
                "SELECT run_id, workflow_id, revision_id, node_id, kind, input, detail,
                   scheduled_at, state, admitted_at, rerun_of FROM run_queue
                 WHERE state = 'running' ORDER BY admitted_at, rowid",
            )?;
            let rows = stmt.query_map([], queued_row)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            out
        };
        let mut recovered = Recovered::default();
        for q in claimed {
            let record = match self.load_run(&q.run_id) {
                Ok(record) => record,
                Err(StoreError::RunNotFound(_)) => {
                    let revision = self.revision(&q.revision_id)?;
                    RunRecord {
                        id: q.run_id.clone(),
                        workflow_id: q.workflow_id.clone(),
                        started_at: q.admitted_at,
                        duration_ms: 0,
                        status: RunStatus::Running,
                        error: None,
                        input: q.input.clone(),
                        from_node: None,
                        trigger: Some(RunTrigger {
                            kind: q.kind.clone(),
                            node: q.node.clone(),
                            detail: q.detail.clone(),
                            parent: None,
                        }),
                        workflow: revision.workflow,
                        nodes: Default::default(),
                        waits: Vec::new(),
                    }
                }
                Err(e) => return Err(e),
            };
            if !record.status.is_finished() {
                self.save_run(&interrupted(record))?;
            }
            tx.execute(
                "UPDATE run_queue SET state = 'interrupted' WHERE run_id = ?1",
                [&q.run_id],
            )?;
            recovered.interrupted.push(q.run_id);
        }
        tx.commit()?;
        recovered.queued = self
            .queue(None)?
            .into_iter()
            .filter(|q| q.state == QueueState::Queued)
            .map(|q| q.run_id)
            .collect();
        Ok(recovered)
    }
}

/// The run a delivery key admitted, if it was admitted after `since`.
fn delivered(
    tx: &Transaction,
    workflow_id: &str,
    key: &DeliveryKey,
    since: i64,
) -> Result<Option<Admitted>> {
    Ok(tx
        .query_row(
            "SELECT run_id, revision_id FROM delivery_keys
             WHERE workflow_id = ?1 AND binding = ?2 AND delivery_id = ?3 AND received_at > ?4",
            params![workflow_id, key.binding, key.id, since],
            |r| {
                Ok(Admitted::Duplicate {
                    run_id: r.get(0)?,
                    revision_id: r.get(1)?,
                })
            },
        )
        .optional()?)
}

fn not_published(workflow_id: &str) -> String {
    format!("workflow `{workflow_id}` isn't published")
}

/// A run cut off by the runner stopping.
fn interrupted(mut record: RunRecord) -> RunRecord {
    record.status = RunStatus::Interrupted;
    record.error = Some(INTERRUPTED.into());
    record.waits.clear();
    for n in record.nodes.values_mut() {
        if n.duration_ms.is_none() && (n.started_ms.is_some() || n.status == NodeStatus::Waiting) {
            n.status = NodeStatus::Cancelled;
        }
    }
    record
}

fn published_row(r: &rusqlite::Row) -> rusqlite::Result<Published> {
    Ok(Published {
        workflow_id: r.get(0)?,
        revision_id: r.get(1)?,
        number: r.get(2)?,
        published_at: r.get(3)?,
        paused_at: r.get(4)?,
    })
}

fn revision_row(r: &rusqlite::Row) -> rusqlite::Result<Result<Revision>> {
    let (id, workflow_id, number, name, graph, created_at): (
        String,
        String,
        i64,
        String,
        String,
        i64,
    ) = (
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
    );
    Ok((|| {
        let Graph {
            version,
            nodes,
            edges,
            frames,
        } = serde_json::from_str(&graph)?;
        if version > GRAPH_VERSION {
            return Err(StoreError::TooNew(workflow_id.clone(), version));
        }
        Ok(Revision {
            id,
            workflow: Workflow {
                id: workflow_id.clone(),
                name,
                nodes,
                edges,
                frames,
            },
            workflow_id,
            number,
            created_at,
        })
    })())
}

fn queued_row(r: &rusqlite::Row) -> rusqlite::Result<Result<QueuedRun>> {
    let input: String = r.get(5)?;
    let state: String = r.get(8)?;
    let row = (
        r.get::<_, String>(0)?,
        r.get::<_, String>(1)?,
        r.get::<_, String>(2)?,
        r.get::<_, String>(3)?,
        r.get::<_, String>(4)?,
        r.get::<_, String>(6)?,
        r.get::<_, Option<i64>>(7)?,
        r.get::<_, i64>(9)?,
        r.get::<_, Option<String>>(10)?,
    );
    Ok(serde_json::from_str(&input)
        .map_err(StoreError::from)
        .map(|input| QueuedRun {
            run_id: row.0,
            workflow_id: row.1,
            revision_id: row.2,
            node: row.3,
            kind: row.4,
            input,
            detail: row.5,
            scheduled_at: row.6,
            state: QueueState::from_name(&state),
            admitted_at: row.7,
            rerun_of: row.8,
        }))
}

/// One background runner per data folder. Held for as long as the value
/// lives (and released by the OS if the process dies): a second
/// [`RunnerLock::acquire`] on the same folder fails while it is held,
/// from this process or another.
pub struct RunnerLock {
    _conn: Connection,
}

impl RunnerLock {
    /// The lock file's name inside a data folder.
    pub const FILE: &'static str = "routines.lock";

    /// Whether a runner holds the lock on this folder now. Reads only:
    /// it never takes the lock, so it can't keep a runner from starting
    /// (beyond the instant of the read).
    pub fn is_held(data_dir: &Path) -> bool {
        let path = data_dir.join(Self::FILE);
        let Ok(conn) = Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return false;
        };
        if conn.busy_timeout(std::time::Duration::ZERO).is_err() {
            return false;
        }
        // The holder keeps an exclusive lock: even a read is refused.
        match conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        }) {
            Ok(_) => false,
            Err(rusqlite::Error::SqliteFailure(e, _)) => matches!(
                e.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ),
            Err(_) => false,
        }
    }

    pub fn acquire(data_dir: &Path) -> std::result::Result<Self, String> {
        let path = data_dir.join(Self::FILE);
        let held = || {
            format!(
                "another runner is already serving published routines from {}",
                data_dir.display()
            )
        };
        let conn = Connection::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        // An exclusive lock is kept from the first write until the
        // connection closes; nobody waits for it.
        conn.busy_timeout(std::time::Duration::ZERO)
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")
            .map_err(|e| e.to_string())?;
        let claim = conn.execute_batch(&format!(
            "BEGIN EXCLUSIVE;
             CREATE TABLE IF NOT EXISTS owner (pid INTEGER NOT NULL, since INTEGER NOT NULL);
             DELETE FROM owner;
             INSERT INTO owner VALUES ({}, {});
             COMMIT;",
            std::process::id(),
            now_ms()
        ));
        match claim {
            Ok(()) => Ok(Self { _conn: conn }),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if matches!(
                    e.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                ) =>
            {
                Err(held())
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
}

/// Schema for this module; appended to the store's migrations.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE workflow_revisions (
        id          TEXT PRIMARY KEY,
        workflow_id TEXT NOT NULL,
        number      INTEGER NOT NULL,
        name        TEXT NOT NULL,
        graph       TEXT NOT NULL,
        created_at  INTEGER NOT NULL,
        UNIQUE (workflow_id, number)
    );
    CREATE TRIGGER workflow_revisions_are_immutable BEFORE UPDATE ON workflow_revisions
    BEGIN SELECT RAISE(ABORT, 'workflow revisions are immutable'); END;
    CREATE TABLE published (
        workflow_id  TEXT PRIMARY KEY,
        revision_id  TEXT NOT NULL REFERENCES workflow_revisions (id),
        published_at INTEGER NOT NULL
    );
    CREATE TABLE trigger_cursors (
        workflow_id TEXT NOT NULL,
        node_id     TEXT NOT NULL,
        cursor      INTEGER NOT NULL,
        PRIMARY KEY (workflow_id, node_id)
    );
    CREATE TABLE run_queue (
        run_id       TEXT PRIMARY KEY,
        workflow_id  TEXT NOT NULL,
        revision_id  TEXT NOT NULL,
        node_id      TEXT NOT NULL,
        kind         TEXT NOT NULL,
        input        TEXT NOT NULL,
        detail       TEXT NOT NULL,
        scheduled_at INTEGER,
        state        TEXT NOT NULL,
        admitted_at  INTEGER NOT NULL,
        claimed_at   INTEGER,
        claimed_by   TEXT
    );
    CREATE INDEX run_queue_by_state ON run_queue (state, admitted_at);";

/// Schema 9 (Phase 5): webhook delivery keys, one per delivery that
/// carried a delivery id, kept for their deduplication window
/// independently of History and of the queue's pruning.
pub(crate) const MIGRATION_DELIVERY_KEYS: &str = "
    CREATE TABLE delivery_keys (
        workflow_id TEXT NOT NULL,
        binding     TEXT NOT NULL,
        delivery_id TEXT NOT NULL,
        run_id      TEXT NOT NULL,
        revision_id TEXT NOT NULL,
        received_at INTEGER NOT NULL,
        PRIMARY KEY (workflow_id, binding, delivery_id)
    );
    CREATE INDEX delivery_keys_by_age ON delivery_keys (workflow_id, received_at);";

/// Schema 8 (Phase 3): Pause, and reruns of interrupted runs.
pub(crate) const MIGRATION_PAUSE: &str = "
    ALTER TABLE published ADD COLUMN paused_at INTEGER;
    ALTER TABLE run_queue ADD COLUMN rerun_of TEXT;
    CREATE INDEX run_queue_by_rerun ON run_queue (rerun_of) WHERE rerun_of IS NOT NULL;";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scheduled(store: &Store, id: &str) -> Workflow {
        let wf: Workflow = serde_json::from_value(json!({
            "id": id, "name": id,
            "nodes": [
                { "id": "tick", "kind": "trigger.schedule", "position": { "x": 0, "y": 0 },
                  "config": { "cron": "* * * * *", "timezone": "UTC" } },
                { "id": "show", "kind": "output.display", "position": { "x": 0, "y": 0 }, "config": {} }
            ],
            "edges": [{ "id": "e", "source": "tick", "sourcePort": "out", "target": "show", "targetPort": "in" }]
        }))
        .unwrap();
        store.import(&wf).unwrap();
        wf
    }

    fn tick(workflow_id: &str, at: i64) -> Admission {
        Admission::schedule(
            workflow_id,
            "tick",
            "trigger.schedule",
            json!({ "time": at }),
            "* * * * *".into(),
            at,
        )
    }

    fn delivery(workflow_id: &str, n: u32, capacity: usize) -> Admission {
        Admission::delivery(
            workflow_id,
            "hook",
            "trigger.webhook",
            json!({ "body": { "n": n } }),
            "POST /hooks/w".into(),
            capacity,
        )
    }

    #[test]
    fn publishing_writes_a_revision_and_moves_the_pointer() {
        let store = Store::open_in_memory().unwrap();
        let mut wf = scheduled(&store, "w");
        assert_eq!(store.published("w").unwrap(), None);
        let first = store.publish(&wf, &["tick".into()], 100).unwrap();
        assert_eq!(first.number, 1);
        assert_eq!(store.revision(&first.id).unwrap(), first);
        assert_eq!(store.trigger_cursor("w", "tick").unwrap(), Some(100));

        // Saving the draft doesn't touch the revision.
        wf.name = "Edited".into();
        store.save(&wf).unwrap();
        assert_eq!(store.revision(&first.id).unwrap().workflow.name, "w");

        let second = store.publish(&wf, &["tick".into()], 200).unwrap();
        assert_eq!(second.number, 2);
        let active = store.published("w").unwrap().unwrap();
        assert_eq!(
            (active.revision_id.as_str(), active.number),
            (second.id.as_str(), 2)
        );
        // A schedule that stays keeps its cursor.
        assert_eq!(store.trigger_cursor("w", "tick").unwrap(), Some(100));
        assert!(store.is_published("w").unwrap());
        assert_eq!(store.published_all().unwrap().len(), 1);

        // A schedule that's gone loses its cursor.
        store.publish(&wf, &[], 300).unwrap();
        assert_eq!(store.trigger_cursor("w", "tick").unwrap(), None);

        assert!(matches!(
            store.publish(
                &Workflow {
                    id: "ghost".into(),
                    ..Default::default()
                },
                &[],
                0
            ),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn a_checked_publish_refuses_a_draft_or_tests_that_changed() {
        let store = Store::open_in_memory().unwrap();
        let mut wf = scheduled(&store, "w");
        let first = store.publish(&wf, &["tick".into()], 1).unwrap();
        let case = StoredCase {
            recorded: json!({}),
            id: "t".into(),
            workflow_id: "w".into(),
            name: "case".into(),
            trigger_node: "tick".into(),
            input: json!({}),
            redacted: vec![],
            expectations: json!([]),
            source_run_id: None,
            created_at: 1,
            updated_at: 1,
        };
        store.save_case(&case).unwrap();
        let checked = store.load("w").unwrap();
        let tests = store.cases("w").unwrap();

        // The draft saved again with an edit after the check.
        wf.name = "Edited".into();
        store.save(&wf).unwrap();
        assert_eq!(
            store.publish_checked(&checked, &tests, &[], 2).unwrap(),
            CheckedPublish::Changed {
                draft: true,
                tests: false
            }
        );
        // A test edited (the draft as checked again).
        store.save(&checked).unwrap();
        store
            .save_case(&StoredCase {
                updated_at: 2,
                ..case.clone()
            })
            .unwrap();
        assert_eq!(
            store.publish_checked(&checked, &tests, &[], 3).unwrap(),
            CheckedPublish::Changed {
                draft: false,
                tests: true
            }
        );
        // Nothing was written: revision 1 is still active, and its cursor.
        let active = store.published("w").unwrap().unwrap();
        assert_eq!(active.revision_id, first.id);
        assert_eq!(store.revisions("w").unwrap().len(), 1);
        assert_eq!(store.trigger_cursor("w", "tick").unwrap(), Some(1));

        // What's there now, checked: it publishes.
        let tests = store.cases("w").unwrap();
        let CheckedPublish::Published(second) = store
            .publish_checked(&checked, &tests, &["tick".into()], 4)
            .unwrap()
        else {
            panic!("didn't publish")
        };
        assert_eq!(second.number, 2);
        assert_eq!(
            store.published("w").unwrap().unwrap().revision_id,
            second.id
        );
    }

    #[test]
    fn revisions_cannot_be_changed() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        let rev = store.publish(&wf, &[], 1).unwrap();
        let changed = store.conn.execute(
            "UPDATE workflow_revisions SET name = 'x' WHERE id = ?1",
            [&rev.id],
        );
        assert!(changed.unwrap_err().to_string().contains("immutable"));
    }

    /// The revision and the pointer are one transaction: when the second
    /// write fails, the first is rolled back too.
    #[test]
    fn a_failed_publish_keeps_the_previous_revision() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        let first = store.publish(&wf, &["tick".into()], 1).unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER no_publish BEFORE UPDATE ON published
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        assert!(store.publish(&wf, &["tick".into()], 2).is_err());
        assert_eq!(store.revisions("w").unwrap().len(), 1);
        assert_eq!(store.published("w").unwrap().unwrap().revision_id, first.id);
    }

    #[test]
    fn admitting_pins_the_revision_and_moves_the_cursor_together() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        assert_eq!(
            store.admit(&tick("w", 60_000)).unwrap(),
            Admitted::NotPublished
        );
        assert!(store.queue(None).unwrap().is_empty());

        let rev = store.publish(&wf, &["tick".into()], 0).unwrap();
        let Admitted::Queued {
            run_id,
            revision_id,
        } = store.admit(&tick("w", 60_000)).unwrap()
        else {
            panic!("not queued")
        };
        assert_eq!(revision_id, rev.id);
        assert_eq!(store.trigger_cursor("w", "tick").unwrap(), Some(60_000));
        let queued = store.queued_run(&run_id).unwrap().unwrap();
        assert_eq!(queued.state, QueueState::Queued);
        assert_eq!(queued.scheduled_at, Some(60_000));

        // Still queued: the next time folds into it, and the cursor moves.
        assert_eq!(
            store.admit(&tick("w", 120_000)).unwrap(),
            Admitted::Coalesced {
                run_id: run_id.clone()
            }
        );
        assert_eq!(store.trigger_cursor("w", "tick").unwrap(), Some(120_000));
        assert_eq!(store.queue(Some("w")).unwrap().len(), 1);

        // Claimed once, by one runner.
        let claimed = store.claim_next("r1").unwrap().unwrap();
        assert_eq!(
            (claimed.run_id.as_str(), claimed.state),
            (run_id.as_str(), QueueState::Running)
        );
        assert_eq!(store.claim_next("r2").unwrap(), None);
        store.finish_queued(&run_id).unwrap();
        assert_eq!(
            store.queued_run(&run_id).unwrap().unwrap().state,
            QueueState::Done
        );
    }

    #[test]
    fn recovery_interrupts_claimed_runs_and_keeps_queued_ones() {
        let store = Store::open_in_memory().unwrap();
        let a = scheduled(&store, "a");
        let b = scheduled(&store, "b");
        store.publish(&a, &["tick".into()], 0).unwrap();
        store.publish(&b, &["tick".into()], 0).unwrap();
        let Admitted::Queued {
            run_id: claimed, ..
        } = store.admit(&tick("a", 60_000)).unwrap()
        else {
            panic!()
        };
        store.claim_next("r").unwrap().unwrap();
        let Admitted::Queued { run_id: queued, .. } = store.admit(&tick("b", 60_000)).unwrap()
        else {
            panic!()
        };
        let recovered = store.recover_queue().unwrap();
        assert_eq!(recovered.interrupted, std::slice::from_ref(&claimed));
        assert_eq!(recovered.queued, [queued]);
        // It had no record yet: one is written from its revision.
        let record = store.load_run(&claimed).unwrap();
        assert_eq!(record.status, RunStatus::Interrupted);
        assert_eq!(record.error.as_deref(), Some(INTERRUPTED));
        assert_eq!(record.workflow.nodes.len(), 2);
        assert_eq!(record.trigger.unwrap().node, "tick");
        assert_eq!(
            store.list_runs("a").unwrap()[0].status,
            RunStatus::Interrupted
        );
        // Queue runs are the runner's to recover, not the editor's.
        let mut running = store.load_run(&claimed).unwrap();
        running.status = RunStatus::Running;
        store.save_run(&running).unwrap();
        assert!(store.unfinished_runs().unwrap().is_empty());
    }

    /// Phase 4: each delivery is its own run, stored with its event,
    /// until the routine has `capacity` runs queued or going; then it is
    /// refused (nothing written) until one finishes.
    #[test]
    fn deliveries_queue_up_to_capacity() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        store.publish(&wf, &[], 0).unwrap();
        let queued = |n| match store.admit(&delivery("w", n, 2)).unwrap() {
            Admitted::Queued { run_id, .. } => run_id,
            other => panic!("not queued: {other:?}"),
        };
        let first = queued(1);
        let second = queued(2);
        assert_ne!(first, second, "deliveries don't coalesce");
        assert_eq!(
            store.queued_run(&second).unwrap().unwrap().input,
            json!({ "body": { "n": 2 } })
        );
        assert_eq!(
            store.admit(&delivery("w", 3, 2)).unwrap(),
            Admitted::Full { waiting: 2 }
        );
        assert_eq!(store.queue(Some("w")).unwrap().len(), 2);
        // A schedule still folds in (or queues) whatever the capacity.
        assert!(matches!(
            store.admit(&tick("w", 60_000)).unwrap(),
            Admitted::Queued { .. }
        ));
        // Running still counts; finished doesn't.
        let claimed = store.claim_next("r").unwrap().unwrap();
        assert_eq!(claimed.run_id, first);
        assert!(matches!(
            store.admit(&delivery("w", 4, 3)).unwrap(),
            Admitted::Full { waiting: 3 }
        ));
        store.finish_queued(&first).unwrap();
        assert!(matches!(
            store.admit(&delivery("w", 5, 3)).unwrap(),
            Admitted::Queued { .. }
        ));
    }

    /// Finished queue rows go when their run leaves History; queued and
    /// running ones never do.
    #[test]
    fn the_queue_is_pruned_with_history() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        store.publish(&wf, &[], 0).unwrap();
        let record = |id: &str, at: i64| RunRecord {
            id: id.into(),
            workflow_id: "w".into(),
            started_at: at,
            duration_ms: 1,
            status: RunStatus::Succeeded,
            error: None,
            input: Value::Null,
            from_node: None,
            trigger: None,
            workflow: wf.clone(),
            nodes: Default::default(),
            waits: Vec::new(),
        };
        let admit = |n| match store.admit(&delivery("w", n, usize::MAX)).unwrap() {
            Admitted::Queued { run_id, .. } => run_id,
            other => panic!("{other:?}"),
        };
        // One finished run, one interrupted, one going, one queued.
        let done = admit(1);
        store.claim_next("r").unwrap();
        store.save_run(&record(&done, 1)).unwrap();
        store.finish_queued(&done).unwrap();
        let cut = admit(2);
        store.claim_next("r").unwrap();
        store.recover_queue().unwrap();
        let going = admit(3);
        store.claim_next("r").unwrap();
        let waiting = admit(4);
        assert_eq!(store.prune_queue("w").unwrap(), 0, "all in History");

        // Enough newer runs (from the editor) push both finished ones out
        // of History, and their queue rows with them.
        for i in 0..crate::RUNS_KEPT {
            store
                .save_run(&record(
                    &format!("editor-{i}"),
                    now_ms() + 60_000 + i as i64,
                ))
                .unwrap();
        }
        assert!(store.load_run(&done).is_err());
        assert_eq!(store.queued_run(&done).unwrap(), None);
        assert_eq!(store.queued_run(&cut).unwrap(), None);
        let left: Vec<String> = store
            .queue(Some("w"))
            .unwrap()
            .into_iter()
            .map(|q| q.run_id)
            .collect();
        assert_eq!(left, [going, waiting]);
    }

    #[test]
    fn deleting_a_workflow_drops_its_revisions_and_queue() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        store.publish(&wf, &["tick".into()], 0).unwrap();
        store.admit(&tick("w", 60_000)).unwrap();
        store.delete("w").unwrap();
        assert_eq!(store.published("w").unwrap(), None);
        assert!(store.revisions("w").unwrap().is_empty());
        assert!(store.queue(None).unwrap().is_empty());
        assert_eq!(store.trigger_cursor("w", "tick").unwrap(), None);
    }

    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn keyed(workflow_id: &str, binding: &str, id: &str, capacity: usize) -> Admission {
        delivery(workflow_id, 0, capacity).keyed(Some(DeliveryKey {
            binding: binding.into(),
            id: id.into(),
            window_ms: DAY,
        }))
    }

    fn queued(admitted: Admitted) -> String {
        match admitted {
            Admitted::Queued { run_id, .. } => run_id,
            other => panic!("not queued: {other:?}"),
        }
    }

    /// Phase 5: a delivery id seen before on the same binding is the same
    /// delivery, whatever else has happened since: the original run, with
    /// its revision, and nothing written. Another binding or id is new.
    #[test]
    fn a_retried_delivery_gets_its_first_run_back() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        let first_rev = store.publish(&wf, &[], 0).unwrap();
        let first = queued(store.admit(&keyed("w", "hooks", "d-1", 1)).unwrap());
        let duplicate = Admitted::Duplicate {
            run_id: first.clone(),
            revision_id: first_rev.id.clone(),
        };
        assert_eq!(
            store.admit(&keyed("w", "hooks", "d-1", 1)).unwrap(),
            duplicate
        );
        // Looked up before capacity: the queue is full (1), still the run.
        assert_eq!(
            store.admit(&keyed("w", "hooks", "d-2", 1)).unwrap(),
            Admitted::Full { waiting: 1 }
        );
        // Republished: the key still names the first run and revision.
        store.publish(&wf, &[], 1).unwrap();
        assert_eq!(
            store.admit(&keyed("w", "hooks", "d-1", 1)).unwrap(),
            duplicate
        );
        // And before the pause check too.
        store.set_paused("w", true, 2).unwrap();
        assert_eq!(
            store.admit(&keyed("w", "hooks", "d-1", 1)).unwrap(),
            duplicate
        );
        assert_eq!(
            store.admit(&keyed("w", "hooks", "d-2", 1)).unwrap(),
            Admitted::Paused
        );
        store.set_paused("w", false, 3).unwrap();
        assert_eq!(store.queue(Some("w")).unwrap().len(), 1);

        // Another binding, or a delivery without an id, is its own run.
        store.finish_queued(&first).unwrap();
        let other = queued(store.admit(&keyed("w", "other", "d-1", 9)).unwrap());
        assert_ne!(other, first);
        let unkeyed = queued(store.admit(&delivery("w", 1, 9)).unwrap());
        assert_ne!(unkeyed, first);
    }

    /// A key is remembered for its window, then forgotten: the same id
    /// later is a new delivery.
    #[test]
    fn delivery_keys_expire_after_their_window() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        store.publish(&wf, &[], 0).unwrap();
        let first = queued(store.admit(&keyed("w", "hooks", "d-1", 9)).unwrap());
        let age = |by: i64| {
            store
                .conn
                .execute(
                    "UPDATE delivery_keys SET received_at = received_at - ?1",
                    [by],
                )
                .unwrap()
        };
        // Just inside the window: still the same delivery.
        age(DAY - 60_000);
        assert!(matches!(
            store.admit(&keyed("w", "hooks", "d-1", 9)).unwrap(),
            Admitted::Duplicate { run_id, .. } if run_id == first
        ));
        // Past it: a new run, and the key now names that one.
        age(120_000);
        let second = queued(store.admit(&keyed("w", "hooks", "d-1", 9)).unwrap());
        assert_ne!(second, first);
        let keys: i64 = store
            .conn
            .query_row("SELECT count(*) FROM delivery_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(keys, 1);
        assert!(matches!(
            store.admit(&keyed("w", "hooks", "d-1", 9)).unwrap(),
            Admitted::Duplicate { run_id, .. } if run_id == second
        ));
    }

    /// Keys outlive History and the queue's pruning: a retry still finds
    /// its run's id after the run has left both.
    #[test]
    fn delivery_keys_survive_history_and_queue_pruning() {
        let store = Store::open_in_memory().unwrap();
        let wf = scheduled(&store, "w");
        let rev = store.publish(&wf, &[], 0).unwrap();
        let first = queued(store.admit(&keyed("w", "hooks", "d-1", 9)).unwrap());
        let record = |id: &str, at: i64| RunRecord {
            id: id.into(),
            workflow_id: "w".into(),
            started_at: at,
            duration_ms: 1,
            status: RunStatus::Succeeded,
            error: None,
            input: Value::Null,
            from_node: None,
            trigger: None,
            workflow: wf.clone(),
            nodes: Default::default(),
            waits: Vec::new(),
        };
        store.claim_next("r").unwrap().unwrap();
        store.save_run(&record(&first, 1)).unwrap();
        store.finish_queued(&first).unwrap();
        for i in 0..crate::RUNS_KEPT {
            let at = now_ms() + 60_000 + i as i64;
            store.save_run(&record(&format!("editor-{i}"), at)).unwrap();
        }
        assert!(store.load_run(&first).is_err(), "pruned from History");
        assert_eq!(store.queued_run(&first).unwrap(), None, "and the queue");
        assert_eq!(
            store.admit(&keyed("w", "hooks", "d-1", 9)).unwrap(),
            Admitted::Duplicate {
                run_id: first,
                revision_id: rev.id
            }
        );
        // Deleting the workflow drops them.
        store.delete("w").unwrap();
        let keys: i64 = store
            .conn
            .query_row("SELECT count(*) FROM delivery_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(keys, 0);
    }

    /// Copies of one delivery admitted at once, each through its own
    /// connection to the same file (as separate processes would): exactly
    /// one run is queued, and every copy gets its id.
    #[test]
    fn concurrent_copies_of_a_delivery_queue_one_run() {
        let dir = std::env::temp_dir().join(format!("flow-store-dedup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("minicoder.db");
        let store = Store::open(&path).unwrap();
        let wf = scheduled(&store, "w");
        store.publish(&wf, &[], 0).unwrap();
        const COPIES: usize = 8;
        let start = std::sync::Arc::new(std::sync::Barrier::new(COPIES));
        let threads: Vec<_> = (0..COPIES)
            .map(|_| {
                let (path, start) = (path.clone(), start.clone());
                std::thread::spawn(move || {
                    let store = Store::open(&path).unwrap();
                    start.wait();
                    store.admit(&keyed("w", "hooks", "same", 2)).unwrap()
                })
            })
            .collect();
        let answers: Vec<Admitted> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let ids: std::collections::HashSet<String> = answers
            .iter()
            .map(|a| match a {
                Admitted::Queued { run_id, .. } | Admitted::Duplicate { run_id, .. } => {
                    run_id.clone()
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(ids.len(), 1, "{answers:?}");
        let fresh = answers
            .iter()
            .filter(|a| matches!(a, Admitted::Queued { .. }))
            .count();
        assert_eq!(fresh, 1);
        assert_eq!(store.queue(Some("w")).unwrap().len(), 1);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_runner_lock_per_folder() {
        let dir = std::env::temp_dir().join(format!("flow-store-lock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let held = RunnerLock::acquire(&dir).unwrap();
        assert!(RunnerLock::acquire(&dir).is_err());
        drop(held);
        let again = RunnerLock::acquire(&dir);
        assert!(again.is_ok());
        drop(again);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
