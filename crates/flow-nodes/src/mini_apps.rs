//! What nodes may read and add of mini apps (docs/MINI-APPS-PLAN.md,
//! Phases 1c, 3 and 3b): behind a trait, so this crate needn't know about
//! the database. **Mini app summary**, **Mini app submitted**, **Add to
//! mini app**, **Event availability** and **Email the patron** go through
//! [`MiniAppData`], which the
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunRef {
    pub run_id: String,
    pub workflow_id: String,
}

/// What **Email the patron** asks to send: one email about one record,
/// to the record's own address, at most once for this node.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EmailRequest {
    /// The mini app, by id or slug.
    pub app: String,
    /// The record's id (from the `record` input).
    pub record: String,
    /// The Email field to send to; empty: the app's first one.
    pub to: String,
    /// The Outlook connection, by name.
    pub connection: String,
    /// Templates for a confirmed record (or one with no event)…
    pub subject: String,
    pub body: String,
    /// …and for one that got no seat.
    pub full_subject: String,
    pub full_body: String,
    /// …and for one waiting on a waitlist (Phase 4).
    pub waitlist_subject: String,
    pub waitlist_body: String,
    /// Put it in the Inbox for approval instead of sending it.
    pub approve: bool,
    /// The run and node asking: with the app and record, what makes it
    /// one email.
    pub run: RunRef,
    pub node_id: String,
}

/// What **Email list members** asks to send: one email to each active
/// member of a list, at most once per member for this node
/// (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListEmailRequest {
    /// The list, by id or name.
    pub list: String,
    /// The Outlook connection, by name.
    pub connection: String,
    /// Templates: `{{ name }}`, `{{ email }}`, `{{ customer_id }}`,
    /// `{{ list.name }}`.
    pub subject: String,
    pub body: String,
    pub approve: bool,
    /// At most this many members this run.
    pub limit: u32,
    pub run: RunRef,
    pub node_id: String,
}

/// A mini app's form as **Ask with mini app** asks it: the current
/// revision's fields, ready for a page (a **Guest picks** Event field is a
/// choice of the events open now).
#[derive(Debug, Clone, PartialEq)]
pub struct AppForm {
    pub id: String,
    pub name: String,
    pub revision: i64,
    pub fields: Value,
    /// Other names a choice goes by, per field key: lower-cased name →
    /// the option's value (an Event field's events by name, since its
    /// options are their ids). Prefill uses them.
    pub aliases: Map<String, Value>,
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

    /// **Email the patron**: queues (or, to approve, proposes) the email
    /// for `req.record`, once per record and node, and sends it if it's
    /// due. Answers its outbox row; a second call for the same record and
    /// node answers the first one's row and sends nothing.
    async fn email(&self, _req: EmailRequest) -> Result<Value, String> {
        Err(UNAVAILABLE.into())
    }

    /// **Add to list** (`add` true) or **Remove from list**: `who` names a
    /// person `by` `person`, `customer_id`, `email` or `record`. Answers
    /// `{ member, changed }` (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2).
    async fn list_change(
        &self,
        _list: &str,
        _add: bool,
        _by: &str,
        _who: &str,
        _run: RunRef,
    ) -> Result<Value, String> {
        Err(UNAVAILABLE.into())
    }

    /// **Is on list**: `{ on, position, member }`.
    async fn list_check(&self, _list: &str, _by: &str, _who: &str) -> Result<Value, String> {
        Err(UNAVAILABLE.into())
    }

    /// **List members**: `{ members, count }`, active members in order.
    async fn list_members(&self, _list: &str, _limit: u32) -> Result<Value, String> {
        Err(UNAVAILABLE.into())
    }

    /// **List changed** run by hand: the list's latest change as the
    /// trigger emits it; `None` when it has none.
    async fn list_latest(&self, _list: &str) -> Result<Option<Value>, String> {
        Err(UNAVAILABLE.into())
    }

    /// **Email list members**: `{ sent, emails }`.
    async fn list_email(&self, _req: ListEmailRequest) -> Result<Value, String> {
        Err(UNAVAILABLE.into())
    }

    /// **Find records**: `{ records, count }`, each record as the store
    /// keeps it, `count` every match past the limit too. `query` is a
    /// `flow_store::mini_apps::FindQuery` as JSON (this crate sits beside
    /// the store, not above it).
    async fn find(&self, _app: &str, _query: Value) -> Result<Value, String> {
        Err(UNAVAILABLE.into())
    }

    /// **Ask with mini app**: the app's form to ask, from its current
    /// revision.
    async fn form(&self, _app: &str) -> Result<AppForm, String> {
        Err(UNAVAILABLE.into())
    }

    /// **Ask with mini app**'s **Save the answer as a record**: [`add`],
    /// checked against `revision` (the one that was asked) rather than the
    /// current one.
    ///
    /// [`add`]: MiniAppData::add
    async fn add_at(
        &self,
        _app: &str,
        _revision: i64,
        _values: Map<String, Value>,
        _run: RunRef,
    ) -> Result<Value, AddError> {
        Err(AddError::Failed(UNAVAILABLE.into()))
    }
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
