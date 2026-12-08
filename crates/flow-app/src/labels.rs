//! Approving the labels a digest suggested (docs/GITHUB-ISSUES-DIGEST-PLAN.md,
//! Phase 4). A published routine's **Suggest labels** step saves its
//! proposals with the run ([`crate::db`]); here the author approves or
//! skips each one.
//!
//! - **Skip** settles the proposal and never touches GitHub.
//! - **Approve** moves it to `approved` (only from `pending`, before its
//!   expiry, or from `failed` to retry), then to `applying`, rechecks the
//!   issue on GitHub (still the same issue, still in the repository, still
//!   open, label not there yet) and adds that one label to that one issue.
//!   The answer settles it: `applied`, `already`, `closed`, `gone`, or
//!   `failed` (which can be approved again).
//!
//! Every move is a conditional update in the store, so a second click, a
//! second window or a second process finds the proposal moved and changes
//! nothing. A proposal left `approved` or `applying` (the process stopped
//! before GitHub's answer was recorded) is settled by [`Labels::recover`],
//! which checks GitHub first: if the label is there it records that, and
//! only adds it if it's still missing. **History** shows each proposal's
//! outcome on the run that suggested it.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use flow_nodes::nodes::github::{LabelResult, Labeler};
pub use flow_store::labels::{InboxLabel, LabelProposal};
use serde::Serialize;
use ts_rs::TS;

use crate::db::{AppResult, Db};

/// Proposals listed per workflow.
const LISTED: usize = 50;

/// Approves, skips and applies label proposals. Cheap to clone.
#[derive(Clone)]
pub struct Labels {
    db: Db,
    labeler: Labeler,
    /// Proposals this process is applying now; [`Labels::recover`] leaves
    /// them alone.
    inflight: Arc<Mutex<HashSet<String>>>,
    /// Tests: stop right after GitHub answers a write, as if the process
    /// died before recording it.
    stop_after_write: Arc<AtomicBool>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

/// Proposals per **Inbox** page, unless the caller asks for another size.
pub const INBOX_PAGE: usize = 25;
/// The most an **Inbox** page holds.
const INBOX_MAX: usize = 200;

/// One page of **Inbox** (docs/ROUTINE-INBOX-PLAN.md, Phase 1): pending
/// label suggestions from every routine, soonest to expire first.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InboxPage {
    /// Failures that need a person (open groups, latest first), on the
    /// first page only: there are few, one per routine and connection.
    pub failures: Vec<flow_store::failures::FailureGroup>,
    /// Conversations that may need a reply (open review items, newest
    /// question first), on the first page only: one per routine and
    /// conversation.
    pub replies: Vec<flow_store::replies::ReplyItem>,
    /// Notion pages a rule flagged (open review items, latest raise
    /// first), on the first page only: one per routine and page.
    pub pages: Vec<flow_store::page_items::PageItem>,
    /// Email in the outbox a person needs to see (docs/EMAIL-CONNECTOR-PLAN.md,
    /// Phase 5): replies waiting for approval, failed or uncertain sends,
    /// and those on their way. On the first page only.
    pub emails: Vec<flow_store::outbox::OutboxEmail>,
    pub items: Vec<InboxLabel>,
    /// How many are waiting across every page, failures included: the
    /// sidebar's count.
    pub total: usize,
    /// Where the next page starts, if there may be one.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// A decision on one proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Skip,
}

impl Labels {
    pub fn new(db: Db, labeler: Labeler) -> Self {
        Self {
            db,
            labeler,
            inflight: Arc::default(),
            stop_after_write: Arc::default(),
            clock: Arc::new(flow_nodes::now_ms),
        }
    }

    /// Tests: the time, in ms since the epoch.
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    /// Tests: the next write stops after GitHub answers, before the answer
    /// is recorded, as if the process had died there.
    pub fn stop_after_next_write(&self) {
        self.stop_after_write.store(true, Ordering::SeqCst);
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    /// A workflow's proposals, newest first. Expires the pending ones past
    /// their time and settles any a stopped process left unsettled.
    pub async fn list(&self, workflow_id: &str) -> AppResult<Vec<LabelProposal>> {
        let id = workflow_id.to_string();
        let now = self.now();
        self.db.call(move |s| s.expire_labels(&id, now)).await?;
        self.recover_where(|p| p.workflow_id == workflow_id).await?;
        let id = workflow_id.to_string();
        self.db.call(move |s| s.label_proposals(&id, LISTED)).await
    }

    /// One page of **Inbox**: every routine's pending suggestions after
    /// `after` (a previous page's `next`), at most `limit`. Expires those
    /// past their time and settles any a stopped process left unsettled
    /// first, so the count and the list only hold what can be decided.
    pub async fn inbox(&self, after: Option<&str>, limit: usize) -> AppResult<InboxPage> {
        let cursor = match after {
            None | Some("") => None,
            Some(text) => {
                let (at, id) = text
                    .split_once(':')
                    .and_then(|(at, id)| Some((at.parse::<i64>().ok()?, id)))
                    .ok_or_else(|| format!("`{text}` isn't an Inbox page"))?;
                Some(flow_store::labels::InboxCursor {
                    expires_at: at,
                    id: id.to_string(),
                })
            }
        };
        let limit = limit.clamp(1, INBOX_MAX);
        let now = self.now();
        self.db.call(move |s| s.expire_all_labels(now)).await?;
        self.recover().await?;
        let first = cursor.is_none();
        let (page, failures, replies, pages) = self
            .db
            .call(move |s| {
                Ok((
                    s.pending_labels(cursor.as_ref(), limit, now)?,
                    s.open_failures()?,
                    s.open_replies()?,
                    s.open_page_items()?,
                ))
            })
            .await?;
        let next = (page.items.len() == limit)
            .then(|| page.items.last())
            .flatten()
            .map(|last| format!("{}:{}", last.proposal.expires_at, last.proposal.id));
        Ok(InboxPage {
            total: page.total + failures.len() + replies.len() + pages.len(),
            failures: if first { failures } else { Vec::new() },
            replies: if first { replies } else { Vec::new() },
            pages: if first { pages } else { Vec::new() },
            emails: Vec::new(),
            items: page.items,
            next,
        })
    }

    /// Settles every proposal a stopped process left approved or applying,
    /// checking GitHub first. Returns them as settled (or still unsettled
    /// if GitHub couldn't be asked).
    pub async fn recover(&self) -> AppResult<Vec<LabelProposal>> {
        self.recover_where(|_| true).await
    }

    async fn recover_where(
        &self,
        which: impl Fn(&LabelProposal) -> bool,
    ) -> AppResult<Vec<LabelProposal>> {
        let unsettled = self.db.call(|s| s.unsettled_labels()).await?;
        let mut out = Vec::new();
        for p in unsettled.into_iter().filter(|p| which(p)) {
            if self.busy(&p.id) {
                continue;
            }
            out.push(self.settle(p).await?);
        }
        Ok(out)
    }

    /// Approves or skips proposal `id`. Deciding again (a second click)
    /// changes nothing and returns the proposal as it is.
    pub async fn decide(&self, id: &str, decision: Decision) -> AppResult<LabelProposal> {
        let p = self.load(id).await?;
        let now = self.now();
        match decision {
            Decision::Skip => {
                let key = id.to_string();
                self.db
                    .call(move |s| {
                        s.move_label(
                            &key,
                            &["pending"],
                            "skipped",
                            Some("Skipped; nothing changed on GitHub."),
                            now,
                        )
                    })
                    .await?;
            }
            Decision::Approve => {
                let key = id.to_string();
                let moved = self
                    .db
                    .call(move |s| {
                        s.move_label(&key, &["pending", "failed"], "approved", None, now)
                    })
                    .await?;
                if moved {
                    let approved = self.load(id).await?;
                    return self.settle(approved).await;
                }
            }
        }
        let wf = p.workflow_id.clone();
        self.db.call(move |s| s.expire_labels(&wf, now)).await?;
        let now_p = self.load(id).await?;
        if now_p.state == "expired" && decision == Decision::Approve {
            return Err(format!(
                "this suggestion expired before it was approved; nothing changed on GitHub (Add `{}` to #{})",
                now_p.label, now_p.number
            ));
        }
        Ok(now_p)
    }

    async fn load(&self, id: &str) -> AppResult<LabelProposal> {
        let key = id.to_string();
        self.db
            .call(move |s| s.label_proposal(&key))
            .await?
            .ok_or_else(|| format!("there's no label suggestion `{id}`"))
    }

    fn busy(&self, id: &str) -> bool {
        self.inflight
            .lock()
            .map(|set| set.contains(id))
            .unwrap_or(true)
    }

    /// Takes an approved or applying proposal to a settled state (or
    /// `failed`), at most once at a time in this process.
    async fn settle(&self, p: LabelProposal) -> AppResult<LabelProposal> {
        {
            let Ok(mut set) = self.inflight.lock() else {
                return Ok(p);
            };
            if !set.insert(p.id.clone()) {
                return Ok(p);
            }
        }
        let result = self.settle_inner(&p).await;
        if let Ok(mut set) = self.inflight.lock() {
            set.remove(&p.id);
        }
        result
    }

    async fn settle_inner(&self, p: &LabelProposal) -> AppResult<LabelProposal> {
        let id = p.id.clone();
        let now = self.now();
        let resumed = p.state == "applying";
        if !resumed {
            let key = id.clone();
            let moved = self
                .db
                .call(move |s| s.move_label(&key, &["approved"], "applying", None, now))
                .await?;
            if !moved {
                return self.load(&id).await;
            }
        } else {
            // Cut off mid-change: look before writing again.
            let seen = self
                .labeler
                .ensure(
                    &p.connection,
                    &p.repository,
                    p.number,
                    p.issue_id,
                    &p.label,
                    false,
                )
                .await;
            if seen != LabelResult::Missing {
                return self.record(p, seen, true).await;
            }
        }
        let result = self
            .labeler
            .ensure(
                &p.connection,
                &p.repository,
                p.number,
                p.issue_id,
                &p.label,
                true,
            )
            .await;
        if self.stop_after_write.swap(false, Ordering::SeqCst) {
            return self.load(&id).await;
        }
        self.record(p, result, false).await
    }

    async fn record(
        &self,
        p: &LabelProposal,
        result: LabelResult,
        after_stop: bool,
    ) -> AppResult<LabelProposal> {
        let (label, n) = (&p.label, p.number);
        let checked = if after_stop {
            " (checked on GitHub after the change was cut off)"
        } else {
            ""
        };
        let (state, outcome) = match result {
            LabelResult::Applied => ("applied", format!("Added `{label}` to #{n}.")),
            LabelResult::Already if after_stop => {
                ("applied", format!("#{n} has `{label}`{checked}."))
            }
            LabelResult::Already => (
                "already",
                format!("#{n} already had `{label}`; nothing changed."),
            ),
            LabelResult::Closed => (
                "closed",
                format!("#{n} was closed since; `{label}` wasn't added{checked}."),
            ),
            LabelResult::Gone(why) => ("gone", format!("{why}; nothing changed{checked}.")),
            LabelResult::Missing => (
                "failed",
                format!("#{n} doesn't have `{label}` yet. Approve again to add it."),
            ),
            LabelResult::Failed(why) if after_stop => {
                // Couldn't look: stay applying, and look again later.
                let _ = why;
                return self.load(&p.id).await;
            }
            LabelResult::Failed(why) => (
                "failed",
                format!("Couldn't add `{label}` to #{n}: {why}. Approve again to retry."),
            ),
        };
        let (id, now) = (p.id.clone(), self.now());
        self.db
            .call(move |s| s.move_label(&id, &["applying"], state, Some(&outcome), now))
            .await?;
        self.load(&p.id).await
    }
}
