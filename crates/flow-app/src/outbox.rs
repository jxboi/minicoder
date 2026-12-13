//! Sending approved email (docs/EMAIL-CONNECTOR-PLAN.md, Phase 5), through
//! the outbox ([`flow_store::outbox`]) and the Outlook send operation
//! ([`flow_nodes::nodes::outlook::send`]). Built to be shared: Phase 3b of
//! docs/MINI-APPS-PLAN.md queues confirmations into the same outbox (with
//! no expiry, so they're queued without a proposal) and [`Outbox::pump`]
//! sends them the same way.
//!
//! - **Send…** on a draft reply proposes it ([`Outbox::propose_reply`]):
//!   one row bound to the connection and account the routine reads with,
//!   the message it answers, its sender as the one recipient, the subject,
//!   the exact text, and an expiry. Inbox shows those values together.
//! - **Approve and send** ([`Outbox::approve`]) names the proposal's
//!   approval fingerprint. Editing the draft supersedes the proposal, and a
//!   window showing old values names an old fingerprint, so an edit always
//!   needs a fresh approval. Approving twice queues once.
//! - Dispatch writes `sending` before the request and records Graph's
//!   answer after it. A process that stops in between leaves `sending`,
//!   which [`Outbox::recover`] turns into `uncertain` once it's older than
//!   any request can take: never sent again by itself. **Check Sent
//!   Items** looks for it; **Send again** asks first.
//! - Throttling (`429`) waits for the delay Graph asks for and tries
//!   again, for up to an hour after approval; then the row fails.
//!
//! Mini apps' **Email the patron** (docs/MINI-APPS-PLAN.md, Phase 3b)
//! queues one email per record and node ([`Outbox::queue_for_record`]),
//! directly or as a proposal, and those keep to [`Limits`]: mail over a
//! limit waits in the outbox, held until a slot frees up.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use flow_core::ConnectionKind;
use flow_nodes::nodes::outlook::{self, send};
use flow_nodes::oauth::{self, Microsoft};
use flow_store::outbox::{
    Enqueued, FROM_LIST_MEMBER, FROM_MINI_APP, NewEmail, OutboxEmail, ProviderAnswer, Recipient,
};

use crate::connections::{self, Vault};
use crate::db::{AppResult, Db};

/// How long a proposal waits for approval.
pub const APPROVAL_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// A request older than this has certainly ended (two tries of 30 s each,
/// and a token refresh): one still `sending` was cut off.
pub const LEASE_MS: i64 = 2 * 60 * 1000;
/// How long throttling is waited out, from approval, before a row fails.
pub const THROTTLE_LIMIT_MS: i64 = 60 * 60 * 1000;
/// The longest single wait for throttling.
const MAX_WAIT_MS: i64 = 15 * 60 * 1000;

/// How long a mini app email waits for approval in the Inbox.
pub const RECORD_APPROVAL_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const MINUTE_MS: i64 = 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// How much mini app email may go out (docs/MINI-APPS-PLAN.md, Phase 3b),
/// below Outlook's own sending limits. Mail over a limit waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Per connection, a minute.
    pub per_minute: i64,
    /// Per connection, a day.
    pub per_day: i64,
    /// To one address, a day, whatever the connection: someone typing
    /// another person's address into a public page can't flood them.
    pub per_address: i64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_minute: 30,
            per_day: 500,
            per_address: 3,
        }
    }
}

/// An email about one mini app record, for [`Outbox::queue_for_record`].
#[derive(Debug, Clone)]
pub struct RecordEmail {
    /// What makes it one email: the app, the record, the workflow and node.
    pub key: String,
    /// The Outlook connection's name.
    pub connection: String,
    pub record_id: String,
    pub to: Recipient,
    pub subject: String,
    pub body: String,
    pub workflow_id: Option<String>,
    pub run_id: Option<String>,
    /// Propose it for approval in the Inbox instead of queueing it.
    pub approve: bool,
}

/// One list member's email: **Email list members**.
pub struct MemberEmail {
    /// What makes it one email: the list, the person, the workflow and node.
    pub key: String,
    pub connection: String,
    pub person_id: String,
    pub to: Recipient,
    pub subject: String,
    pub body: String,
    pub workflow_id: Option<String>,
    pub run_id: Option<String>,
    pub approve: bool,
}

/// Where Outlook keeps sent mail, for **Check Sent Items** by hand.
pub const SENT_ITEMS: &str = "https://outlook.office.com/mail/sentitems";

/// Proposes, approves and sends email. Cheap to clone.
#[derive(Clone)]
pub struct Outbox {
    db: Db,
    vault: Arc<dyn flow_ai::SecretStore>,
    microsoft: Microsoft,
    /// Rows this process is sending now.
    inflight: Arc<Mutex<HashSet<String>>>,
    /// Tests: stop right after Graph answers a send, as if the process
    /// died before recording it.
    stop_after_send: Arc<AtomicBool>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    limits: Limits,
}

impl Outbox {
    pub fn new(db: Db, vault: &Vault, microsoft: Microsoft) -> Self {
        Self {
            db,
            vault: vault.0.clone(),
            microsoft,
            inflight: Arc::default(),
            stop_after_send: Arc::default(),
            clock: Arc::new(flow_nodes::now_ms),
            limits: Limits::default(),
        }
    }

    /// Mini app email keeps to `limits`.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Tests: the time, in ms since the epoch.
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    /// Tests: the next send stops after Graph answers, before the answer
    /// is recorded, as if the process had died there.
    pub fn stop_after_next_send(&self) {
        self.stop_after_send.store(true, Ordering::SeqCst);
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    async fn load(&self, id: &str) -> AppResult<OutboxEmail> {
        let key = id.to_string();
        self.db
            .call(move |s| s.outbox_email(&key))
            .await?
            .ok_or_else(|| format!("there's no email `{id}` in the outbox"))
    }

    /// The Outlook connection, account and send permission a reply item's
    /// routine would send with.
    fn sender_for(&self, workflow_id: &str, node_id: &str) -> AppResult<(String, String)> {
        let workflow = self.db.with(|s| match s.published(workflow_id)? {
            Some(p) => Ok(s.revision(&p.revision_id)?.workflow),
            None => s.load(workflow_id),
        })?;
        let node = workflow
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .ok_or("the step that marked this conversation is gone from the routine")?;
        if node.kind != outlook::KIND {
            return Err(
                "MiniCoder sends replies through Outlook only; copy this reply into your mail app"
                    .into(),
            );
        }
        let binding = outlook::binding(&node.config)?;
        self.sender(&binding.connection, &binding.account)
    }

    /// The connection id and account that Outlook connection `name` sends
    /// as: signed in, as `account` if that's given, and allowed to send
    /// (**Also send mail**). What's wrong, in words, otherwise.
    pub fn sender(&self, name: &str, account: &str) -> AppResult<(String, String)> {
        let connection = self
            .db
            .with(|s| s.list_connections())?
            .into_iter()
            .find(|c| c.name == name && c.kind == ConnectionKind::Microsoft)
            .ok_or_else(|| {
                format!("the routine's Outlook connection `{name}` is gone; connect Outlook again")
            })?;
        let grant = self
            .vault
            .get_secret(&connection.id)
            .ok()
            .flatten()
            .and_then(|v| oauth::Grant::parse(&v))
            .ok_or_else(|| {
                format!(
                    "connection `{}` isn't signed in; reconnect it in Settings → Connections",
                    connection.name
                )
            })?;
        if !account.is_empty() && !grant.account.eq_ignore_ascii_case(account) {
            return Err(format!(
                "connection `{}` now signs in as {}, but the routine reads {}'s mail",
                connection.name, grant.account, account
            ));
        }
        if !grant.has_scope(oauth::MAIL_SEND) {
            return Err(format!(
                "connection `{}` may not send mail; reconnect it in Settings → Connections with Also send mail",
                connection.name
            ));
        }
        Ok((connection.id, grant.account))
    }

    /// Proposes sending item `item_id`'s draft reply, as it's saved now.
    /// Proposing again with the same draft changes nothing; with a changed
    /// one, it replaces the pending proposal (which then needs its own
    /// approval). A reply already queued, sent or uncertain comes back as
    /// it is: never a second email.
    pub async fn propose_reply(&self, item_id: &str) -> AppResult<OutboxEmail> {
        let id = item_id.to_string();
        let view = self.db.call(move |s| s.draft_view(&id)).await?;
        let draft = view.draft.ok_or("save a draft before sending it")?;
        if draft.body.trim().is_empty() {
            return Err("the draft is empty".into());
        }
        let (connection, account) = self.sender_for(&view.item.workflow_id, &view.item.node_id)?;
        let subject = if draft.subject.trim().to_ascii_lowercase().starts_with("re:") {
            draft.subject.trim().to_string()
        } else {
            format!("Re: {}", draft.subject.trim())
        };
        let outgoing = send::Outgoing {
            kind: send::Kind::Reply {
                message_id: draft.message_id.clone(),
            },
            to: vec![(draft.to_name.clone(), draft.to_address.clone())],
            subject: subject.clone(),
            body: draft.body.clone(),
        };
        send::check(&outgoing)?;
        let now = self.now();
        let email = NewEmail {
            key: format!("reply:{item_id}:{}", draft.message_id),
            connection,
            account,
            kind: flow_store::outbox::REPLY.into(),
            reply_to: Some(draft.message_id.clone()),
            recipients: vec![Recipient {
                name: draft.to_name,
                address: draft.to_address,
            }],
            subject,
            body: draft.body,
            source: flow_store::outbox::FROM_REPLY_ITEM.into(),
            source_id: Some(item_id.to_string()),
            workflow_id: Some(view.item.workflow_id.clone()),
            run_id: Some(view.item.run_id.clone()),
            expires_at: Some(now + APPROVAL_TTL_MS),
        };
        if let Some(pending) = view.email.as_ref().filter(|e| {
            e.state == "proposed"
                && e.key == email.key
                && e.body == email.body
                && e.recipients == email.recipients
                && e.connection == email.connection
        }) {
            return Ok(pending.clone());
        }
        let enqueued = self.db.call(move |s| s.enqueue_email(&email, now)).await?;
        Ok(match enqueued {
            Enqueued::Now(e) | Enqueued::Already(e) => e,
        })
    }

    /// Approves proposal `id` as `approval` (the fingerprint the person
    /// was shown) and sends it. Approving again, or approving a proposal
    /// that changed or expired since, sends nothing.
    pub async fn approve(&self, id: &str, approval: &str) -> AppResult<OutboxEmail> {
        let now = self.now();
        let (key, fingerprint) = (id.to_string(), approval.to_string());
        let moved = self
            .db
            .call(move |s| s.approve_email(&key, &fingerprint, now))
            .await?;
        if moved {
            let e = self.load(id).await?;
            return self.dispatch(e).await;
        }
        self.db.call(move |s| s.expire_emails(now)).await?;
        let e = self.load(id).await?;
        match e.state.as_str() {
            "expired" => Err(
                "this approval expired before it was given; nothing was sent. Send the draft again to approve it."
                    .into(),
            ),
            "proposed" => Err(
                "the reply changed since you looked at it; nothing was sent. Check it and approve again."
                    .into(),
            ),
            "superseded" => Err(
                "the draft changed since it was proposed; nothing was sent. Send the new text to approve it."
                    .into(),
            ),
            "rejected" => Err("this reply was rejected; nothing was sent.".into()),
            _ => Ok(e),
        }
    }

    /// Queues the email about a mini app record (or, with `approve`,
    /// proposes it), unless its key already has one: then that one comes
    /// back as it is, whatever its state, and nothing more is sent.
    /// **Resend email** is the only way to send it again. A queued email
    /// is sent now if it's within the limits.
    pub async fn queue_for_record(&self, email: RecordEmail) -> AppResult<OutboxEmail> {
        let key = email.key.clone();
        if let Some(e) = self.db.call(move |s| s.outbox_email_by_key(&key)).await? {
            return Ok(e);
        }
        let (connection, account) = self.sender(&email.connection, "")?;
        let outgoing = send::Outgoing {
            kind: send::Kind::New,
            to: vec![(email.to.name.clone(), email.to.address.clone())],
            subject: email.subject.clone(),
            body: email.body.clone(),
        };
        send::check(&outgoing)?;
        let now = self.now();
        let new = NewEmail {
            key: email.key,
            connection,
            account,
            kind: flow_store::outbox::NEW.into(),
            reply_to: None,
            recipients: vec![email.to],
            subject: email.subject,
            body: email.body,
            source: FROM_MINI_APP.into(),
            source_id: Some(email.record_id),
            workflow_id: email.workflow_id,
            run_id: email.run_id,
            expires_at: email.approve.then_some(now + RECORD_APPROVAL_TTL_MS),
        };
        let e = match self.db.call(move |s| s.enqueue_email(&new, now)).await? {
            Enqueued::Now(e) | Enqueued::Already(e) => e,
        };
        if e.state == "queued" {
            return self.dispatch(e).await;
        }
        Ok(e)
    }

    /// Queues (or proposes) one list member's email, unless its key's
    /// email is already on its way or sent: **Email list members**
    /// (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2). The same limits apply.
    pub async fn queue_for_member(&self, email: MemberEmail) -> AppResult<OutboxEmail> {
        let key = email.key.clone();
        if let Some(e) = self.db.call(move |s| s.outbox_email_by_key(&key)).await? {
            return Ok(e);
        }
        let (connection, account) = self.sender(&email.connection, "")?;
        let outgoing = send::Outgoing {
            kind: send::Kind::New,
            to: vec![(email.to.name.clone(), email.to.address.clone())],
            subject: email.subject.clone(),
            body: email.body.clone(),
        };
        send::check(&outgoing)?;
        let now = self.now();
        let new = NewEmail {
            key: email.key,
            connection,
            account,
            kind: flow_store::outbox::NEW.into(),
            reply_to: None,
            recipients: vec![email.to],
            subject: email.subject,
            body: email.body,
            source: flow_store::outbox::FROM_LIST_MEMBER.into(),
            source_id: Some(email.person_id),
            workflow_id: email.workflow_id,
            run_id: email.run_id,
            expires_at: email.approve.then_some(now + RECORD_APPROVAL_TTL_MS),
        };
        let e = match self.db.call(move |s| s.enqueue_email(&new, now)).await? {
            Enqueued::Now(e) | Enqueued::Already(e) => e,
        };
        if e.state == "queued" {
            return self.dispatch(e).await;
        }
        Ok(e)
    }

    /// Edits proposal `id` (a mini app email waiting for approval) to
    /// `subject` and `body`. The recipient stays the record's own. The
    /// edit has a new approval: one given for the old text sends nothing.
    pub async fn edit(&self, id: &str, subject: &str, body: &str) -> AppResult<OutboxEmail> {
        let e = self.load(id).await?;
        if e.source != FROM_MINI_APP && e.source != FROM_LIST_MEMBER {
            return Err("edit a reply in its draft".into());
        }
        if e.state != "proposed" {
            return Err(format!(
                "only an email waiting for approval can be edited; this one is {}",
                e.state
            ));
        }
        let subject = subject.trim().to_string();
        send::check(&send::Outgoing {
            kind: send::Kind::New,
            to: e
                .recipients
                .iter()
                .map(|r| (r.name.clone(), r.address.clone()))
                .collect(),
            subject: subject.clone(),
            body: body.to_string(),
        })?;
        let now = self.now();
        let new = NewEmail {
            key: e.key,
            connection: e.connection,
            account: e.account,
            kind: e.kind,
            reply_to: e.reply_to,
            recipients: e.recipients,
            subject,
            body: body.to_string(),
            source: e.source,
            source_id: e.source_id,
            workflow_id: e.workflow_id,
            run_id: e.run_id,
            expires_at: Some(now + RECORD_APPROVAL_TTL_MS),
        };
        match self.db.call(move |s| s.enqueue_email(&new, now)).await? {
            Enqueued::Now(e) | Enqueued::Already(e) => Ok(e),
        }
    }

    /// Mini app emails about record `record_id`, oldest first.
    pub async fn for_record(&self, record_id: &str) -> AppResult<Vec<OutboxEmail>> {
        let id = record_id.to_string();
        self.db
            .call(move |s| s.emails_from(FROM_MINI_APP, &id))
            .await
    }

    /// If mini app email `e` is over a limit now, holds it until a slot
    /// frees up and answers it; `None` when it may go.
    async fn held(&self, e: &OutboxEmail) -> AppResult<Option<OutboxEmail>> {
        // Confirmations and list mail share one budget.
        const BULK: &[&str] = &[FROM_MINI_APP, FROM_LIST_MEMBER];
        if !BULK.contains(&e.source.as_str()) {
            return Ok(None);
        }
        let now = self.now();
        let limits = self.limits;
        let connection = e.connection.clone();
        let address = e.recipients.first().map(|r| r.address.clone());
        let counts = self
            .db
            .call(move |s| {
                let minute = s.sends_since_any(BULK, Some(&connection), None, now - MINUTE_MS)?;
                let day = s.sends_since_any(BULK, Some(&connection), None, now - DAY_MS)?;
                let to = match &address {
                    Some(a) => s.sends_since_any(BULK, None, Some(a), now - DAY_MS)?,
                    None => (0, None),
                };
                Ok((minute, day, to))
            })
            .await?;
        let (minute, day, to) = counts;
        let over = if to.0 >= limits.per_address {
            Some((
                to.1.unwrap_or(now) + DAY_MS,
                format!(
                    "Held: {} emails went to {} in the last day, the most this sends to one address. It waits until a day after the first.",
                    to.0,
                    address_of(e)
                ),
            ))
        } else if day.0 >= limits.per_day {
            Some((
                day.1.unwrap_or(now) + DAY_MS,
                format!(
                    "Held: {} confirmations went out from {} in the last day, the daily limit. It waits for a slot.",
                    day.0, e.account
                ),
            ))
        } else if minute.0 >= limits.per_minute {
            Some((
                minute.1.unwrap_or(now) + MINUTE_MS,
                format!(
                    "Held: {} confirmations went out in the last minute, the limit. It goes in a moment.",
                    minute.0
                ),
            ))
        } else {
            None
        };
        let Some((until, outcome)) = over else {
            return Ok(None);
        };
        let until = until.max(now + 1_000);
        let id = e.id.clone();
        self.db
            .call(move |s| s.hold_email(&id, until, &outcome, now))
            .await?;
        if until - now <= MAX_WAIT_MS {
            self.wake_after(until - now);
        }
        self.load(&e.id).await.map(Some)
    }

    /// Rejects proposal `id`: nothing is ever sent for it.
    pub async fn reject(&self, id: &str) -> AppResult<OutboxEmail> {
        let (key, now) = (id.to_string(), self.now());
        self.db
            .call(move |s| {
                s.decline_email(&key, "rejected", "You rejected it; nothing was sent.", now)
            })
            .await?;
        self.load(id).await
    }

    /// Sends a failed or uncertain email again, after the person approved
    /// that on seeing attempt `attempts`.
    pub async fn send_again(&self, id: &str, attempts: i64) -> AppResult<OutboxEmail> {
        let (key, now) = (id.to_string(), self.now());
        let moved = self
            .db
            .call(move |s| s.approve_resend(&key, attempts, now))
            .await?;
        let e = self.load(id).await?;
        if !moved {
            return match e.state.as_str() {
                "failed" | "uncertain" => Err(
                    "it was tried again since you looked; nothing more was sent. Check it again."
                        .into(),
                ),
                _ => Ok(e),
            };
        }
        self.dispatch(e).await
    }

    /// **Check Sent Items** for uncertain email `id`: if Outlook has a
    /// message with its subject to its recipients sent since the request,
    /// it's settled as accepted. Otherwise it stays uncertain.
    pub async fn check_sent_items(&self, id: &str) -> AppResult<OutboxEmail> {
        let e = self.load(id).await?;
        if e.state != "uncertain" {
            return Ok(e);
        }
        let name = self.connection_name(&e.connection)?;
        let since = e.sending_at.unwrap_or(e.updated_at) - 5 * 60 * 1000;
        let since = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(since)
            .unwrap_or_default()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let found = send::find_sent(
            &self.microsoft,
            &connections::secrets(&self.db, &Vault(self.vault.clone())),
            &name,
            &outgoing(&e),
            &since,
            &flow_nodes::Redactor::default(),
        )
        .await?;
        let now = self.now();
        let (found, outcome) = match found {
            Some(f) => (
                true,
                format!(
                    "Found in Sent Items (sent {}), so Outlook did send it.",
                    if f.sent.is_empty() { "earlier" } else { &f.sent }
                ),
            ),
            None => (
                false,
                "Not in Sent Items yet. Outlook may still be sending it: check again in a minute, or send it again if it never appears.".into(),
            ),
        };
        let key = id.to_string();
        self.db
            .call(move |s| s.reconcile_email(&key, found, &outcome, now))
            .await?;
        self.load(id).await
    }

    /// Settles what a stopped process left (an old `sending` is uncertain,
    /// a proposal past its expiry expired) and sends what's due. Returns
    /// the email a person needs to see: proposals, failures, uncertain
    /// sends, and those on their way.
    pub async fn attention(&self) -> AppResult<Vec<OutboxEmail>> {
        self.recover().await?;
        self.db
            .call(|s| s.emails_in(&["proposed", "queued", "sending", "failed", "uncertain"]))
            .await
    }

    /// See [`Self::attention`]: settles a stopped process's sends and
    /// proposals, then sends what's due.
    pub async fn recover(&self) -> AppResult<()> {
        let now = self.now();
        // Any request has ended by then, here or in another process: one
        // still `sending` was cut off before its answer was recorded.
        let stalled_before = now - LEASE_MS;
        self.db
            .call(move |s| {
                s.expire_emails(now)?;
                s.stalled_sends(stalled_before, now)?;
                Ok(())
            })
            .await?;
        self.pump().await
    }

    /// Sends every queued email that's due, one at a time.
    pub async fn pump(&self) -> AppResult<()> {
        let now = self.now();
        let due = self.db.call(move |s| s.due_emails(now)).await?;
        for e in due {
            self.dispatch(e).await?;
        }
        Ok(())
    }

    fn connection_name(&self, id: &str) -> AppResult<String> {
        self.db
            .with(|s| s.list_connections())?
            .into_iter()
            .find(|c| c.id == id)
            .map(|c| c.name)
            .ok_or_else(|| "the Outlook connection it was sent with is gone".into())
    }

    /// Sends queued email `e`: at most one request, and only by the caller
    /// that moves it to `sending`.
    async fn dispatch(&self, e: OutboxEmail) -> AppResult<OutboxEmail> {
        {
            let Ok(mut set) = self.inflight.lock() else {
                return Ok(e);
            };
            if !set.insert(e.id.clone()) {
                return Ok(e);
            }
        }
        let result = self.dispatch_inner(&e).await;
        if let Ok(mut set) = self.inflight.lock() {
            set.remove(&e.id);
        }
        result
    }

    async fn dispatch_inner(&self, e: &OutboxEmail) -> AppResult<OutboxEmail> {
        if let Some(held) = self.held(e).await? {
            return Ok(held);
        }
        let (id, now) = (e.id.clone(), self.now());
        let key = id.clone();
        if !self.db.call(move |s| s.start_sending(&key, now)).await? {
            return self.load(&id).await;
        }
        let sent = match self.connection_name(&e.connection) {
            Ok(name) => {
                send::send(
                    &self.microsoft,
                    &connections::secrets(&self.db, &Vault(self.vault.clone())),
                    &name,
                    &e.account,
                    &outgoing(e),
                    &flow_nodes::Redactor::default(),
                )
                .await
            }
            Err(message) => send::Sent::Refused {
                answer: send::Answer::default(),
                message,
                reauthorize: false,
            },
        };
        if self.stop_after_send.swap(false, Ordering::SeqCst) {
            return self.load(&id).await;
        }
        let now = self.now();
        let answer = |a: &send::Answer| ProviderAnswer {
            status: a.status,
            request_id: a.request_id.clone(),
            date: a.date.clone(),
        };
        let (state, provider, not_before, outcome) = match &sent {
            send::Sent::Accepted(a) => (
                "accepted",
                answer(a),
                None,
                "Sent: Outlook accepted it. That means Outlook took it, not that it was delivered."
                    .to_string(),
            ),
            send::Sent::Throttled { answer: a, wait } => {
                let wait = (wait.as_millis() as i64).clamp(1_000, MAX_WAIT_MS);
                let since = e.approved_at.unwrap_or(now);
                if now + wait - since > THROTTLE_LIMIT_MS {
                    (
                        "failed",
                        answer(a),
                        None,
                        "Outlook kept throttling sends for an hour, so it wasn't sent. Send it again later."
                            .to_string(),
                    )
                } else {
                    self.wake_after(wait);
                    (
                        "queued",
                        answer(a),
                        Some(now + wait),
                        format!(
                            "Outlook asked MiniCoder to slow down; it will try again in {} s. Nothing was sent yet.",
                            wait / 1000
                        ),
                    )
                }
            }
            send::Sent::Refused {
                answer: a, message, ..
            } => ("failed", answer(a), None, format!("Not sent: {message}.")),
            send::Sent::Uncertain { answer: a, message } => (
                "uncertain",
                answer(a),
                None,
                format!("{message}. Check Sent Items before sending it again."),
            ),
        };
        let key = id.clone();
        self.db
            .call(move |s| s.finish_sending(&key, state, &provider, not_before, &outcome, now))
            .await?;
        self.load(&id).await
    }

    /// Pumps again once `wait_ms` has passed (a throttled send).
    fn wake_after(&self, wait_ms: i64) {
        let this = self.clone();
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(wait_ms as u64)).await;
            let _ = this.pump().await;
        });
    }
}

fn address_of(e: &OutboxEmail) -> String {
    e.recipients
        .first()
        .map(|r| r.address.clone())
        .unwrap_or_default()
}

/// The message an outbox row sends.
fn outgoing(e: &OutboxEmail) -> send::Outgoing {
    send::Outgoing {
        kind: match &e.reply_to {
            Some(message_id) if e.kind == flow_store::outbox::REPLY => send::Kind::Reply {
                message_id: message_id.clone(),
            },
            _ => send::Kind::New,
        },
        to: e
            .recipients
            .iter()
            .map(|r| (r.name.clone(), r.address.clone()))
            .collect(),
        subject: e.subject.clone(),
        body: e.body.clone(),
    }
}
