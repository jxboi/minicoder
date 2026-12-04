//! Desktop alerts for **Inbox** (docs/ROUTINE-INBOX-PLAN.md, Phase 3).
//!
//! The runner is another process and pushes nothing, so the desktop
//! sweeps: every few seconds it looks at what Inbox holds and alerts for
//! each item it hasn't seen, if that kind's alerts are on
//! ([`RoutineSettings::alert_labels`], [`RoutineSettings::alert_failures`]).
//! Every item is seen once, whatever the settings say then, so turning
//! alerts on later doesn't alert for old items, and neither do repeated
//! failures in an open group or anything settled. The first sweep after
//! launch sees what piled up while the app was closed without alerting:
//! it's in Inbox, not a burst of old notifications.

use std::collections::BTreeMap;

use flow_store::alerts::outcome;
use flow_store::failures::FailureGroup;
use flow_store::labels::{InboxCursor, InboxLabel};
use serde::Serialize;
use ts_rs::TS;

use crate::db::{AppResult, Db};
use crate::routines::RoutineSettings;

pub const LABEL: &str = "label";
pub const FAILURE: &str = "failure";

/// One notification to show: for one failure group, or for the new
/// suggestions one routine made in one sweep (a digest makes several at
/// once; one notification says so).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InboxAlert {
    /// `label` or `failure`.
    pub kind: String,
    /// The items it's about; opening it goes to the first.
    pub items: Vec<String>,
    /// The run to open instead once the item is settled.
    pub run_id: String,
    pub title: String,
    pub body: String,
}

/// Where opening an alert goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "to")]
#[ts(export)]
pub enum AlertTarget {
    /// It still waits: its row in Inbox.
    Inbox { kind: String, id: String },
    /// It's settled: the run it came from.
    Run { run_id: String },
}

/// What a sweep does about the items it hasn't seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    /// The first after launch: see everything, alert for nothing.
    Launch,
    /// Alert for new items whose kind's alerts are on.
    Watch,
}

#[derive(Clone)]
pub struct Alerts {
    db: Db,
}

impl Alerts {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    /// Looks at every open failure and pending suggestion, records each
    /// one not seen before, and returns the alerts to show. Show them,
    /// then report each with [`Alerts::delivered`].
    pub async fn sweep(
        &self,
        sweep: Sweep,
        settings: &RoutineSettings,
        now: i64,
    ) -> AppResult<Vec<InboxAlert>> {
        let (failures, labels) = self
            .db
            .call(move |s| {
                let failures = s.open_failures()?;
                let mut labels = Vec::new();
                let mut after: Option<InboxCursor> = None;
                loop {
                    let page = s.pending_labels(after.as_ref(), 200, now)?;
                    let done = page.items.len() < 200;
                    after = page.items.last().map(|l| InboxCursor {
                        expires_at: l.proposal.expires_at,
                        id: l.proposal.id.clone(),
                    });
                    labels.extend(page.items);
                    if done {
                        break;
                    }
                }
                Ok((failures, labels))
            })
            .await?;
        let alert = |on: bool| sweep == Sweep::Watch && on;
        let mut out = Vec::new();
        for group in failures {
            if self
                .claim(FAILURE, &group.id, alert(settings.alert_failures), now)
                .await?
            {
                out.push(failure_alert(&group));
            }
        }
        // New suggestions, by routine, in the order Inbox lists them.
        let mut fresh: BTreeMap<String, Vec<InboxLabel>> = BTreeMap::new();
        for label in labels {
            if self
                .claim(LABEL, &label.proposal.id, alert(settings.alert_labels), now)
                .await?
            {
                fresh
                    .entry(label.proposal.workflow_id.clone())
                    .or_default()
                    .push(label);
            }
        }
        out.extend(fresh.into_values().map(|labels| labels_alert(&labels)));
        Ok(out)
    }

    /// Records an item as seen; true if it was new and should alert.
    async fn claim(&self, kind: &'static str, id: &str, alert: bool, now: i64) -> AppResult<bool> {
        let id = id.to_string();
        let first = if alert {
            outcome::SENDING
        } else {
            outcome::QUIET
        };
        let claimed = self
            .db
            .call(move |s| s.claim_alert(kind, &id, first, now))
            .await?;
        Ok(claimed && alert)
    }

    /// Records whether the system showed `alert`. One it refused stays in
    /// Inbox and isn't tried again.
    pub async fn delivered(&self, alert: &InboxAlert, shown: bool) -> AppResult<()> {
        let alert = alert.clone();
        self.db
            .call(move |s| {
                let to = if shown {
                    outcome::SENT
                } else {
                    outcome::FAILED
                };
                for id in &alert.items {
                    s.alert_delivered(&alert.kind, id, to)?;
                }
                Ok(())
            })
            .await
    }

    /// Where opening an alert for item `id` goes now: its Inbox row while
    /// it waits, else the run it came from.
    pub async fn target(&self, kind: &str, id: &str, now: i64) -> AppResult<AlertTarget> {
        let (kind, id) = (kind.to_string(), id.to_string());
        self.db
            .call(move |s| {
                let (open, run_id) = match kind.as_str() {
                    FAILURE => match s.failure_group(&id)? {
                        Some(g) => (g.closed_at.is_none(), Some(g.latest_run)),
                        None => (false, None),
                    },
                    _ => match s.label_proposal(&id)? {
                        Some(p) => (p.state == "pending" && p.expires_at > now, Some(p.run_id)),
                        None => (false, None),
                    },
                };
                Ok(match (open, run_id) {
                    (true, _) | (false, None) => AlertTarget::Inbox { kind, id },
                    (false, Some(run_id)) => AlertTarget::Run { run_id },
                })
            })
            .await
    }
}

fn failure_alert(group: &FailureGroup) -> InboxAlert {
    let connection = group
        .connection
        .as_deref()
        .unwrap_or("a deleted connection");
    let body = match group.reason.as_str() {
        flow_core::Fault::REAUTHORIZE => format!(
            "GitHub refused “{connection}”, or it has no value saved. Set a new token in Settings → Connections."
        ),
        other => format!("“{connection}”: {other}"),
    };
    InboxAlert {
        kind: FAILURE.into(),
        items: vec![group.id.clone()],
        run_id: group.latest_run.clone(),
        title: format!("{} is failing", group.routine),
        body,
    }
}

fn labels_alert(labels: &[InboxLabel]) -> InboxAlert {
    let first = &labels[0];
    let body = match labels {
        [one] => format!(
            "Add “{}” to #{} {}?",
            one.proposal.label, one.proposal.number, one.proposal.title
        ),
        many => format!(
            "{} labels for {} to approve or skip in Inbox.",
            many.len(),
            first.proposal.repository
        ),
    };
    InboxAlert {
        kind: LABEL.into(),
        items: labels.iter().map(|l| l.proposal.id.clone()).collect(),
        run_id: first.proposal.run_id.clone(),
        title: format!("{} suggests labels", first.routine),
        body,
    }
}
