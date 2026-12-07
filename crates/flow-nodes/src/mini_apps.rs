//! What nodes may read and add of mini apps (docs/MINI-APPS-PLAN.md,
//! Phases 1c and 3): behind a trait, so this crate needn't know about the
//! database. **Mini app summary**, **Mini app submitted**, **Add to mini
//! app** and **Event availability** go through [`MiniAppData`], which the
//! app answers from its store (`flow-app`'s `MiniApps`); tests and
//! [`crate::NodeDeps::new`] have none.

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Map, Value};

/// One answer a record was refused for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    /// The field's key; empty when the problem isn't one field's.
    pub field: String,
    pub label: String,
    pub message: String,
}

/// Why **Add to mini app** added nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddError {
    /// The values didn't pass the app's checks.
    Invalid(Vec<FieldError>),
    /// Something else went wrong (the app is gone, the database failed).
    Failed(String),
}

impl AddError {
    /// `Email: Enter an email address; Event: Required`, as the Form
    /// trigger's page says it.
    pub fn message(&self) -> String {
        match self {
            Self::Invalid(errors) => errors
                .iter()
                .map(|e| match e.label.as_str() {
                    "" => e.message.clone(),
                    label => format!("{label}: {}", e.message),
                })
                .collect::<Vec<_>>()
                .join("; "),
            Self::Failed(e) => e.clone(),
        }
    }
}

/// The run a node adds a record from, for its `source_run` and the loop
/// guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRef {
    pub run_id: String,
    pub workflow_id: String,
}

/// Mini apps and events, as workflow nodes see them. A mini app is named
/// by its id, or by its URL slug (portable example files use slugs).
#[async_trait]
pub trait MiniAppData: Send + Sync {
    /// **Mini app summary**: the Overview's numbers for `app` (an id or a
    /// name), or with `event` (an id or a name) for that event across every
    /// mini app linked to it. What's wrong, in words, when neither is found.
    async fn summary(&self, app: &str, event: &str) -> Result<Value, String>;

    /// Checks `values` against the app's current revision and adds a
    /// record with source `workflow`. Answers the record as **Mini app
    /// submitted** emits it ([`submission`] has the shape).
    async fn add(
        &self,
        app: &str,
        values: Map<String, Value>,
        run: RunRef,
    ) -> Result<Value, AddError>;

    /// The app's newest record as **Mini app submitted** emits it, for a
    /// run started by hand; `None` when it has no records.
    async fn latest(&self, app: &str) -> Result<Option<Value>, String>;

    /// An event's seats right now, by id or exact name (case ignored):
    /// `{ open, quota, seats_taken, seats_left, full, event }`.
    async fn availability(&self, event: &str) -> Result<Value, String>;
}

/// No mini apps: outside the app (tests, plugins' own engines).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoMiniApps;

const UNAVAILABLE: &str = "mini apps need the app's database; run this workflow in MiniCoder";

#[async_trait]
impl MiniAppData for NoMiniApps {
    async fn summary(&self, _app: &str, _event: &str) -> Result<Value, String> {
        Err(UNAVAILABLE.into())
    }

    async fn add(&self, _: &str, _: Map<String, Value>, _: RunRef) -> Result<Value, AddError> {
        Err(AddError::Failed(UNAVAILABLE.into()))
    }

    async fn latest(&self, _: &str) -> Result<Option<Value>, String> {
        Err(UNAVAILABLE.into())
    }

    async fn availability(&self, _: &str) -> Result<Value, String> {
        Err(UNAVAILABLE.into())
    }
}

/// What **Mini app submitted** emits for a record, and its run's input:
/// each answer under its field's key, then `record` (the whole record,
/// with its `event`), `confirmation`, `source`, `status` and `reason`
/// (empty without an event) and `event` (null without one). `record` is
/// the stored record's JSON; `event` is `{ id, name, starts, ends,
/// location, quota, seats_left }`.
pub fn submission(record: &Value, event: Value) -> Value {
    let mut out = record["values"].as_object().cloned().unwrap_or_default();
    let mut whole = record.clone();
    whole["event"] = event.clone();
    let text = |k: &str| Value::String(record[k].as_str().unwrap_or("").to_string());
    out.insert("record".into(), whole);
    out.insert("confirmation".into(), text("confirmation"));
    out.insert("source".into(), text("source"));
    out.insert("status".into(), text("status"));
    out.insert("reason".into(), text("reason"));
    out.insert("event".into(), event);
    Value::Object(out)
}
