//! The outbox (docs/EMAIL-CONNECTOR-PLAN.md, Phase 5, shared with
//! docs/MINI-APPS-PLAN.md, Phase 3b): one row per email MiniCoder may
//! send, written before any request and updated after it.
//!
//! A row is unique by its `key`, the thing that makes it one email: a
//! reply to one inbound message, or (3b) one record's confirmation. So a
//! re-run, a second click or a restart finds the row that's there and
//! never makes a second one. Its state only moves forward:
//!
//! ```text
//! proposed ─┬─ rejected | superseded | expired
//!           └─ (approve) queued ── sending ─┬─ accepted
//!                                            ├─ queued (throttled: waits for not_before)
//!                                            ├─ failed ── (send again, approved) queued
//!                                            └─ uncertain ─┬─ accepted (found in Sent Items)
//!                                                          └─ (send again, approved) queued
//! ```
//!
//! - **proposed**: waiting for a person, with an expiry. Approving names
//!   the approval (a fingerprint of everything that's sent, see
//!   [`approval_of`]); a row whose values changed since has another one,
//!   so a stale window can't approve different text.
//! - **queued**: approved (or, in 3b's automatic mode, queued directly),
//!   due at `not_before` if it was throttled.
//! - **sending**: the request has been made or is being made. A process
//!   that stops here leaves the row `sending`; once it's older than any
//!   request can take, [`Store::stalled_sends`] makes it **uncertain**,
//!   never queued again by itself.
//! - **accepted**: the provider took the message (Graph's `202`). That is
//!   not delivery.
//!
//! Each move is one conditional update, so two clicks, two windows or two
//! processes can't both move a row, and an approval makes at most one
//! request.

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;

use crate::{Result, Store, StoreError};

/// Schema 22: the outbox.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE outbox (
        id               TEXT PRIMARY KEY,
        key              TEXT NOT NULL UNIQUE,
        connection       TEXT NOT NULL,
        account          TEXT NOT NULL,
        kind             TEXT NOT NULL,
        reply_to         TEXT,
        recipients       TEXT NOT NULL,
        subject          TEXT NOT NULL,
        body             TEXT NOT NULL,
        source           TEXT NOT NULL,
        source_id        TEXT,
        workflow_id      TEXT,
        run_id           TEXT,
        state            TEXT NOT NULL,
        approval         TEXT,
        expires_at       INTEGER,
        not_before       INTEGER,
        attempts         INTEGER NOT NULL DEFAULT 0,
        created_at       INTEGER NOT NULL,
        updated_at       INTEGER NOT NULL,
        approved_at      INTEGER,
        sending_at       INTEGER,
        settled_at       INTEGER,
        provider_status  INTEGER,
        provider_request TEXT,
        provider_date    TEXT,
        outcome          TEXT
    );
    CREATE INDEX outbox_state ON outbox (state, updated_at);
    CREATE INDEX outbox_source ON outbox (source, source_id, updated_at);";

/// A reply to one inbound message.
pub const REPLY: &str = "reply";
/// A new message (3b's confirmations).
pub const NEW: &str = "new";

/// Where a row came from: **Draft reply** on an Inbox item.
pub const FROM_REPLY_ITEM: &str = "reply_item";
/// Where a row came from: **Email the patron** for a mini app record
/// (docs/MINI-APPS-PLAN.md, Phase 3b). Its `source_id` is the record's id.
pub const FROM_MINI_APP: &str = "mini_app_record";
/// Where a row came from: **Email list members** (docs/PEOPLE-AND-LISTS-PLAN.md,
/// Phase 2). Its `source_id` is the person's id.
pub const FROM_LIST_MEMBER: &str = "list_member";

/// States a person needs to look at: waiting for approval, failed, or
/// uncertain.
pub const NEEDS_YOU: &[&str] = &["proposed", "failed", "uncertain"];

/// States a row isn't sent from again without a new proposal or approval.
const REPROPOSABLE: &[&str] = &["rejected", "superseded", "expired"];

/// One recipient, exactly as the message is addressed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Recipient {
    pub name: String,
    pub address: String,
}

/// An email to put in the outbox.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewEmail {
    /// What makes it one email; see the module docs.
    pub key: String,
    /// The connection's id.
    pub connection: String,
    /// The mailbox it's sent as.
    pub account: String,
    /// [`REPLY`] or [`NEW`].
    pub kind: String,
    /// For a reply: the provider's id of the message it answers.
    pub reply_to: Option<String>,
    pub recipients: Vec<Recipient>,
    pub subject: String,
    /// Plain text, exactly as approved.
    pub body: String,
    /// What it came from ([`FROM_REPLY_ITEM`], …) and which one.
    pub source: String,
    pub source_id: Option<String>,
    pub workflow_id: Option<String>,
    pub run_id: Option<String>,
    /// `Some(expiry)`: a proposal a person approves before then.
    /// `None`: queued to send without one (3b's automatic mode).
    pub expires_at: Option<i64>,
}

/// One outbox row.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OutboxEmail {
    pub id: String,
    pub key: String,
    /// The connection's id, and the mailbox it's sent as.
    pub connection: String,
    pub account: String,
    /// `reply` or `new`.
    pub kind: String,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    pub recipients: Vec<Recipient>,
    pub subject: String,
    pub body: String,
    pub source: String,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<String>,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// `proposed`, `rejected`, `superseded`, `expired`, `queued`,
    /// `sending`, `accepted`, `failed` or `uncertain`.
    pub state: String,
    /// What approving it names: see [`approval_of`].
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    /// A proposal can't be approved after this (ms since the epoch).
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// Throttled: not sent before this.
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_before: Option<i64>,
    /// Requests made for it.
    #[ts(type = "number")]
    pub attempts: i64,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<i64>,
    /// When the last request started.
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sending_at: Option<i64>,
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settled_at: Option<i64>,
    /// The provider's answer: HTTP status, its request id and date.
    #[ts(optional, type = "number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_status: Option<i64>,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_request: Option<String>,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_date: Option<String>,
    /// What happened, in a sentence.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

/// The provider's answer to a request, as it's recorded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProviderAnswer {
    pub status: Option<u16>,
    pub request_id: Option<String>,
    pub date: Option<String>,
}

/// The fingerprint an approval names: everything that's sent (the
/// connection, the account, a reply's source message, the exact
/// recipients, subject and body), the key and the expiry. Change any of it
/// and an approval of the old values no longer applies.
pub fn approval_of(e: &NewEmail) -> String {
    let bound = serde_json::json!([
        e.key,
        e.connection,
        e.account.to_ascii_lowercase(),
        e.kind,
        e.reply_to,
        e.recipients,
        e.subject,
        e.body,
        e.expires_at,
    ]);
    format!("{:x}", Sha256::digest(bound.to_string()))
}

const COLUMNS: &str = "id, key, connection, account, kind, reply_to, recipients, subject, body,
    source, source_id, workflow_id, run_id, state, approval, expires_at, not_before, attempts,
    created_at, updated_at, approved_at, sending_at, settled_at, provider_status,
    provider_request, provider_date, outcome";

fn row(r: &Row) -> rusqlite::Result<OutboxEmail> {
    let recipients: String = r.get(6)?;
    Ok(OutboxEmail {
        id: r.get(0)?,
        key: r.get(1)?,
        connection: r.get(2)?,
        account: r.get(3)?,
        kind: r.get(4)?,
        reply_to: r.get(5)?,
        recipients: serde_json::from_str(&recipients).unwrap_or_default(),
        subject: r.get(7)?,
        body: r.get(8)?,
        source: r.get(9)?,
        source_id: r.get(10)?,
        workflow_id: r.get(11)?,
        run_id: r.get(12)?,
        state: r.get(13)?,
        approval: r.get(14)?,
        expires_at: r.get(15)?,
        not_before: r.get(16)?,
        attempts: r.get(17)?,
        created_at: r.get(18)?,
        updated_at: r.get(19)?,
        approved_at: r.get(20)?,
        sending_at: r.get(21)?,
        settled_at: r.get(22)?,
        provider_status: r.get(23)?,
        provider_request: r.get(24)?,
        provider_date: r.get(25)?,
        outcome: r.get(26)?,
    })
}

fn quoted(states: &[&str]) -> String {
    states
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What [`Store::enqueue_email`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Enqueued {
    /// A new row, or a settled proposal (rejected, superseded, expired)
    /// proposed again, or a pending one with new values.
    Now(OutboxEmail),
    /// The key's email is queued, in flight, sent, failed or uncertain:
    /// nothing changed, and nothing will be sent a second time.
    Already(OutboxEmail),
}

impl Store {
    pub fn outbox_email(&self, id: &str) -> Result<Option<OutboxEmail>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM outbox WHERE id = ?1"),
                [id],
                row,
            )
            .optional()?)
    }

    pub fn outbox_email_by_key(&self, key: &str) -> Result<Option<OutboxEmail>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM outbox WHERE key = ?1"),
                [key],
                row,
            )
            .optional()?)
    }

    /// Puts `email` in the outbox, unless its key's email is already on
    /// its way or sent: as a proposal if it has an expiry, else queued.
    pub fn enqueue_email(&self, email: &NewEmail, now: i64) -> Result<Enqueued> {
        if email.key.trim().is_empty() || email.recipients.is_empty() {
            return Err(StoreError::Invalid(
                "an email needs a key and a recipient".into(),
            ));
        }
        let (state, approval) = match email.expires_at {
            Some(_) => ("proposed", Some(approval_of(email))),
            None => ("queued", None),
        };
        let recipients = serde_json::to_string(&email.recipients).unwrap_or_default();
        let tx = self.conn.unchecked_transaction()?;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT id, state FROM outbox WHERE key = ?1",
                [&email.key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let id = match existing {
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO outbox
                       (id, key, connection, account, kind, reply_to, recipients, subject, body,
                        source, source_id, workflow_id, run_id, state, approval, expires_at,
                        created_at, updated_at, approved_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                             ?16, ?17, ?17, CASE WHEN ?14 = 'queued' THEN ?17 END)",
                    params![
                        id,
                        email.key,
                        email.connection,
                        email.account,
                        email.kind,
                        email.reply_to,
                        recipients,
                        email.subject,
                        email.body,
                        email.source,
                        email.source_id,
                        email.workflow_id,
                        email.run_id,
                        state,
                        approval,
                        email.expires_at,
                        now
                    ],
                )?;
                id
            }
            Some((id, before))
                if before == "proposed" || REPROPOSABLE.contains(&before.as_str()) =>
            {
                tx.execute(
                    "UPDATE outbox
                     SET connection = ?2, account = ?3, kind = ?4, reply_to = ?5,
                         recipients = ?6, subject = ?7, body = ?8, source = ?9, source_id = ?10,
                         workflow_id = ?11, run_id = ?12, state = ?13, approval = ?14,
                         expires_at = ?15, not_before = NULL, updated_at = ?16,
                         approved_at = CASE WHEN ?13 = 'queued' THEN ?16 END,
                         settled_at = NULL, outcome = NULL
                     WHERE id = ?1",
                    params![
                        id,
                        email.connection,
                        email.account,
                        email.kind,
                        email.reply_to,
                        recipients,
                        email.subject,
                        email.body,
                        email.source,
                        email.source_id,
                        email.workflow_id,
                        email.run_id,
                        state,
                        approval,
                        email.expires_at,
                        now
                    ],
                )?;
                id
            }
            Some((id, _)) => {
                drop(tx);
                let row = self
                    .outbox_email(&id)?
                    .ok_or_else(|| StoreError::Invalid(format!("outbox row `{id}` disappeared")))?;
                return Ok(Enqueued::Already(row));
            }
        };
        tx.commit()?;
        let row = self
            .outbox_email(&id)?
            .ok_or_else(|| StoreError::Invalid(format!("outbox row `{id}` disappeared")))?;
        Ok(Enqueued::Now(row))
    }

    /// Approves proposal `id`, if it's still the one `approval` names and
    /// it hasn't expired: it's queued. Returns whether it moved.
    pub fn approve_email(&self, id: &str, approval: &str, now: i64) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE outbox SET state = 'queued', approved_at = ?3, updated_at = ?3,
                    not_before = NULL, outcome = NULL
             WHERE id = ?1 AND state = 'proposed' AND approval = ?2
               AND (expires_at IS NULL OR expires_at > ?3)",
            params![id, approval, now],
        )?;
        Ok(changed == 1)
    }

    /// Sends a failed or uncertain email again, after a person approved
    /// that on seeing its `attempts`-th attempt: it's queued. Its values
    /// can't have changed since it left `proposed`; the attempt count
    /// makes sure no other request was made since the person looked.
    pub fn approve_resend(&self, id: &str, attempts: i64, now: i64) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE outbox SET state = 'queued', approved_at = ?3, updated_at = ?3,
                    not_before = NULL, settled_at = NULL,
                    outcome = 'Sent again after you approved it.'
             WHERE id = ?1 AND state IN ('failed', 'uncertain') AND attempts = ?2",
            params![id, attempts, now],
        )?;
        Ok(changed == 1)
    }

    /// Settles a proposal without sending: `rejected` or `superseded`.
    /// Returns whether it moved.
    pub fn decline_email(&self, id: &str, to: &str, outcome: &str, now: i64) -> Result<bool> {
        if !matches!(to, "rejected" | "superseded") {
            return Err(StoreError::Invalid(format!("can't decline to `{to}`")));
        }
        let changed = self.conn.execute(
            "UPDATE outbox SET state = ?2, outcome = ?3, settled_at = ?4, updated_at = ?4
             WHERE id = ?1 AND state = 'proposed'",
            params![id, to, outcome, now],
        )?;
        Ok(changed == 1)
    }

    /// Supersedes the pending proposals from `source` `source_id` whose
    /// body, recipients or source message differ from these: an edit needs
    /// a new approval. `None` supersedes them all (the draft was
    /// discarded).
    pub fn supersede_emails(
        &self,
        source: &str,
        source_id: &str,
        now_sending: Option<(&str, &[Recipient], Option<&str>)>,
        now: i64,
    ) -> Result<usize> {
        let (body, recipients, reply_to) = match now_sending {
            Some((body, recipients, reply_to)) => (
                Some(body),
                Some(serde_json::to_string(recipients).unwrap_or_default()),
                reply_to,
            ),
            None => (None, None, None),
        };
        Ok(self.conn.execute(
            "UPDATE outbox SET state = 'superseded', settled_at = ?6, updated_at = ?6,
                    outcome = 'The draft changed after it was proposed; nothing was sent.'
             WHERE source = ?1 AND source_id = ?2 AND state = 'proposed'
               AND (?3 IS NULL OR body != ?3 OR recipients != ?4
                    OR reply_to IS NOT ?5)",
            params![source, source_id, body, recipients, reply_to, now],
        )?)
    }

    /// Marks proposals past their expiry `expired`.
    pub fn expire_emails(&self, now: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE outbox SET state = 'expired', settled_at = expires_at, updated_at = ?1,
                    outcome = 'Not approved before it expired; nothing was sent.'
             WHERE state = 'proposed' AND expires_at IS NOT NULL AND expires_at <= ?1",
            [now],
        )?)
    }

    /// Takes queued email `id` that's due to `sending`, before its
    /// request. Returns whether this caller took it: only one does.
    pub fn start_sending(&self, id: &str, now: i64) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE outbox SET state = 'sending', sending_at = ?2, updated_at = ?2,
                    attempts = attempts + 1
             WHERE id = ?1 AND state = 'queued' AND (not_before IS NULL OR not_before <= ?2)",
            params![id, now],
        )?;
        Ok(changed == 1)
    }

    /// Records the provider's answer to the request for email `id`, which
    /// is `sending`: `accepted`, `failed`, `uncertain`, or `queued` again
    /// until `not_before` (throttled). Returns whether it moved.
    pub fn finish_sending(
        &self,
        id: &str,
        to: &str,
        answer: &ProviderAnswer,
        not_before: Option<i64>,
        outcome: &str,
        now: i64,
    ) -> Result<bool> {
        if !matches!(to, "accepted" | "failed" | "uncertain" | "queued") {
            return Err(StoreError::Invalid(format!("can't finish as `{to}`")));
        }
        let changed = self.conn.execute(
            "UPDATE outbox SET state = ?2, provider_status = ?3, provider_request = ?4,
                    provider_date = ?5, not_before = ?6, outcome = ?7, updated_at = ?8,
                    settled_at = CASE WHEN ?2 = 'queued' THEN NULL ELSE ?8 END
             WHERE id = ?1 AND state = 'sending'",
            params![
                id,
                to,
                answer.status,
                answer.request_id,
                answer.date,
                not_before,
                outcome,
                now
            ],
        )?;
        Ok(changed == 1)
    }

    /// Settles an uncertain email as `accepted` (found in Sent Items) or
    /// records a new outcome on it while it stays uncertain.
    pub fn reconcile_email(&self, id: &str, found: bool, outcome: &str, now: i64) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE outbox SET state = CASE WHEN ?2 THEN 'accepted' ELSE state END,
                    outcome = ?3, updated_at = ?4,
                    settled_at = CASE WHEN ?2 THEN ?4 ELSE settled_at END
             WHERE id = ?1 AND state = 'uncertain'",
            params![id, found, outcome, now],
        )?;
        Ok(changed == 1)
    }

    /// Emails whose request started before `before` and never got an
    /// answer recorded: the process stopped, or lost the answer. Each is
    /// made `uncertain` (and returned), never queued again by itself.
    pub fn stalled_sends(&self, before: i64, now: i64) -> Result<Vec<OutboxEmail>> {
        let ids: Vec<String> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id FROM outbox WHERE state = 'sending' AND sending_at < ?1",
            )?;
            stmt.query_map([before], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut out = Vec::new();
        for id in ids {
            let moved = self.conn.execute(
                "UPDATE outbox SET state = 'uncertain', settled_at = ?2, updated_at = ?2,
                        outcome = 'MiniCoder stopped before Outlook answered, so it may or may not have been sent. Check Sent Items before sending it again.'
                 WHERE id = ?1 AND state = 'sending'",
                params![id, now],
            )?;
            if moved == 1
                && let Some(e) = self.outbox_email(&id)?
            {
                out.push(e);
            }
        }
        Ok(out)
    }

    /// Queued emails due by `now`, oldest approval first.
    pub fn due_emails(&self, now: i64) -> Result<Vec<OutboxEmail>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM outbox
             WHERE state = 'queued' AND (not_before IS NULL OR not_before <= ?1)
             ORDER BY approved_at, id"
        ))?;
        let rows = stmt.query_map([now], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// When the next throttled email is due, if one is waiting.
    pub fn next_due_email(&self) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MIN(not_before) FROM outbox WHERE state = 'queued' AND not_before IS NOT NULL",
            [],
            |r| r.get(0),
        )?)
    }

    /// Emails in `states`, newest change first.
    pub fn emails_in(&self, states: &[&str]) -> Result<Vec<OutboxEmail>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM outbox WHERE state IN ({}) ORDER BY updated_at DESC, id",
            quoted(states)
        ))?;
        let rows = stmt.query_map([], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Requests made since `since` for email from `source`: on
    /// `connection` if given, to `address` (case ignored) if given. Counts
    /// every request that may have sent something (sending, accepted or
    /// uncertain), and answers the oldest one's start, so a caller over a
    /// limit knows when a slot frees up.
    pub fn sends_since(
        &self,
        source: &str,
        connection: Option<&str>,
        address: Option<&str>,
        since: i64,
    ) -> Result<(i64, Option<i64>)> {
        self.sends_since_any(&[source], connection, address, since)
    }

    /// [`Store::sends_since`] across several sources, which share one
    /// budget: confirmations and list mail (docs/PEOPLE-AND-LISTS-PLAN.md,
    /// Phase 2).
    pub fn sends_since_any(
        &self,
        sources: &[&str],
        connection: Option<&str>,
        address: Option<&str>,
        since: i64,
    ) -> Result<(i64, Option<i64>)> {
        let source = serde_json::to_string(sources)?;
        Ok(self.conn.query_row(
            "SELECT COUNT(*), MIN(sending_at) FROM outbox
             WHERE source IN (SELECT value FROM json_each(?1)) AND sending_at >= ?2
               AND state IN ('sending', 'accepted', 'uncertain')
               AND (?3 IS NULL OR connection = ?3)
               AND (?4 IS NULL OR EXISTS (
                     SELECT 1 FROM json_each(outbox.recipients)
                     WHERE lower(json_extract(value, '$.address')) = lower(?4)))",
            params![source, since, connection, address],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    /// Holds queued email `id` until `not_before`, saying why (a sending
    /// limit). Returns whether it moved.
    pub fn hold_email(&self, id: &str, not_before: i64, outcome: &str, now: i64) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE outbox SET not_before = ?2, outcome = ?3, updated_at = ?4
             WHERE id = ?1 AND state = 'queued'",
            params![id, not_before, outcome, now],
        )?;
        Ok(changed == 1)
    }

    /// Emails from `source` `source_id`, oldest first.
    pub fn emails_from(&self, source: &str, source_id: &str) -> Result<Vec<OutboxEmail>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM outbox WHERE source = ?1 AND source_id = ?2
             ORDER BY created_at, id"
        ))?;
        let rows = stmt.query_map(params![source, source_id], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The latest email from `source` `source_id`, if any.
    pub fn latest_email_from(&self, source: &str, source_id: &str) -> Result<Option<OutboxEmail>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM outbox WHERE source = ?1 AND source_id = ?2
                     ORDER BY updated_at DESC, id LIMIT 1"
                ),
                params![source, source_id],
                row,
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(key: &str, body: &str) -> NewEmail {
        NewEmail {
            key: key.into(),
            connection: "conn-1".into(),
            account: "sam@contoso.test".into(),
            kind: REPLY.into(),
            reply_to: Some("m-1".into()),
            recipients: vec![Recipient {
                name: "Acme".into(),
                address: "acme@acme.test".into(),
            }],
            subject: "Re: Export fix".into(),
            body: body.into(),
            source: FROM_REPLY_ITEM.into(),
            source_id: Some("item-1".into()),
            expires_at: Some(10_000),
            ..NewEmail::default()
        }
    }

    fn proposed(store: &Store, e: &NewEmail) -> OutboxEmail {
        match store.enqueue_email(e, 1_000).unwrap() {
            Enqueued::Now(row) => row,
            Enqueued::Already(row) => panic!("already {}", row.state),
        }
    }

    #[test]
    fn sends_are_counted_per_connection_and_address_and_held() {
        let store = Store::open_in_memory().unwrap();
        let confirmation = |key: &str, to: &str| NewEmail {
            key: key.into(),
            connection: "conn-1".into(),
            account: "sam@contoso.test".into(),
            kind: NEW.into(),
            recipients: vec![Recipient {
                name: String::new(),
                address: to.into(),
            }],
            subject: "You're registered".into(),
            body: "See you there.".into(),
            source: FROM_MINI_APP.into(),
            source_id: Some(key.into()),
            ..NewEmail::default()
        };
        for (i, (key, to)) in [
            ("a", "ada@example.test"),
            ("b", "ADA@example.test"),
            ("c", "bo@example.test"),
        ]
        .into_iter()
        .enumerate()
        {
            let Enqueued::Now(e) = store.enqueue_email(&confirmation(key, to), 1_000).unwrap()
            else {
                panic!("queued twice");
            };
            assert!(store.start_sending(&e.id, 2_000 + i as i64).unwrap());
        }
        let count =
            |conn, addr, since| store.sends_since(FROM_MINI_APP, conn, addr, since).unwrap();
        assert_eq!(count(None, None, 0), (3, Some(2_000)));
        assert_eq!(
            count(Some("conn-1"), Some("ada@EXAMPLE.test"), 0),
            (2, Some(2_000))
        );
        assert_eq!(count(Some("conn-2"), None, 0), (0, None));
        assert_eq!(count(None, None, 2_001), (2, Some(2_001)));
        assert_eq!(
            store.sends_since(FROM_REPLY_ITEM, None, None, 0).unwrap().0,
            0
        );

        let Enqueued::Now(d) = store
            .enqueue_email(&confirmation("d", "ada@example.test"), 3_000)
            .unwrap()
        else {
            panic!("queued twice");
        };
        assert!(store.hold_email(&d.id, 90_000, "Held", 3_000).unwrap());
        assert!(store.due_emails(3_000).unwrap().is_empty());
        assert_eq!(store.due_emails(90_000).unwrap().len(), 1);
        assert_eq!(
            store.emails_from(FROM_MINI_APP, "d").unwrap()[0]
                .outcome
                .as_deref(),
            Some("Held")
        );
    }

    #[test]
    fn an_approval_names_exactly_what_is_sent() {
        let a = reply("k", "Thursday.");
        let mut b = a.clone();
        b.body = "Friday.".into();
        assert_ne!(approval_of(&a), approval_of(&b));
        let mut c = a.clone();
        c.recipients[0].address = "other@acme.test".into();
        assert_ne!(approval_of(&a), approval_of(&c));
        let mut d = a.clone();
        d.expires_at = Some(20_000);
        assert_ne!(approval_of(&a), approval_of(&d));
        let mut e = a.clone();
        e.account = "SAM@contoso.test".into();
        assert_eq!(approval_of(&a), approval_of(&e));
    }

    #[test]
    fn approving_twice_queues_once_and_a_stale_approval_is_refused() {
        let store = Store::open_in_memory().unwrap();
        let first = proposed(&store, &reply("k", "Thursday."));
        assert_eq!(first.state, "proposed");
        let old = first.approval.clone().unwrap();
        // Proposed again with new text (the draft changed): a new approval.
        let second = proposed(&store, &reply("k", "Friday."));
        assert_eq!(second.id, first.id);
        assert!(!store.approve_email(&first.id, &old, 2_000).unwrap());
        let fresh = second.approval.unwrap();
        assert!(store.approve_email(&first.id, &fresh, 2_000).unwrap());
        assert!(!store.approve_email(&first.id, &fresh, 2_001).unwrap());
        assert!(store.start_sending(&first.id, 2_002).unwrap());
        assert!(!store.start_sending(&first.id, 2_003).unwrap());
        let answer = ProviderAnswer {
            status: Some(202),
            request_id: Some("req-1".into()),
            date: None,
        };
        assert!(
            store
                .finish_sending(&first.id, "accepted", &answer, None, "Accepted.", 2_004)
                .unwrap()
        );
        let row = store.outbox_email(&first.id).unwrap().unwrap();
        assert_eq!(
            (row.state.as_str(), row.attempts, row.provider_status),
            ("accepted", 1, Some(202))
        );
        assert_eq!(row.body, "Friday.");
        // Its key can't be proposed again: no second email.
        assert!(matches!(
            store.enqueue_email(&reply("k", "Again."), 3_000).unwrap(),
            Enqueued::Already(_)
        ));
    }

    #[test]
    fn expired_and_rejected_proposals_never_send() {
        let store = Store::open_in_memory().unwrap();
        let p = proposed(&store, &reply("k1", "a"));
        let approval = p.approval.unwrap();
        assert!(!store.approve_email(&p.id, &approval, 10_000).unwrap());
        assert_eq!(store.expire_emails(10_000).unwrap(), 1);
        assert_eq!(store.outbox_email(&p.id).unwrap().unwrap().state, "expired");
        let q = proposed(&store, &reply("k2", "b"));
        assert!(
            store
                .decline_email(&q.id, "rejected", "Rejected.", 2_000)
                .unwrap()
        );
        assert!(
            !store
                .approve_email(&q.id, q.approval.as_deref().unwrap(), 2_001)
                .unwrap()
        );
        assert!(store.due_emails(20_000).unwrap().is_empty());
        // A rejected key can be proposed again, as a new proposal.
        let again = proposed(&store, &reply("k2", "b2"));
        assert_eq!(
            (again.id.as_str(), again.state.as_str()),
            (q.id.as_str(), "proposed")
        );
    }

    #[test]
    fn an_edit_supersedes_the_pending_proposal() {
        let store = Store::open_in_memory().unwrap();
        let e = reply("k", "Thursday.");
        let p = proposed(&store, &e);
        // Saving the same text changes nothing.
        let same = ("Thursday.", e.recipients.as_slice(), Some("m-1"));
        assert_eq!(
            store
                .supersede_emails(FROM_REPLY_ITEM, "item-1", Some(same), 2_000)
                .unwrap(),
            0
        );
        let moved = ("Thursday.", e.recipients.as_slice(), Some("m-2"));
        assert_eq!(
            store
                .supersede_emails(FROM_REPLY_ITEM, "item-1", Some(moved), 2_000)
                .unwrap(),
            1
        );
        let row = store.outbox_email(&p.id).unwrap().unwrap();
        assert_eq!(row.state, "superseded");
        assert!(
            !store
                .approve_email(&p.id, p.approval.as_deref().unwrap(), 2_001)
                .unwrap()
        );
    }

    #[test]
    fn a_send_cut_off_becomes_uncertain_and_is_never_queued_again() {
        let store = Store::open_in_memory().unwrap();
        let p = proposed(&store, &reply("k", "x"));
        store
            .approve_email(&p.id, p.approval.as_deref().unwrap(), 2_000)
            .unwrap();
        assert!(store.start_sending(&p.id, 2_000).unwrap());
        // Still within a request's time: left alone.
        assert!(store.stalled_sends(1_500, 2_500).unwrap().is_empty());
        let stalled = store.stalled_sends(5_000, 5_000).unwrap();
        assert_eq!(stalled.len(), 1);
        assert_eq!(stalled[0].state, "uncertain");
        assert!(store.due_emails(i64::MAX).unwrap().is_empty());
        assert_eq!(
            store.emails_in(NEEDS_YOU).unwrap()[0].id,
            p.id,
            "the Inbox shows it"
        );
        // Re-proposing the same key changes nothing.
        assert!(matches!(
            store.enqueue_email(&reply("k", "x"), 6_000).unwrap(),
            Enqueued::Already(_)
        ));
        // Send again needs an approval of this attempt.
        let row = store.outbox_email(&p.id).unwrap().unwrap();
        assert!(
            !store
                .approve_resend(&p.id, row.attempts + 1, 7_000)
                .unwrap()
        );
        assert!(store.approve_resend(&p.id, row.attempts, 7_000).unwrap());
        assert!(!store.approve_resend(&p.id, row.attempts, 7_001).unwrap());
        assert_eq!(store.due_emails(7_000).unwrap().len(), 1);
    }

    #[test]
    fn a_throttled_send_waits_and_automatic_mail_is_queued_directly() {
        let store = Store::open_in_memory().unwrap();
        let mut e = reply("auto", "Your confirmation is GALA-1.");
        e.expires_at = None;
        e.kind = NEW.into();
        let Enqueued::Now(row) = store.enqueue_email(&e, 1_000).unwrap() else {
            panic!("not queued");
        };
        assert_eq!((row.state.as_str(), row.approval), ("queued", None));
        assert!(store.start_sending(&row.id, 1_000).unwrap());
        store
            .finish_sending(
                &row.id,
                "queued",
                &ProviderAnswer {
                    status: Some(429),
                    ..ProviderAnswer::default()
                },
                Some(31_000),
                "Throttled.",
                1_001,
            )
            .unwrap();
        assert!(store.due_emails(30_000).unwrap().is_empty());
        assert_eq!(store.next_due_email().unwrap(), Some(31_000));
        assert!(!store.start_sending(&row.id, 30_000).unwrap());
        assert!(store.start_sending(&row.id, 31_000).unwrap());
    }

    #[test]
    fn a_reconciled_email_is_accepted_or_stays_uncertain() {
        let store = Store::open_in_memory().unwrap();
        let mut e = reply("k", "x");
        e.expires_at = None;
        let Enqueued::Now(row) = store.enqueue_email(&e, 1_000).unwrap() else {
            panic!()
        };
        store.start_sending(&row.id, 1_000).unwrap();
        store.stalled_sends(5_000, 5_000).unwrap();
        assert!(
            store
                .reconcile_email(&row.id, false, "Not found yet.", 6_000)
                .unwrap()
        );
        assert_eq!(
            store.outbox_email(&row.id).unwrap().unwrap().state,
            "uncertain"
        );
        assert!(
            store
                .reconcile_email(&row.id, true, "Found.", 7_000)
                .unwrap()
        );
        let row = store.outbox_email(&row.id).unwrap().unwrap();
        assert_eq!(
            (row.state.as_str(), row.settled_at),
            ("accepted", Some(7_000))
        );
    }
}
