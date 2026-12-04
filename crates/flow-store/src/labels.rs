//! Label proposals (docs/GITHUB-ISSUES-DIGEST-PLAN.md, Phase 4): a label a
//! digest suggested for one issue, waiting for the author to approve or
//! skip it. A proposal is saved with its run (see
//! [`Store::save_run_digest`]) and bound to the repository, the issue's id,
//! the label and an expiry. Its state only moves forward:
//!
//! ```text
//! pending ─┬─ skipped | expired | superseded
//!          └─ approved ── applying ─┬─ applied | already | closed | gone
//!                                   └─ failed ── (approve again) ── approved
//! ```
//!
//! Each step is a conditional update, so two clicks (or two processes)
//! can't both move a proposal, and one approval writes to GitHub at most
//! once per attempt. A proposal left in `applying` (the process stopped
//! between asking GitHub and recording the answer) is settled by checking
//! GitHub ([`Store::applying_labels`]).

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use ts_rs::TS;

use crate::{Result, Store};

/// Schema 13: label proposals.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE label_proposals (
        id           TEXT PRIMARY KEY,
        workflow_id  TEXT NOT NULL,
        run_id       TEXT NOT NULL,
        node_id      TEXT NOT NULL,
        connection   TEXT NOT NULL,
        repository   TEXT NOT NULL,
        issue_id     INTEGER NOT NULL,
        number       INTEGER NOT NULL,
        title        TEXT NOT NULL,
        url          TEXT NOT NULL,
        label        TEXT NOT NULL,
        reason       TEXT NOT NULL,
        created_at   INTEGER NOT NULL,
        expires_at   INTEGER NOT NULL,
        state        TEXT NOT NULL,
        decided_at   INTEGER,
        outcome      TEXT,
        UNIQUE (run_id, node_id, issue_id, label)
    );
    CREATE INDEX label_proposals_by_workflow ON label_proposals (workflow_id, created_at DESC);
    CREATE INDEX label_proposals_by_run ON label_proposals (run_id);";

/// One suggested label for one issue.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LabelProposal {
    pub id: String,
    pub workflow_id: String,
    /// The digest run that suggested it.
    pub run_id: String,
    pub node_id: String,
    /// The connection the label is written with, by name.
    pub connection: String,
    /// `owner/name`.
    pub repository: String,
    /// GitHub's id for the issue: a number that's reused after a transfer
    /// doesn't match it.
    #[ts(type = "number")]
    pub issue_id: i64,
    #[ts(type = "number")]
    pub number: i64,
    pub title: String,
    pub url: String,
    pub label: String,
    pub reason: String,
    #[ts(type = "number")]
    pub created_at: i64,
    /// After this (ms since the epoch) it can't be approved.
    #[ts(type = "number")]
    pub expires_at: i64,
    /// `pending`, `skipped`, `expired`, `superseded`, `approved`,
    /// `applying`, `applied`, `already`, `closed`, `gone` or `failed`.
    pub state: String,
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<i64>,
    /// What happened, in a sentence.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

/// A pending proposal as **Inbox** lists it: with the routine that made it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InboxLabel {
    #[serde(flatten)]
    pub proposal: LabelProposal,
    /// The routine's (workflow's) name now.
    pub routine: String,
}

/// Where a page of **Inbox** starts: after this proposal, in the order
/// [`Store::pending_labels`] lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxCursor {
    pub expires_at: i64,
    pub id: String,
}

/// One page of **Inbox**, and how many are pending across every page.
#[derive(Debug, Clone, PartialEq)]
pub struct InboxPage {
    pub items: Vec<InboxLabel>,
    pub total: usize,
}

/// What a run proposes, before it's saved.
#[derive(Debug, Clone, PartialEq)]
pub struct NewProposal {
    pub workflow_id: String,
    pub node_id: String,
    pub connection: String,
    pub repository: String,
    pub issue_id: i64,
    pub number: i64,
    pub title: String,
    pub url: String,
    pub label: String,
    pub reason: String,
    pub expires_at: i64,
}

/// States a proposal doesn't leave.
pub const SETTLED: &[&str] = &[
    "skipped",
    "expired",
    "superseded",
    "applied",
    "already",
    "closed",
    "gone",
];

const COLUMNS: &str = "id, workflow_id, run_id, node_id, connection, repository, issue_id,
    number, title, url, label, reason, created_at, expires_at, state, decided_at, outcome";

fn row(r: &Row) -> rusqlite::Result<LabelProposal> {
    Ok(LabelProposal {
        id: r.get(0)?,
        workflow_id: r.get(1)?,
        run_id: r.get(2)?,
        node_id: r.get(3)?,
        connection: r.get(4)?,
        repository: r.get(5)?,
        issue_id: r.get(6)?,
        number: r.get(7)?,
        title: r.get(8)?,
        url: r.get(9)?,
        label: r.get(10)?,
        reason: r.get(11)?,
        created_at: r.get(12)?,
        expires_at: r.get(13)?,
        state: r.get(14)?,
        decided_at: r.get(15)?,
        outcome: r.get(16)?,
    })
}

/// Inserts a run's proposals in `tx`. An earlier proposal for the same
/// issue and label that's still pending is superseded: only the newest
/// one can be approved.
pub(crate) fn insert(
    conn: &rusqlite::Connection,
    run_id: &str,
    proposals: &[NewProposal],
    now: i64,
) -> Result<()> {
    for p in proposals {
        conn.execute(
            "UPDATE label_proposals
             SET state = 'superseded', decided_at = ?5,
                 outcome = 'A newer digest suggested it again.'
             WHERE workflow_id = ?1 AND repository = ?2 AND issue_id = ?3 AND label = ?4
               AND state = 'pending'",
            params![p.workflow_id, p.repository, p.issue_id, p.label, now],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO label_proposals
               (id, workflow_id, run_id, node_id, connection, repository, issue_id, number,
                title, url, label, reason, created_at, expires_at, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'pending')",
            params![
                uuid::Uuid::new_v4().to_string(),
                p.workflow_id,
                run_id,
                p.node_id,
                p.connection,
                p.repository,
                p.issue_id,
                p.number,
                p.title,
                p.url,
                p.label,
                p.reason,
                now,
                p.expires_at,
            ],
        )?;
    }
    Ok(())
}

impl Store {
    pub fn label_proposal(&self, id: &str) -> Result<Option<LabelProposal>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM label_proposals WHERE id = ?1"),
                [id],
                row,
            )
            .optional()?)
    }

    /// A workflow's proposals, newest first, at most `limit`.
    pub fn label_proposals(&self, workflow_id: &str, limit: usize) -> Result<Vec<LabelProposal>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM label_proposals WHERE workflow_id = ?1
             ORDER BY created_at DESC, number, label LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![workflow_id, limit as i64], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One page of the pending proposals of every routine, for **Inbox**:
    /// soonest to expire first (then by id, so the order is stable), after
    /// `after`, at most `limit`, with the number pending across all pages.
    /// Proposals past their expiry at `now` are neither listed nor counted,
    /// and neither are those of a deleted workflow. One query, so the page
    /// and the count agree.
    pub fn pending_labels(
        &self,
        after: Option<&InboxCursor>,
        limit: usize,
        now: i64,
    ) -> Result<InboxPage> {
        let columns = COLUMNS
            .split(',')
            .map(|c| format!("p.{}", c.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {columns}, w.name,
                    (SELECT COUNT(*) FROM label_proposals c JOIN workflows cw ON cw.id = c.workflow_id
                     WHERE c.state = 'pending' AND c.expires_at > ?1)
             FROM label_proposals p JOIN workflows w ON w.id = p.workflow_id
             WHERE p.state = 'pending' AND p.expires_at > ?1
               AND (?2 IS NULL OR p.expires_at > ?2 OR (p.expires_at = ?2 AND p.id > ?3))
             ORDER BY p.expires_at, p.id
             LIMIT ?4"
        ))?;
        let mut total = None;
        let rows = stmt.query_map(
            params![
                now,
                after.map(|c| c.expires_at),
                after.map(|c| c.id.as_str()),
                limit as i64
            ],
            |r| {
                Ok((
                    InboxLabel {
                        proposal: row(r)?,
                        routine: r.get(17)?,
                    },
                    r.get::<_, i64>(18)?,
                ))
            },
        )?;
        let mut items = Vec::new();
        for item in rows {
            let (item, count) = item?;
            total = Some(count);
            items.push(item);
        }
        let total = match total {
            Some(n) => n,
            // An empty page (past the end) still says how many there are.
            None => self.conn.query_row(
                "SELECT COUNT(*) FROM label_proposals c JOIN workflows cw ON cw.id = c.workflow_id
                 WHERE c.state = 'pending' AND c.expires_at > ?1",
                [now],
                |r| r.get(0),
            )?,
        };
        Ok(InboxPage {
            items,
            total: total as usize,
        })
    }

    /// The proposals runs made, for **History**.
    pub fn label_proposals_of(&self, run_ids: &[String]) -> Result<Vec<LabelProposal>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM label_proposals WHERE run_id = ?1 ORDER BY number, label"
        ))?;
        let mut out = Vec::new();
        for id in run_ids {
            for p in stmt.query_map([id], row)? {
                out.push(p?);
            }
        }
        Ok(out)
    }

    /// Moves a proposal from one of `from` to `to`, recording when and
    /// why. Returns whether it moved: false if another decision got there
    /// first, it settled, or (for a pending one) it has expired.
    pub fn move_label(
        &self,
        id: &str,
        from: &[&str],
        to: &str,
        outcome: Option<&str>,
        now: i64,
    ) -> Result<bool> {
        let states = from
            .iter()
            .map(|s| format!("'{}'", s.replace('\'', "")))
            .collect::<Vec<_>>()
            .join(", ");
        // A pending proposal past its expiry can't be decided; one already
        // approved can still be applied or settled.
        let changed = self.conn.execute(
            &format!(
                "UPDATE label_proposals
                 SET state = ?2, decided_at = COALESCE(?4, decided_at), outcome = ?3
                 WHERE id = ?1 AND state IN ({states})
                   AND (state != 'pending' OR expires_at > ?5)"
            ),
            params![
                id,
                to,
                outcome,
                (from.contains(&"pending") || from.contains(&"failed")).then_some(now),
                now
            ],
        )?;
        Ok(changed == 1)
    }

    /// Marks a workflow's pending proposals past their expiry as expired.
    pub fn expire_labels(&self, workflow_id: &str, now: i64) -> Result<usize> {
        self.expire_where(Some(workflow_id), now)
    }

    /// Marks every routine's pending proposals past their expiry as
    /// expired (for **Inbox**).
    pub fn expire_all_labels(&self, now: i64) -> Result<usize> {
        self.expire_where(None, now)
    }

    fn expire_where(&self, workflow_id: Option<&str>, now: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE label_proposals
             SET state = 'expired', decided_at = expires_at,
                 outcome = 'Not decided before it expired; nothing changed on GitHub.'
             WHERE (?1 IS NULL OR workflow_id = ?1) AND state = 'pending' AND expires_at <= ?2",
            params![workflow_id, now],
        )?)
    }

    /// Proposals approved but not settled: approved and never started, or
    /// cut off while GitHub was being asked.
    pub fn unsettled_labels(&self) -> Result<Vec<LabelProposal>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM label_proposals WHERE state IN ('approved', 'applying')
             ORDER BY decided_at"
        ))?;
        let rows = stmt.query_map([], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal(issue_id: i64, label: &str) -> NewProposal {
        NewProposal {
            workflow_id: "wf".into(),
            node_id: "labels".into(),
            connection: "github".into(),
            repository: "octo/app".into(),
            issue_id,
            number: issue_id - 9000,
            title: "Export crashes".into(),
            url: "https://github.com/octo/app/issues/12".into(),
            label: label.into(),
            reason: "it stopped working".into(),
            expires_at: 1_000,
        }
    }

    #[test]
    fn a_proposal_moves_forward_once() {
        let store = Store::open_in_memory().unwrap();
        insert(&store.conn, "r1", &[proposal(9012, "bug")], 10).unwrap();
        let p = store.label_proposals("wf", 10).unwrap().remove(0);
        assert_eq!(p.state, "pending");
        // Two clicks: the first moves it, the second finds it moved.
        assert!(
            store
                .move_label(&p.id, &["pending"], "approved", None, 20)
                .unwrap()
        );
        assert!(
            !store
                .move_label(&p.id, &["pending"], "skipped", None, 21)
                .unwrap()
        );
        assert!(
            store
                .move_label(&p.id, &["approved"], "applying", None, 22)
                .unwrap()
        );
        assert!(
            !store
                .move_label(&p.id, &["approved"], "applying", None, 23)
                .unwrap()
        );
        assert_eq!(store.unsettled_labels().unwrap().len(), 1);
        assert!(
            store
                .move_label(&p.id, &["applying"], "applied", Some("Added."), 24)
                .unwrap()
        );
        let p = store.label_proposal(&p.id).unwrap().unwrap();
        assert_eq!((p.state.as_str(), p.decided_at), ("applied", Some(20)));
        assert!(store.unsettled_labels().unwrap().is_empty());
    }

    #[test]
    fn an_expired_or_superseded_proposal_cant_be_approved() {
        let store = Store::open_in_memory().unwrap();
        insert(
            &store.conn,
            "r1",
            &[proposal(9012, "bug"), proposal(9013, "bug")],
            10,
        )
        .unwrap();
        // The same issue and label again: the first is superseded.
        insert(&store.conn, "r2", &[proposal(9012, "bug")], 20).unwrap();
        let all = store.label_proposals("wf", 10).unwrap();
        let states: Vec<(&str, &str)> = all
            .iter()
            .map(|p| (p.run_id.as_str(), p.state.as_str()))
            .collect();
        assert!(states.contains(&("r1", "superseded")), "{states:?}");
        let late = all.iter().find(|p| p.issue_id == 9013).unwrap();
        assert!(
            !store
                .move_label(&late.id, &["pending"], "approved", None, 1_000)
                .unwrap()
        );
        assert_eq!(store.expire_labels("wf", 1_000).unwrap(), 2);
        assert_eq!(
            store.label_proposal(&late.id).unwrap().unwrap().state,
            "expired"
        );
    }

    fn routine(store: &Store, id: &str, name: &str) {
        store
            .conn
            .execute(
                "INSERT INTO workflows (id, name, graph, created_at, updated_at)
                 VALUES (?1, ?2, '{}', 0, 0)",
                params![id, name],
            )
            .unwrap();
    }

    fn of(workflow: &str, issue_id: i64, expires_at: i64) -> NewProposal {
        NewProposal {
            workflow_id: workflow.into(),
            expires_at,
            ..proposal(issue_id, "bug")
        }
    }

    #[test]
    fn the_inbox_pages_every_routines_pending_proposals_in_a_stable_order() {
        let store = Store::open_in_memory().unwrap();
        routine(&store, "a", "Digest A");
        routine(&store, "b", "Digest B");
        insert(
            &store.conn,
            "ra",
            &[of("a", 9001, 300), of("a", 9002, 100), of("a", 9003, 50)],
            10,
        )
        .unwrap();
        insert(
            &store.conn,
            "rb",
            &[of("b", 9004, 100), of("b", 9005, 200)],
            10,
        )
        .unwrap();
        // A deleted routine's proposals don't show.
        insert(&store.conn, "rx", &[of("gone", 9006, 400)], 10).unwrap();
        // Settled ones don't either.
        let settled = store.label_proposals("b", 10).unwrap();
        let settled = settled.iter().find(|p| p.issue_id == 9005).unwrap();
        assert!(
            store
                .move_label(&settled.id, &["pending"], "skipped", None, 20)
                .unwrap()
        );

        // At 60 the one due at 50 has expired: not listed, not counted.
        let first = store.pending_labels(None, 2, 60).unwrap();
        assert_eq!(first.total, 3);
        let seen: Vec<(i64, &str)> = first
            .items
            .iter()
            .map(|i| (i.proposal.issue_id, i.routine.as_str()))
            .collect();
        // Two due at 100, in id order, then the one due at 300.
        let mut tied = vec![
            (9002, store.label_proposals("a", 10).unwrap()),
            (9004, store.label_proposals("b", 10).unwrap()),
        ]
        .into_iter()
        .map(|(n, list)| {
            let id = list.into_iter().find(|p| p.issue_id == n).unwrap().id;
            (id, n)
        })
        .collect::<Vec<_>>();
        tied.sort();
        let names = |n: i64| if n == 9002 { "Digest A" } else { "Digest B" };
        assert_eq!(
            seen,
            tied.iter()
                .map(|(_, n)| (*n, names(*n)))
                .collect::<Vec<_>>()
        );
        let last = &first.items[1].proposal;
        let cursor = InboxCursor {
            expires_at: last.expires_at,
            id: last.id.clone(),
        };
        let second = store.pending_labels(Some(&cursor), 2, 60).unwrap();
        assert_eq!(second.total, 3);
        assert_eq!(
            second
                .items
                .iter()
                .map(|i| i.proposal.issue_id)
                .collect::<Vec<_>>(),
            [9001]
        );
        let last = &second.items[0].proposal;
        let end = InboxCursor {
            expires_at: last.expires_at,
            id: last.id.clone(),
        };
        let past = store.pending_labels(Some(&end), 2, 60).unwrap();
        assert!(past.items.is_empty());
        assert_eq!(past.total, 3);

        // Expiring all routines' proposals settles the one due at 50 only.
        assert_eq!(store.expire_all_labels(60).unwrap(), 1);
    }
}
