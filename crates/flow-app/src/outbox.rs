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

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use flow_core::ConnectionKind;
use flow_nodes::nodes::outlook::{self, send};
use flow_nodes::oauth::{self, Microsoft};
use flow_store::outbox::{Enqueued, NewEmail, OutboxEmail, ProviderAnswer, Recipient};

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
        }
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
        let connection = self
            .db
            .with(|s| s.list_connections())?
            .into_iter()
            .find(|c| c.name == binding.connection && c.kind == ConnectionKind::Microsoft)
            .ok_or_else(|| {
                format!(
                    "the routine's Outlook connection `{}` is gone; connect Outlook again",
                    binding.connection
                )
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
        if !binding.account.is_empty() && !grant.account.eq_ignore_ascii_case(&binding.account) {
            return Err(format!(
                "connection `{}` now signs in as {}, but the routine reads {}'s mail",
                connection.name, grant.account, binding.account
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
