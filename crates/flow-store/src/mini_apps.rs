//! Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): saved forms that live
//! outside any workflow, each with its revisions and its records.
//!
//! A mini app's fields and settings are kept as immutable revisions: saving
//! a change writes a new one, and every record names the revision it was
//! checked against, so renaming or removing a field never rewrites old
//! answers. Records are only written by [`Store::add_record`], which checks
//! the values against the stated revision in the same transaction as the
//! insert. The check itself is the Form trigger's (`flow_nodes`), passed in
//! by the caller, since this crate sits below the nodes.
//!
//! An app whose settings link events (Phase 1b, `events.rs`) gives each
//! record an `event_id` and a `status`, decided in the insert's
//! transaction; a plain app leaves both null.

use std::collections::HashSet;

use flow_core::form::field_key;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::events::{
    self, EVENT_FIELD_TYPE, EventLink, EventMode, FullReason, RecordStatus, WhenFull,
};
use crate::{Result, Store, StoreError, now_ms};

fn delete_state(conn: &rusqlite::Connection, id: &str) -> Result<MiniAppDeleteState> {
    conn.query_row(
        "SELECT (SELECT COUNT(*) FROM mini_app_records WHERE app_id = ?1),
                (SELECT COUNT(*) FROM mini_app_numbers WHERE app_id = ?1)
         FROM mini_apps WHERE id = ?1",
        [id],
        |row| {
            Ok(MiniAppDeleteState {
                records: row.get(0)?,
                issued: row.get(1)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| not_found(id))
}

/// A mini app's settings, kept in each revision with its fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MiniAppSettings {
    /// Shown above the fields.
    pub description: String,
    /// The submit button's text.
    pub submit_label: String,
    /// Shown after a submission. `{{confirmation}}` is the record's number.
    pub thanks: String,
    /// `right away` or `with the result`, as the Form trigger takes it
    /// (with the result needs a listening workflow, Phase 5).
    pub respond: String,
    /// Optional organizer contact shown when a run fails after receiving answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub contact: Option<String>,
    /// When set, the page asks for it (Phase 5).
    pub access_code: String,
    /// Submissions a minute the page takes; 0 for no limit (Phase 5).
    #[ts(type = "number")]
    pub max_per_minute: u32,
    pub confirmation: ConfirmationFormat,
    /// The events its records are for (Phase 1b); none by default.
    pub event: EventLink,
    /// A number field the Overview sums, such as `guests` (Phase 1c).
    /// None: the linked event's **Counts seats by** field, if any.
    pub count_by: Option<String>,
    /// How sign-ups are matched to people, and whether records carry the
    /// person's customer ID (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1).
    pub people: crate::people::PeopleSettings,
    /// **Who can submit**: anyone, or a list's members (Phase 3).
    pub gate: Gate,
}

/// A form's **Who can submit** (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Gate {
    /// The list whose active members may submit; none: anyone.
    pub list_id: Option<String>,
    /// What someone not on the list is told. Empty: a default naming the list.
    pub message: String,
}

impl Default for MiniAppSettings {
    fn default() -> Self {
        Self {
            description: String::new(),
            submit_label: "Submit".into(),
            thanks: "Thanks, your answers were sent. Your confirmation number is {{confirmation}}."
                .into(),
            respond: "right away".into(),
            contact: None,
            access_code: String::new(),
            max_per_minute: 0,
            confirmation: ConfirmationFormat::default(),
            event: EventLink::default(),
            count_by: None,
            people: Default::default(),
            gate: Gate::default(),
        }
    }
}

/// How a record's confirmation number looks: `GALA-0042` or `GALA-7K3QX`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ConfirmationFormat {
    /// Empty: taken from the app's name when a record is added.
    pub prefix: String,
    pub style: ConfirmationStyle,
}

impl Default for ConfirmationFormat {
    fn default() -> Self {
        Self {
            prefix: String::new(),
            style: ConfirmationStyle::Random,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConfirmationStyle {
    /// The app's next number, with no gaps unless a record is deleted.
    InOrder,
    /// Five characters with no look-alikes, so nobody can guess how many
    /// others signed up or someone else's number. The default.
    Random,
}

impl crate::choice::Choice for ConfirmationStyle {
    const ALL: &'static [Self] = &[Self::InOrder, Self::Random];
    fn label(self) -> &'static str {
        match self {
            Self::InOrder => "In order",
            Self::Random => "Random",
        }
    }
}

/// A row of the mini apps list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MiniAppSummary {
    pub id: String,
    pub name: String,
    pub slug: String,
    #[ts(type = "number")]
    pub revision: i64,
    /// How many records it has.
    #[ts(type = "number")]
    pub records: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    /// Its page is served at `/apps/<slug>` by the runner (Phase 5).
    pub published: bool,
}

/// A mini app at its current revision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MiniApp {
    pub id: String,
    pub name: String,
    /// Its URL slug: `/apps/<slug>` once pages are published (Phase 5).
    pub slug: String,
    #[ts(type = "number")]
    pub revision: i64,
    /// The Form trigger's field list, unchanged.
    pub fields: Value,
    pub settings: MiniAppSettings,
    #[ts(type = "number")]
    pub records: i64,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    /// Its **Published** switch: the runner serves its page at
    /// `/apps/<slug>` while on (Phase 5). Not part of a revision.
    pub published: bool,
}

/// One revision's fields and settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Revision {
    pub app_id: String,
    pub revision: i64,
    pub fields: Value,
    pub settings: MiniAppSettings,
}

/// Where a record came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RecordSource {
    /// The published guest page, including older unclassified page records.
    Page,
    /// An organizer submission from **Try it**.
    Practice,
    /// **Add to mini app** in a run (Phase 3).
    Workflow,
    Import,
}

impl RecordSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Practice => "practice",
            Self::Workflow => "workflow",
            Self::Import => "import",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "practice" => Self::Practice,
            "workflow" => Self::Workflow,
            "import" => Self::Import,
            _ => Self::Page,
        }
    }
}

/// One accepted submission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MiniAppRecord {
    pub id: String,
    pub app_id: String,
    /// The revision its values were checked against.
    #[ts(type = "number")]
    pub revision: i64,
    /// Keyed by field key, typed as the Form trigger types answers.
    pub values: Value,
    pub source: RecordSource,
    /// The run that added it, for source `workflow`.
    pub source_run: Option<String>,
    pub confirmation: String,
    /// The event it's for (Phase 1b); null when the app links none.
    pub event_id: Option<String>,
    /// Whether it got a seat; null when it names no event.
    pub status: Option<RecordStatus>,
    /// Why it's `full`.
    pub reason: Option<FullReason>,
    /// Seats it holds: 0 unless `confirmed`.
    #[ts(type = "number")]
    pub seats: i64,
    #[ts(type = "number")]
    pub created_at: i64,
    /// The person it belongs to (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1);
    /// null when its form doesn't match people or it has no contact details.
    #[serde(default)]
    pub person_id: Option<String>,
}

/// The record set a user reviewed before deleting an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MiniAppDeleteState {
    #[ts(type = "number")]
    pub records: i64,
    /// The count of confirmation numbers ever issued. They are never reused,
    /// so replacing a record also changes the state when the live count is equal.
    #[ts(type = "number")]
    pub issued: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "status", rename_all = "snake_case")]
#[ts(export)]
pub enum MiniAppDeleteResult {
    Deleted {
        #[ts(type = "number")]
        records: i64,
    },
    Changed {
        current: MiniAppDeleteState,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RecordSourceFilter {
    Page,
    Practice,
    ExcludePractice,
    Workflow,
    Import,
}

/// Which records to list: newest first, `limit` at a time from `after`
/// (a page's `next`), received in `[from, to)` and matching `search`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct RecordQuery {
    pub after: Option<String>,
    #[ts(type = "number | null")]
    pub limit: Option<u32>,
    /// Milliseconds since the epoch, inclusive.
    #[ts(type = "number | null")]
    pub from: Option<i64>,
    /// Milliseconds since the epoch, exclusive.
    #[ts(type = "number | null")]
    pub to: Option<i64>,
    /// A confirmation number, or text in any answer (case ignored).
    pub search: Option<String>,
    pub source: Option<RecordSourceFilter>,
    /// Only records for this event (an Overview session, #319).
    pub event_id: Option<String>,
}

/// How **Find records** (Phase 4) compares one field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FindOp {
    /// The answer is the value: text ignoring case and the spaces around
    /// it, a number as a number, a checkbox as `true` / `false`, and a
    /// Multiple choice when one of its choices is.
    Equals,
    /// The answer has the value in it (case ignored); a Multiple choice
    /// when one of its choices does.
    Contains,
    /// No answer: missing, null, blank text or no choices.
    IsEmpty,
}

/// One filter of **Find records**: a field, how to compare, and the
/// value (already filled in from its template).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FindFilter {
    pub field: String,
    pub op: FindOp,
    #[serde(default)]
    pub value: String,
}

/// What **Find records** asks: every filter must match, in
/// `[created_after, created_before)`, sorted by when they arrived, at most
/// `limit` of them (default [`FIND_DEFAULT`], at most [`FIND_MAX`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct FindQuery {
    pub filters: Vec<FindFilter>,
    /// Milliseconds since the epoch, inclusive.
    #[ts(type = "number | null")]
    pub created_after: Option<i64>,
    /// Milliseconds since the epoch, exclusive.
    #[ts(type = "number | null")]
    pub created_before: Option<i64>,
    /// Oldest first; newest first by default.
    pub oldest_first: bool,
    #[ts(type = "number | null")]
    pub limit: Option<u32>,
}

/// What **Find records** found: up to the limit, and how many match in all.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub records: Vec<MiniAppRecord>,
    pub count: i64,
}

/// Records **Find records** answers when no limit is set, and the most.
pub const FIND_DEFAULT: u32 = 20;
pub const FIND_MAX: u32 = 500;

/// One page of records.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordPage {
    pub records: Vec<MiniAppRecord>,
    /// Pass as `after` for the next page; null on the last.
    pub next: Option<String>,
    /// How many records match the filters, across every page.
    pub total: i64,
}

/// A new record, before it's checked.
pub struct NewRecord<'a> {
    pub app_id: &'a str,
    /// The revision to check against.
    pub revision: i64,
    pub values: &'a Map<String, Value>,
    pub source: RecordSource,
    pub source_run: Option<&'a str>,
    /// The workflow `source_run` belongs to: its **Mini app submitted**
    /// triggers don't start again for this record (the loop guard).
    pub source_workflow: Option<&'a str>,
}

/// The kind of **Mini app submitted** nodes (`flow_nodes::kinds::MINI_APP`;
/// this crate sits below the nodes).
pub const SUBMITTED_KIND: &str = "trigger.mini_app";

/// A run a new record is owed: one per record and listening trigger node,
/// written in the record's own transaction (Phase 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingStart {
    /// The record, or for a list change the change's id.
    pub record_id: String,
    /// The mini app, or for a list change the list's id.
    pub app_id: String,
    pub workflow_id: String,
    pub node_id: String,
    pub kind: StartKind,
}

/// What a start is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum StartKind {
    /// A new record, for **Mini app submitted**.
    #[default]
    Record,
    /// A list member joined, left, was promoted or expired, for **List
    /// changed** (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2).
    ListChange,
}

/// What became of a [`PendingStart`] once it was claimed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    /// Its run started.
    Started { run_id: String },
    /// It couldn't start yet (too many runs going): claim it again later.
    Retry,
    /// It won't start (its triggers were turned off, the workflow can't
    /// run): kept with the reason.
    Dropped { reason: String },
}

/// A start as it stands, for tests and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartRow {
    pub workflow_id: String,
    pub node_id: String,
    /// `pending`, `claimed`, `started` or `dropped`.
    pub state: String,
    pub run_id: Option<String>,
    pub error: Option<String>,
}

/// Checks a submission against a revision's fields: the typed values, or
/// what's wrong, in words for the person filling the form.
pub type Check<'a> =
    &'a dyn Fn(&Value, &Map<String, Value>) -> std::result::Result<Map<String, Value>, String>;

/// Records a page holds when the query names no limit, and the most it may.
pub const DEFAULT_PAGE: u32 = 50;
pub const MAX_PAGE: u32 = 500;

/// Characters of a random confirmation number: no 0/O or 1/I.
const RANDOM_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

/// `Gala RSVP!` → `gala-rsvp`: letters, digits, `-` and `_`, as a Form
/// trigger's path keeps them, lower-cased, everything else one `-`.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// `Gala RSVP` → `GALA`: the name's first word, up to six letters or
/// digits, upper-cased.
pub fn default_prefix(name: &str) -> String {
    let p: String = name
        .split_whitespace()
        .next()
        .unwrap_or("")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(6)
        .collect::<String>()
        .to_ascii_uppercase();
    if p.is_empty() { "APP".into() } else { p }
}

fn random_code() -> String {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    bytes[..5]
        .iter()
        .map(|b| RANDOM_ALPHABET[(*b as usize) % RANDOM_ALPHABET.len()] as char)
        .collect()
}

/// A gate names a list that exists.
fn validate_gate(conn: &rusqlite::Connection, settings: &MiniAppSettings) -> Result<()> {
    if let Some(list) = settings
        .gate
        .list_id
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        crate::lists::list_in(conn, list).map_err(|_| {
            StoreError::Invalid(format!(
                "Who can submit: there's no list “{list}”; pick one, or let anyone submit"
            ))
        })?;
    }
    Ok(())
}

/// Refuses a record from someone who isn't an active member of the
/// form's gate list, checked by its Email field (else its Phone field) in
/// the record's own transaction (Phase 3).
fn check_gate(
    tx: &rusqlite::Connection,
    rev: &Revision,
    values: &Map<String, Value>,
) -> Result<()> {
    let Some(list) = rev
        .settings
        .gate
        .list_id
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    else {
        return Ok(());
    };
    let list = crate::lists::list_in(tx, list)?;
    let c = crate::people::contact(&rev.fields, &rev.settings.people, values);
    let member: bool = match (&c.email, &c.phone) {
        (None, None) => false,
        (email, phone) => tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM list_members m JOIN people p ON p.id = m.person_id
               WHERE m.list_id = ?1 AND m.state = 'active'
                 AND ((?2 IS NOT NULL AND p.email = ?2) OR (?3 IS NOT NULL AND p.phone = ?3)))",
            params![list.id, email, phone],
            |r| r.get(0),
        )?,
    };
    if member {
        return Ok(());
    }
    let message = rev.settings.gate.message.trim();
    Err(StoreError::Invalid(if message.is_empty() {
        format!(
            "Sorry, this form is only for people on the {} list",
            list.name
        )
    } else {
        message.to_string()
    }))
}

fn validate_event_link(settings: &MiniAppSettings) -> Result<()> {
    if settings.event.mode == EventMode::One
        && settings
            .event
            .event_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .is_none()
    {
        return Err(StoreError::Invalid(
            "Pick an event in Settings, or set Event to None".into(),
        ));
    }
    Ok(())
}

fn is_truthy_flag(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "yes" | "on" | "1"
        ),
        _ => false,
    }
}

fn has_choice_options(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|o| o.as_str())
            .any(|o| !o.trim().is_empty()),
        Some(Value::String(text)) => text.lines().any(|o| !o.trim().is_empty()),
        _ => false,
    }
}

fn validate_fields(fields: &Value) -> Result<()> {
    let Some(items) = fields.as_array() else {
        return Ok(());
    };
    let mut keys = HashSet::new();
    for f in items {
        if let Some(key) = field_key(f) {
            if !keys.insert(key.clone()) {
                return Err(StoreError::Invalid(format!(
                    "Use a unique key for each field. “{key}” appears more than once."
                )));
            }
        }
        let ty = f.get("type").and_then(Value::as_str).unwrap_or("").trim();
        if !matches!(ty, "select" | "multiple") {
            continue;
        }
        if f.get("required").is_some_and(is_truthy_flag) && !has_choice_options(f.get("options")) {
            let label = f
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    f.get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or(if ty == "multiple" {
                    "Multiple choice"
                } else {
                    "Choice"
                });
            return Err(StoreError::Invalid(format!(
                "Add at least one choice for required field “{label}”"
            )));
        }
    }
    Ok(())
}

impl Store {
    /// Makes a mini app at revision 1. An empty `slug` comes from the name,
    /// with `-2`, `-3`… added if another app has it.
    pub fn create_mini_app(
        &self,
        name: &str,
        slug: &str,
        fields: &Value,
        settings: &MiniAppSettings,
    ) -> Result<MiniApp> {
        let name = clean_name(name)?;
        validate_fields(fields)?;
        validate_event_link(settings)?;
        validate_gate(&self.conn, settings)?;
        let transaction = self.begin_if_needed()?;
        let tx = &self.conn;
        let slug = match slugify(slug) {
            s if s.is_empty() => free_slug(tx, &slugify(&name), None)?,
            s => {
                slug_free(tx, &s, None)?;
                s
            }
        };
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_ms();
        tx.execute(
            "INSERT INTO mini_apps (id, name, slug, revision, next_number, created_at, updated_at)
             VALUES (?1, ?2, ?3, 1, 1, ?4, ?4)",
            params![id, name, slug, now],
        )?;
        insert_revision(tx, &id, 1, fields, settings, now)?;
        if let Some(tx) = transaction {
            tx.commit()?;
        }
        self.mini_app(&id)
    }

    /// Saves a mini app's name, slug, fields and settings. A new revision
    /// is written only when the fields or settings changed.
    pub fn save_mini_app(
        &self,
        id: &str,
        name: &str,
        slug: &str,
        fields: &Value,
        settings: &MiniAppSettings,
    ) -> Result<MiniApp> {
        let name = clean_name(name)?;
        validate_fields(fields)?;
        validate_event_link(settings)?;
        validate_gate(&self.conn, settings)?;
        let slug = match slugify(slug) {
            s if s.is_empty() => {
                return Err(StoreError::Invalid("Give the mini app a URL slug".into()));
            }
            s => s,
        };
        let transaction = self.begin_if_needed()?;
        let tx = &self.conn;
        let current = revision_in(tx, id, None)?;
        slug_free(tx, &slug, Some(id))?;
        let now = now_ms();
        let revision = if current.fields == *fields && current.settings == *settings {
            current.revision
        } else {
            let next = current.revision + 1;
            insert_revision(tx, id, next, fields, settings, now)?;
            next
        };
        tx.execute(
            "UPDATE mini_apps SET name = ?2, slug = ?3, revision = ?4, updated_at = ?5 WHERE id = ?1",
            params![id, name, slug, revision, now],
        )?;
        if let Some(tx) = transaction {
            tx.commit()?;
        }
        self.mini_app(id)
    }

    /// A mini app at its current revision.
    pub fn mini_app(&self, id: &str) -> Result<MiniApp> {
        let row = self
            .conn
            .query_row(
                "SELECT a.id, a.name, a.slug, a.revision, a.created_at, a.updated_at,
                        r.fields, r.settings,
                        (SELECT COUNT(*) FROM mini_app_records WHERE app_id = a.id),
                        a.published
                 FROM mini_apps a
                 JOIN mini_app_revisions r ON r.app_id = a.id AND r.revision = a.revision
                 WHERE a.id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, bool>(9)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| not_found(id))?;
        let (
            id,
            name,
            slug,
            revision,
            created_at,
            updated_at,
            fields,
            settings,
            records,
            published,
        ) = row;
        Ok(MiniApp {
            id,
            name,
            slug,
            revision,
            fields: serde_json::from_str(&fields)?,
            settings: serde_json::from_str(&settings)?,
            records,
            created_at,
            updated_at,
            published,
        })
    }

    /// Every mini app, most recently edited first.
    pub fn mini_apps(&self) -> Result<Vec<MiniAppSummary>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT a.id, a.name, a.slug, a.revision, a.updated_at,
                    (SELECT COUNT(*) FROM mini_app_records WHERE app_id = a.id),
                    a.published
             FROM mini_apps a ORDER BY a.updated_at DESC, a.created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(MiniAppSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                slug: r.get(2)?,
                revision: r.get(3)?,
                updated_at: r.get(4)?,
                records: r.get(5)?,
                published: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One revision of a mini app; `None` for its current one.
    pub fn mini_app_revision(&self, id: &str, revision: Option<i64>) -> Result<Revision> {
        let tx = self.conn.unchecked_transaction()?;
        revision_in(&tx, id, revision)
    }

    pub fn mini_app_delete_state(&self, id: &str) -> Result<MiniAppDeleteState> {
        delete_state(&self.conn, id)
    }

    /// Deletes the app and its records only if the confirmed record set still
    /// matches. Checking inside the write transaction excludes concurrent adds.
    pub fn delete_mini_app(
        &self,
        id: &str,
        confirmed: MiniAppDeleteState,
    ) -> Result<MiniAppDeleteResult> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let current = delete_state(&tx, id)?;
        if current != confirmed {
            return Ok(MiniAppDeleteResult::Changed { current });
        }
        // Its confirmed records' seats go back to their events.
        tx.execute(
            "UPDATE events SET seats_taken = MAX(0, seats_taken - (
               SELECT COALESCE(SUM(seats), 0) FROM mini_app_records
               WHERE app_id = ?1 AND event_id = events.id))
             WHERE id IN (SELECT event_id FROM mini_app_records WHERE app_id = ?1)",
            [id],
        )?;
        if tx.execute("DELETE FROM mini_apps WHERE id = ?1", [id])? == 0 {
            return Err(not_found(id));
        }
        tx.execute("DELETE FROM mini_app_revisions WHERE app_id = ?1", [id])?;
        tx.execute("DELETE FROM mini_app_records WHERE app_id = ?1", [id])?;
        tx.execute("DELETE FROM mini_app_numbers WHERE app_id = ?1", [id])?;
        tx.execute("DELETE FROM mini_app_starts WHERE app_id = ?1", [id])?;
        tx.commit()?;
        Ok(MiniAppDeleteResult::Deleted {
            records: current.records,
        })
    }

    /// Checks `record.values` against its revision with `check` and, if
    /// they pass, adds the record with a new confirmation number, all in
    /// one transaction. The only way a record is written.
    ///
    /// When the revision links events, the same transaction finds the
    /// record's event, decides its status and takes its seats. It starts as
    /// `IMMEDIATE`, so another connection adding a record waits for this one
    /// to commit instead of reading the same seat count.
    pub fn add_record(&self, record: NewRecord, check: Check) -> Result<MiniAppRecord> {
        self.add_record_at(record, check, now_ms())
    }

    /// [`Store::add_record`] for a record that arrived at `at`, such as
    /// one imported from a spreadsheet: it's checked, seated and numbered
    /// the same way, as of that time. A time in the future is refused.
    pub fn import_record(&self, record: NewRecord, check: Check, at: i64) -> Result<MiniAppRecord> {
        if at > now_ms() {
            return Err(StoreError::Invalid(
                "A record can't arrive in the future".into(),
            ));
        }
        self.add_record_at(record, check, at)
    }

    fn add_record_at(&self, record: NewRecord, check: Check, now: i64) -> Result<MiniAppRecord> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let rev = revision_in(&tx, record.app_id, Some(record.revision))?;
        let mut values = check(&rev.fields, record.values).map_err(StoreError::Invalid)?;
        check_gate(&tx, &rev, &values)?;
        // Its person, found or made in the same transaction. Practice
        // submissions too, so **Try it** behaves as the page will: a
        // waitlist needs a person to put in line, and reserved seats are
        // for a list's people.
        let person = {
            let people = &rev.settings.people;
            let c = crate::people::contact(&rev.fields, people, &values);
            crate::people::link(&tx, people.match_by, &c, now)?
        };
        let mut overflow = None;
        let mut seating = match pick_event(&tx, &rev, &mut values, now)? {
            None => None,
            Some(event) => {
                let seats = events::seats_for(event.seats_by.as_deref(), &values);
                let priority = match &person {
                    Some((p, _)) => crate::waitlist::is_priority(&tx, &event, p)?,
                    None => false,
                };
                let seating = events::take_seats(&tx, &event, seats, now, priority)?;
                // An event with a waitlist replaces the form's When full.
                let waits =
                    event.overflow_list.is_some() && seating.reason == Some(FullReason::NoSeats);
                if seating.status == RecordStatus::Full
                    && !waits
                    && rev.settings.event.when_full == WhenFull::Refuse
                    && matches!(record.source, RecordSource::Page | RecordSource::Practice)
                {
                    return Err(StoreError::Invalid(full_message(
                        &event.name,
                        seating.reason,
                    )));
                }
                if waits {
                    overflow = Some(event);
                }
                Some(seating)
            }
        };
        let name: String = tx.query_row(
            "SELECT name FROM mini_apps WHERE id = ?1",
            [record.app_id],
            |r| r.get(0),
        )?;
        let confirmation = issue_number(&tx, record.app_id, &name, &rev.settings.confirmation)?;
        if let Some((_, customer_id)) = &person
            && rev.settings.people.customer_id
        {
            values.insert("customer_id".into(), Value::String(customer_id.clone()));
        }
        // Past the quota with a waitlist: it waits (Phase 4). Without a
        // person to put in line, it stays full.
        let overflow = overflow.filter(|_| person.is_some());
        if overflow.is_some()
            && let Some(s) = seating.as_mut()
        {
            s.status = RecordStatus::Waitlisted;
        }
        let out = MiniAppRecord {
            id: uuid::Uuid::new_v4().to_string(),
            app_id: record.app_id.to_string(),
            revision: rev.revision,
            values: Value::Object(values),
            source: record.source,
            source_run: record.source_run.map(str::to_string),
            confirmation,
            event_id: seating.as_ref().map(|s| s.event_id.clone()),
            status: seating.as_ref().map(|s| s.status),
            reason: seating.as_ref().and_then(|s| s.reason),
            seats: seating.as_ref().map_or(0, |s| s.seats),
            created_at: now,
            person_id: person.map(|(id, _)| id),
        };
        tx.execute(
            "INSERT INTO mini_app_records
               (id, app_id, revision, \"values\", source, source_run, confirmation,
                event_id, status, reason, seats, created_at, person_id, reserved_seats)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                out.id,
                out.app_id,
                out.revision,
                serde_json::to_string(&out.values)?,
                out.source.as_str(),
                out.source_run,
                out.confirmation,
                out.event_id,
                out.status.map(RecordStatus::as_str),
                out.reason.map(FullReason::as_str),
                out.seats,
                out.created_at,
                out.person_id,
                seating.as_ref().map_or(0, |s| s.reserved),
            ],
        )?;
        if let (Some(event), Some(person)) = (&overflow, &out.person_id) {
            crate::waitlist::join(
                &tx,
                event,
                person,
                &out.id,
                &crate::lists::ChangeContext {
                    reason: &format!("waiting for a seat on {}", event.name),
                    run_id: record.source_run,
                    workflow_id: record.source_workflow,
                },
                now,
            )?;
        }
        // Rule lists on this form follow its records (Phase 6).
        crate::lists::record_changed(&tx, &out.app_id, now)?;
        // The runs it starts, in the same transaction: a crash keeps both
        // or neither. Imported records arrived earlier and start none.
        let slug: String = tx.query_row(
            "SELECT slug FROM mini_apps WHERE id = ?1",
            [record.app_id],
            |r| r.get(0),
        )?;
        let starts = match record.source {
            RecordSource::Import => Vec::new(),
            _ => listeners(&tx, record.app_id, &slug, record.source_workflow)?,
        };
        for (workflow_id, node_id, routine) in starts {
            tx.execute(
                "INSERT OR IGNORE INTO mini_app_starts
                   (record_id, app_id, workflow_id, node_id, state, created_at, routine)
                 VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6)",
                params![out.id, out.app_id, workflow_id, node_id, now, routine],
            )?;
        }
        tx.commit()?;
        Ok(out)
    }

    /// A mini app's id from its id or its slug.
    pub fn mini_app_id(&self, id_or_slug: &str) -> Result<String> {
        self.conn
            .query_row(
                "SELECT id FROM mini_apps WHERE id = ?1
                 UNION ALL SELECT id FROM mini_apps WHERE slug = ?1 LIMIT 1",
                [id_or_slug.trim()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| not_found(id_or_slug))
    }

    /// The names of the workflows with a node bound to this mini app (by
    /// id or slug), in name order.
    pub fn mini_app_users(&self, app_id: &str) -> Result<Vec<String>> {
        let slug: String = self
            .conn
            .query_row("SELECT slug FROM mini_apps WHERE id = ?1", [app_id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| not_found(app_id))?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT w.name FROM workflows w, json_each(w.graph, '$.nodes') n
             WHERE json_extract(n.value, '$.config.miniApp') IN (?1, ?2)
             ORDER BY w.name",
        )?;
        let rows = stmt.query_map(params![app_id, slug], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// An app's newest record, if it has any.
    pub fn latest_record(&self, app_id: &str) -> Result<Option<MiniAppRecord>> {
        self.conn
            .query_row(
                "SELECT id, app_id, revision, \"values\", source, source_run, confirmation,
                        event_id, status, reason, seats, created_at, person_id
                 FROM mini_app_records WHERE app_id = ?1
                 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [app_id],
                record_row,
            )
            .optional()?
            .transpose()
    }

    /// Claims every pending start the editor owes (workflows whose
    /// triggers are on), oldest first: each is claimed once, whichever
    /// process asks.
    pub fn claim_starts(&self) -> Result<Vec<PendingStart>> {
        self.claim_starts_of(false)
    }

    /// Claims every pending start the background runner owes (published
    /// routines, Phase 5), oldest first.
    pub fn claim_routine_starts(&self) -> Result<Vec<PendingStart>> {
        self.claim_starts_of(true)
    }

    fn claim_starts_of(&self, routine: bool) -> Result<Vec<PendingStart>> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let claimed = {
            let mut stmt = tx.prepare(
                "UPDATE mini_app_starts SET state = 'claimed'
                 WHERE state = 'pending' AND routine = ?1
                 RETURNING record_id, app_id, workflow_id, node_id, created_at, rowid, kind",
            )?;
            let rows = stmt.query_map([routine], |r| {
                Ok((
                    PendingStart {
                        record_id: r.get(0)?,
                        app_id: r.get(1)?,
                        workflow_id: r.get(2)?,
                        node_id: r.get(3)?,
                        kind: match r.get::<_, String>(6)?.as_str() {
                            "list_change" => StartKind::ListChange,
                            _ => StartKind::Record,
                        },
                    },
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?;
            let mut out: Vec<_> = rows.collect::<rusqlite::Result<_>>()?;
            out.sort_by_key(|(_, at, seq)| (*at, *seq));
            out.into_iter().map(|(s, _, _)| s).collect()
        };
        tx.commit()?;
        Ok(claimed)
    }

    /// Records what became of a claimed start.
    pub fn settle_start(&self, start: &PendingStart, outcome: &StartOutcome) -> Result<()> {
        let (state, run_id, error) = match outcome {
            StartOutcome::Started { run_id } => ("started", Some(run_id.as_str()), None),
            StartOutcome::Retry => ("pending", None, None),
            StartOutcome::Dropped { reason } => ("dropped", None, Some(reason.as_str())),
        };
        self.conn.execute(
            "UPDATE mini_app_starts SET state = ?4, run_id = ?5, error = ?6
             WHERE record_id = ?1 AND workflow_id = ?2 AND node_id = ?3",
            params![
                start.record_id,
                start.workflow_id,
                start.node_id,
                state,
                run_id,
                error
            ],
        )?;
        Ok(())
    }

    /// After a restart: the editor's starts claimed by a process that
    /// stopped before it started their run are pending again. Returns how
    /// many.
    pub fn recover_starts(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE mini_app_starts SET state = 'pending' WHERE state = 'claimed' AND routine = 0",
            [],
        )?)
    }

    /// [`Store::recover_starts`] for the background runner's starts. Their
    /// admission is keyed by record, so one admitted before the stop isn't
    /// queued twice.
    pub fn recover_routine_starts(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE mini_app_starts SET state = 'pending' WHERE state = 'claimed' AND routine = 1",
            [],
        )?)
    }

    /// Turns a mini app's **Published** switch on or off.
    pub fn set_mini_app_published(&self, id: &str, published: bool) -> Result<MiniApp> {
        if self.conn.execute(
            "UPDATE mini_apps SET published = ?2 WHERE id = ?1",
            params![id, published],
        )? == 0
        {
            return Err(not_found(id));
        }
        self.mini_app(id)
    }

    /// Whether any mini app is published: the runner runs while one is.
    pub fn any_mini_app_published(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM mini_apps WHERE published = 1)",
            [],
            |r| r.get(0),
        )?)
    }

    /// The mini app whose slug is exactly `slug`, as its page is addressed.
    pub fn mini_app_by_slug(&self, slug: &str) -> Result<Option<MiniApp>> {
        let id: Option<String> = self
            .conn
            .query_row("SELECT id FROM mini_apps WHERE slug = ?1", [slug], |r| {
                r.get(0)
            })
            .optional()?;
        id.map(|id| self.mini_app(&id)).transpose()
    }

    /// The published routines listening to the app (workflow ids), whose
    /// runs a page submission admits.
    pub fn mini_app_routines(&self, app_id: &str) -> Result<Vec<String>> {
        let slug: String = self
            .conn
            .query_row("SELECT slug FROM mini_apps WHERE id = ?1", [app_id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| not_found(app_id))?;
        published_listeners(&self.conn, app_id, &slug)
    }

    /// The starts a record is owed or got, by workflow and node.
    pub fn record_starts(&self, record_id: &str) -> Result<Vec<StartRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT workflow_id, node_id, state, run_id, error FROM mini_app_starts
             WHERE record_id = ?1 ORDER BY workflow_id, node_id",
        )?;
        let rows = stmt.query_map([record_id], |r| {
            Ok(StartRow {
                workflow_id: r.get(0)?,
                node_id: r.get(1)?,
                state: r.get(2)?,
                run_id: r.get(3)?,
                error: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A page of a mini app's records, newest first.
    pub fn records(&self, app_id: &str, query: &RecordQuery) -> Result<RecordPage> {
        let limit = query.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
        let after = match &query.after {
            None => None,
            Some(c) => Some(parse_cursor(c)?),
        };
        let search = query
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                format!(
                    "%{}%",
                    s.replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                )
            });
        let source = match query.source {
            None => None,
            Some(RecordSourceFilter::ExcludePractice) => Some("exclude_practice"),
            Some(RecordSourceFilter::Page) => Some(RecordSource::Page.as_str()),
            Some(RecordSourceFilter::Practice) => Some(RecordSource::Practice.as_str()),
            Some(RecordSourceFilter::Workflow) => Some(RecordSource::Workflow.as_str()),
            Some(RecordSourceFilter::Import) => Some(RecordSource::Import.as_str()),
        };
        // Keep the guest page filter consistent with RecordSource::parse for older rows.
        let filter = "app_id = ?1
            AND (?2 IS NULL OR created_at >= ?2)
            AND (?3 IS NULL OR created_at < ?3)
            AND CASE ?5
                WHEN 'exclude_practice' THEN source != 'practice'
                WHEN 'page' THEN source NOT IN ('practice', 'workflow', 'import')
                ELSE (?5 IS NULL OR source = ?5)
            END
            AND (?4 IS NULL OR confirmation LIKE ?4 ESCAPE '\\'
                 OR EXISTS (SELECT 1 FROM json_tree(mini_app_records.\"values\")
                            WHERE type = 'text' AND value LIKE ?4 ESCAPE '\\'))
            AND (?9 IS NULL OR event_id = ?9)";
        let total: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM mini_app_records WHERE {filter}"),
            params![
                app_id,
                query.from,
                query.to,
                search,
                source,
                None::<i64>,
                None::<i64>,
                None::<i64>,
                query.event_id
            ],
            |r| r.get(0),
        )?;
        let (after_at, after_seq) = after.unzip();
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT id, app_id, revision, \"values\", source, source_run, confirmation,
                    event_id, status, reason, seats, created_at, person_id, rowid
             FROM mini_app_records
             WHERE {filter}
               AND (?6 IS NULL OR created_at < ?6 OR (created_at = ?6 AND rowid < ?7))
             ORDER BY created_at DESC, rowid DESC
             LIMIT ?8"
        ))?;
        let rows = stmt.query_map(
            params![
                app_id,
                query.from,
                query.to,
                search,
                source,
                after_at,
                after_seq,
                limit + 1,
                query.event_id
            ],
            |r| Ok((record_row(r)?, r.get::<_, i64>(13)?)),
        )?;
        let mut records = Vec::new();
        let mut cursors = Vec::new();
        for row in rows {
            let (record, seq) = row?;
            cursors.push(format!(
                "{}.{seq}",
                record.as_ref().map_or(0, |r| r.created_at)
            ));
            records.push(record?);
        }
        let next = if records.len() > limit as usize {
            records.truncate(limit as usize);
            cursors.get(limit as usize - 1).cloned()
        } else {
            None
        };
        Ok(RecordPage {
            records,
            next,
            total,
        })
    }

    /// **Find records**: an app's records matching every filter of
    /// `query`, through the `(app_id, created_at)` index plus a JSON
    /// filter on each record's values. `count` is every match, past the
    /// limit too.
    pub fn find_records(&self, app_id: &str, query: &FindQuery) -> Result<Found> {
        use rusqlite::types::Value as Sql;
        let limit = query.limit.unwrap_or(FIND_DEFAULT).clamp(1, FIND_MAX);
        let (filter, mut args) = find_filter(app_id, query)?;
        let arg = |args: &mut Vec<Sql>, v: Sql| {
            args.push(v);
            args.len()
        };
        let count: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM mini_app_records WHERE {filter}"),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )?;
        let order = if query.oldest_first { "ASC" } else { "DESC" };
        let l = arg(&mut args, Sql::Integer(limit.into()));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, app_id, revision, \"values\", source, source_run, confirmation,
                    event_id, status, reason, seats, created_at, person_id
             FROM mini_app_records
             WHERE {filter}
             ORDER BY created_at {order}, rowid {order}
             LIMIT ?{l}"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), record_row)?;
        let mut records = Vec::new();
        for row in rows {
            records.push(row??);
        }
        Ok(Found { records, count })
    }

    /// Field definitions from earlier revisions that still have records.
    pub fn record_field_history(&self, app_id: &str, current: i64) -> Result<Vec<Value>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rev.fields FROM mini_app_revisions rev
             WHERE rev.app_id = ?1 AND rev.revision < ?2
               AND rev.revision IN (SELECT DISTINCT revision FROM mini_app_records WHERE app_id = ?1)
             ORDER BY rev.revision DESC",
        )?;
        let rows = stmt.query_map(params![app_id, current], |row| row.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }

    /// Every record matching `query`'s filters, newest first (its paging
    /// is ignored): for the CSV.
    pub fn all_records(&self, app_id: &str, query: &RecordQuery) -> Result<Vec<MiniAppRecord>> {
        let mut query = RecordQuery {
            after: None,
            limit: Some(MAX_PAGE),
            ..query.clone()
        };
        let mut out = Vec::new();
        loop {
            let page = self.records(app_id, &query)?;
            out.extend(page.records);
            match page.next {
                Some(next) => query.after = Some(next),
                None => return Ok(out),
            }
        }
    }

    pub fn record(&self, id: &str) -> Result<MiniAppRecord> {
        self.conn
            .query_row(
                "SELECT id, app_id, revision, \"values\", source, source_run, confirmation,
                        event_id, status, reason, seats, created_at, person_id
                 FROM mini_app_records WHERE id = ?1",
                [id],
                record_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::Invalid(format!("record `{id}` not found")))?
    }

    /// Deletes one record. Its confirmation number is never given out
    /// again, and the seats it held go back to its event, where its
    /// waitlist moves up into them in the same transaction (Phase 4). A
    /// `full` record is never confirmed by this; a `waitlisted` one leaves
    /// its list.
    pub fn delete_record(&self, id: &str) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let held: Option<(Option<String>, i64)> = tx
            .query_row(
                "SELECT event_id, seats FROM mini_app_records WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((event_id, seats)) = held else {
            return Err(StoreError::Invalid(format!("record `{id}` not found")));
        };
        let now = now_ms();
        let app: String = tx.query_row(
            "SELECT app_id FROM mini_app_records WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        crate::waitlist::record_deleted(&tx, id, now)?;
        tx.execute("DELETE FROM mini_app_records WHERE id = ?1", [id])?;
        crate::lists::record_changed(&tx, &app, now)?;
        if let Some(event_id) = event_id
            && seats > 0
        {
            events::give_back(&tx, &event_id, seats)?;
            // The freed seats go to the waitlist, in this transaction.
            crate::waitlist::promote(&tx, &event_id, now)?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// The `WHERE` clause **Find records** filters by, over `mini_app_records`
/// unaliased, and its arguments: shared with rule lists (people and lists,
/// Phase 6) so a rule matches exactly what Find records would.
pub(crate) fn find_filter(
    app_id: &str,
    query: &FindQuery,
) -> Result<(String, Vec<rusqlite::types::Value>)> {
    use rusqlite::types::Value as Sql;
    let mut args: Vec<Sql> = vec![
        Sql::Text(app_id.to_string()),
        query.created_after.map_or(Sql::Null, Sql::Integer),
        query.created_before.map_or(Sql::Null, Sql::Integer),
    ];
    let mut filter = String::from(
        "app_id = ?1 AND (?2 IS NULL OR created_at >= ?2) AND (?3 IS NULL OR created_at < ?3)",
    );
    let arg = |args: &mut Vec<Sql>, v: Sql| {
        args.push(v);
        args.len()
    };
    for f in &query.filters {
        let key = f.field.trim();
        if key.is_empty() {
            return Err(StoreError::Invalid(
                "Each filter needs a field to look at".into(),
            ));
        }
        let k = arg(&mut args, Sql::Text(key.to_string()));
        // `j` is the answer under the key; a Multiple choice is
        // compared choice by choice.
        let clause = match f.op {
            FindOp::IsEmpty => format!(
                "NOT EXISTS (SELECT 1 FROM json_each(mini_app_records.\"values\") j
                       WHERE j.key = ?{k} AND j.type != 'null'
                         AND NOT (j.type = 'text' AND trim(j.value) = '')
                         AND NOT (j.type = 'array' AND json_array_length(j.value) = 0))"
            ),
            FindOp::Equals => {
                let text = f.value.trim();
                let t = arg(&mut args, Sql::Text(text.to_string()));
                let n = arg(
                    &mut args,
                    text.parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .map_or(Sql::Null, Sql::Real),
                );
                let b = arg(
                    &mut args,
                    match text.to_ascii_lowercase().as_str() {
                        "true" | "yes" => Sql::Text("true".into()),
                        "false" | "no" => Sql::Text("false".into()),
                        _ => Sql::Null,
                    },
                );
                format!(
                    "EXISTS (SELECT 1 FROM json_each(mini_app_records.\"values\") j
                           WHERE j.key = ?{k} AND (
                             (j.type = 'text' AND trim(j.value) = ?{t} COLLATE NOCASE)
                             OR (j.type IN ('integer', 'real') AND j.value = ?{n})
                             OR (j.type IN ('true', 'false') AND j.type = ?{b})
                             OR (j.type = 'array' AND EXISTS (
                                   SELECT 1 FROM json_each(j.value) c
                                   WHERE trim(c.value) = ?{t} COLLATE NOCASE))))"
                )
            }
            FindOp::Contains => {
                let like = format!(
                    "%{}%",
                    f.value
                        .trim()
                        .replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                );
                let l = arg(&mut args, Sql::Text(like));
                format!(
                    "EXISTS (SELECT 1 FROM json_each(mini_app_records.\"values\") j
                           WHERE j.key = ?{k} AND (
                             (j.type != 'array' AND CAST(j.value AS TEXT) LIKE ?{l} ESCAPE '\\')
                             OR (j.type = 'array' AND EXISTS (
                                   SELECT 1 FROM json_each(j.value) c
                                   WHERE CAST(c.value AS TEXT) LIKE ?{l} ESCAPE '\\'))))"
                )
            }
        };
        filter.push_str(" AND ");
        filter.push_str(&clause);
    }
    Ok((filter, args))
}

/// "Sorry, *Gala Night* is full": what a guest is told when a record for
/// `event` can't take a seat.
pub fn full_message(event: &str, reason: Option<FullReason>) -> String {
    match reason {
        Some(FullReason::Closed) => format!("Sorry, registration for {event} is closed"),
        _ => format!("Sorry, {event} is full"),
    }
}

/// The event a new record is for, by the revision's link: its one event,
/// or the one the guest's **Event** answer names among the ticked events
/// (the answer is then stored as the event's name). None for a plain form,
/// or an optional Event field left empty.
fn pick_event(
    tx: &Transaction,
    rev: &Revision,
    values: &mut Map<String, Value>,
    now: i64,
) -> Result<Option<events::Event>> {
    let link = &rev.settings.event;
    match link.mode {
        EventMode::None => Ok(None),
        EventMode::One => {
            let id = link
                .event_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| {
                    StoreError::Invalid(
                        "No event is selected for this form; pick one in its Settings".into(),
                    )
                })?;
            match events::event_in(tx, id, now)? {
                Some(e) => Ok(Some(e)),
                None => Err(StoreError::Invalid(
                    "This form's event was deleted; pick another in its Settings".into(),
                )),
            }
        }
        EventMode::GuestPicks => {
            let Some((key, label)) = events::event_field(&rev.fields) else {
                return Err(StoreError::Invalid(format!(
                    "This form lets guests pick an event but has no {EVENT_FIELD_TYPE} field; add one in its Settings"
                )));
            };
            let answer = match values.get(&key) {
                Some(Value::String(s)) => s.trim().to_string(),
                Some(Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            };
            if answer.is_empty() {
                return Ok(None);
            }
            let mut allowed = Vec::new();
            for id in &link.event_ids {
                if let Some(e) = events::event_in(tx, id, now)? {
                    allowed.push(e);
                }
            }
            let event = events::match_event(&answer, &allowed)
                .map_err(|e| StoreError::Invalid(format!("{label}: {e}")))?
                .clone();
            values.insert(key, Value::String(event.name.clone()));
            Ok(Some(event))
        }
    }
}

/// The **Mini app submitted** nodes a new record of `app_id` starts,
/// bound to the app by id or slug, except `source_workflow`'s (a record a
/// run adds doesn't start that workflow again), each with whether the
/// background runner owns it:
///
/// - in every workflow whose triggers are on and that isn't published
///   (the editor starts these), and
/// - in every published routine's active revision (Phase 5: the runner
///   admits these into its queue, with the editor closed).
fn listeners(
    tx: &Transaction,
    app_id: &str,
    slug: &str,
    source_workflow: Option<&str>,
) -> Result<Vec<(String, String, bool)>> {
    let mut stmt = tx.prepare_cached(
        "SELECT w.id, json_extract(n.value, '$.id'), 0
         FROM workflows w, json_each(w.graph, '$.nodes') n
         WHERE w.triggers_enabled = 1
           AND w.id IS NOT ?4
           AND NOT EXISTS (SELECT 1 FROM published p WHERE p.workflow_id = w.id)
           AND json_extract(n.value, '$.kind') = ?1
           AND json_extract(n.value, '$.config.miniApp') IN (?2, ?3)
         UNION ALL
         SELECT p.workflow_id, json_extract(n.value, '$.id'), 1
         FROM published p
         JOIN workflow_revisions r ON r.id = p.revision_id,
              json_each(r.graph, '$.nodes') n
         WHERE p.workflow_id IS NOT ?4
           AND json_extract(n.value, '$.kind') = ?1
           AND json_extract(n.value, '$.config.miniApp') IN (?2, ?3)
         ORDER BY 1, 2",
    )?;
    let rows = stmt.query_map(
        params![SUBMITTED_KIND, app_id, slug, source_workflow],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The published routines whose active revision listens to `app_id` (by
/// id or slug) with **Mini app submitted**, by workflow id.
fn published_listeners(
    conn: &rusqlite::Connection,
    app_id: &str,
    slug: &str,
) -> Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT p.workflow_id
         FROM published p
         JOIN workflow_revisions r ON r.id = p.revision_id,
              json_each(r.graph, '$.nodes') n
         WHERE json_extract(n.value, '$.kind') = ?1
           AND json_extract(n.value, '$.config.miniApp') IN (?2, ?3)
         ORDER BY 1",
    )?;
    let rows = stmt.query_map(params![SUBMITTED_KIND, app_id, slug], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn not_found(id: &str) -> StoreError {
    StoreError::Invalid(format!("mini app `{id}` not found"))
}

fn clean_name(name: &str) -> Result<String> {
    match name.trim() {
        "" => Err(StoreError::Invalid("Give the mini app a name".into())),
        n => Ok(n.to_string()),
    }
}

/// Refuses `slug` if another app than `except` has it.
fn slug_free(tx: &rusqlite::Connection, slug: &str, except: Option<&str>) -> Result<()> {
    let taken: Option<String> = tx
        .query_row(
            "SELECT name FROM mini_apps WHERE slug = ?1 AND id IS NOT ?2",
            params![slug, except],
            |r| r.get(0),
        )
        .optional()?;
    match taken {
        Some(name) => Err(StoreError::Invalid(format!(
            "The URL slug `{slug}` is taken by “{name}”"
        ))),
        None => Ok(()),
    }
}

/// `base`, or `base-2`, `base-3`… whichever no app has yet.
fn free_slug(tx: &rusqlite::Connection, base: &str, except: Option<&str>) -> Result<String> {
    let base = if base.is_empty() { "app" } else { base };
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            base.to_string()
        } else {
            format!("{base}-{n}")
        };
        if slug_free(tx, &candidate, except).is_ok() {
            return Ok(candidate);
        }
        n += 1;
    }
}

fn insert_revision(
    tx: &rusqlite::Connection,
    app_id: &str,
    revision: i64,
    fields: &Value,
    settings: &MiniAppSettings,
    now: i64,
) -> Result<()> {
    if !fields.is_array() {
        return Err(StoreError::Invalid("A mini app's fields are a list".into()));
    }
    tx.execute(
        "INSERT INTO mini_app_revisions (app_id, revision, fields, settings, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            app_id,
            revision,
            serde_json::to_string(fields)?,
            serde_json::to_string(settings)?,
            now
        ],
    )?;
    Ok(())
}

fn revision_in(tx: &rusqlite::Connection, app_id: &str, revision: Option<i64>) -> Result<Revision> {
    let current: i64 = tx
        .query_row(
            "SELECT revision FROM mini_apps WHERE id = ?1",
            [app_id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| not_found(app_id))?;
    let revision = revision.unwrap_or(current);
    let (fields, settings): (String, String) = tx
        .query_row(
            "SELECT fields, settings FROM mini_app_revisions WHERE app_id = ?1 AND revision = ?2",
            params![app_id, revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| {
            StoreError::Invalid(format!("mini app `{app_id}` has no revision {revision}"))
        })?;
    Ok(Revision {
        app_id: app_id.to_string(),
        revision,
        fields: serde_json::from_str(&fields)?,
        settings: serde_json::from_str(&settings)?,
    })
}

/// The next confirmation number for an app, written to its issued numbers
/// so it's never given out again, even once its record is deleted.
fn issue_number(
    tx: &Transaction,
    app_id: &str,
    name: &str,
    format: &ConfirmationFormat,
) -> Result<String> {
    let prefix = match format.prefix.trim() {
        "" => default_prefix(name),
        p => p.to_string(),
    };
    for _ in 0..100 {
        let number = match format.style {
            ConfirmationStyle::InOrder => {
                let n: i64 = tx.query_row(
                    "UPDATE mini_apps SET next_number = next_number + 1 WHERE id = ?1
                     RETURNING next_number - 1",
                    [app_id],
                    |r| r.get(0),
                )?;
                format!("{prefix}-{n:04}")
            }
            ConfirmationStyle::Random => format!("{prefix}-{}", random_code()),
        };
        let fresh = tx.execute(
            "INSERT OR IGNORE INTO mini_app_numbers (app_id, confirmation) VALUES (?1, ?2)",
            params![app_id, number],
        )?;
        if fresh == 1 {
            return Ok(number);
        }
    }
    Err(StoreError::Invalid(
        "couldn't find a free confirmation number".into(),
    ))
}

fn parse_cursor(c: &str) -> Result<(i64, i64)> {
    c.split_once('.')
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
        .ok_or_else(|| StoreError::Invalid(format!("bad page cursor `{c}`")))
}

pub(crate) fn record_row(r: &rusqlite::Row) -> rusqlite::Result<Result<MiniAppRecord>> {
    let values: String = r.get(3)?;
    let source: String = r.get(4)?;
    let (id, app_id, revision) = (r.get(0)?, r.get(1)?, r.get(2)?);
    let (source_run, confirmation, event_id) = (r.get(5)?, r.get(6)?, r.get(7)?);
    let status: Option<String> = r.get(8)?;
    let reason: Option<String> = r.get(9)?;
    let (seats, created_at, person_id) = (r.get(10)?, r.get(11)?, r.get(12)?);
    Ok(serde_json::from_str(&values)
        .map_err(StoreError::from)
        .map(|values| MiniAppRecord {
            id,
            app_id,
            revision,
            values,
            source: RecordSource::parse(&source),
            source_run,
            confirmation,
            event_id,
            status: status.as_deref().and_then(RecordStatus::parse),
            reason: reason.as_deref().and_then(FullReason::parse),
            seats,
            created_at,
            person_id,
        }))
}

/// Mini apps, their revisions and records (docs/MINI-APPS-PLAN.md, Phase
/// 1). `mini_app_numbers` keeps every confirmation number given out, so
/// none is reused; `next_number` is the next **In order** one.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE mini_apps (
        id           TEXT PRIMARY KEY,
        name         TEXT NOT NULL,
        slug         TEXT NOT NULL UNIQUE,
        revision     INTEGER NOT NULL,
        next_number  INTEGER NOT NULL DEFAULT 1,
        created_at   INTEGER NOT NULL,
        updated_at   INTEGER NOT NULL
    );
    CREATE TABLE mini_app_revisions (
        app_id      TEXT NOT NULL,
        revision    INTEGER NOT NULL,
        fields      TEXT NOT NULL,
        settings    TEXT NOT NULL,
        created_at  INTEGER NOT NULL,
        PRIMARY KEY (app_id, revision)
    );
    CREATE TABLE mini_app_records (
        id            TEXT PRIMARY KEY,
        app_id        TEXT NOT NULL,
        revision      INTEGER NOT NULL,
        \"values\"      TEXT NOT NULL,
        source        TEXT NOT NULL,
        source_run    TEXT,
        confirmation  TEXT NOT NULL,
        event_id      TEXT,
        status        TEXT,
        created_at    INTEGER NOT NULL
    );
    CREATE INDEX mini_app_records_by_time ON mini_app_records (app_id, created_at);
    CREATE UNIQUE INDEX mini_app_records_by_confirmation ON mini_app_records (app_id, confirmation);
    CREATE TABLE mini_app_numbers (
        app_id        TEXT NOT NULL,
        confirmation  TEXT NOT NULL,
        PRIMARY KEY (app_id, confirmation)
    );";

/// Phase 3: the runs each record is owed, one per listening **Mini app
/// submitted** node, written with the record. `pending` until the app
/// claims it, then `started` (with its run) or `dropped` (with why).
pub(crate) const MIGRATION_STARTS: &str = "
    CREATE TABLE mini_app_starts (
        record_id    TEXT NOT NULL,
        app_id       TEXT NOT NULL,
        workflow_id  TEXT NOT NULL,
        node_id      TEXT NOT NULL,
        state        TEXT NOT NULL,
        run_id       TEXT,
        error        TEXT,
        created_at   INTEGER NOT NULL,
        PRIMARY KEY (record_id, workflow_id, node_id)
    );
    CREATE INDEX mini_app_starts_by_state ON mini_app_starts (state, created_at);";

/// Phase 5: a mini app's **Published** switch, and which starts belong to
/// the background runner (a published routine's) rather than the editor.
pub(crate) const MIGRATION_PUBLISH: &str = "
    ALTER TABLE mini_apps ADD COLUMN published INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE mini_app_starts ADD COLUMN routine INTEGER NOT NULL DEFAULT 0;";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields() -> Value {
        json!([
            { "label": "Name", "name": "name", "type": "text", "required": true },
            { "label": "Email", "name": "email", "type": "email", "required": true },
            { "label": "Phone", "name": "phone", "type": "text" }
        ])
    }

    /// A stand-in for the Form trigger's check: `email` must have an `@`,
    /// and only the revision's keys are kept.
    fn check(
        fields: &Value,
        values: &Map<String, Value>,
    ) -> std::result::Result<Map<String, Value>, String> {
        let mut out = Map::new();
        for f in fields.as_array().unwrap() {
            let key = f["name"].as_str().unwrap();
            let v = values.get(key).cloned().unwrap_or(json!(""));
            if key == "email" && !v.as_str().unwrap_or("").contains('@') {
                return Err("Email: Enter an email address".into());
            }
            out.insert(key.into(), v);
        }
        Ok(out)
    }

    fn add(store: &Store, app: &MiniApp, values: Value) -> Result<MiniAppRecord> {
        store.add_record(
            NewRecord {
                app_id: &app.id,
                revision: app.revision,
                values: values.as_object().unwrap(),
                source: RecordSource::Page,
                source_run: None,
                source_workflow: None,
            },
            &check,
        )
    }

    fn set_time(store: &Store, id: &str, at: i64) {
        store
            .conn
            .execute(
                "UPDATE mini_app_records SET created_at = ?2 WHERE id = ?1",
                params![id, at],
            )
            .unwrap();
    }

    fn gala(store: &Store) -> MiniApp {
        store
            .create_mini_app("Gala RSVP", "", &fields(), &MiniAppSettings::default())
            .unwrap()
    }

    #[test]
    fn apps_save_new_revisions_only_when_fields_or_settings_change() {
        let store = Store::open_in_memory().unwrap();
        let app = gala(&store);
        assert_eq!((app.slug.as_str(), app.revision), ("gala-rsvp", 1));
        let second = store
            .create_mini_app("Gala RSVP", "", &json!([]), &MiniAppSettings::default())
            .unwrap();
        assert_eq!(second.slug, "gala-rsvp-2", "a free slug is found");
        assert!(
            store
                .save_mini_app(
                    &second.id,
                    "x",
                    "gala-rsvp",
                    &json!([]),
                    &MiniAppSettings::default()
                )
                .unwrap_err()
                .to_string()
                .contains("taken by “Gala RSVP”")
        );

        // A rename alone keeps the revision.
        let renamed = store
            .save_mini_app(&app.id, "Gala night RSVP", "gala", &fields(), &app.settings)
            .unwrap();
        assert_eq!((renamed.revision, renamed.slug.as_str()), (1, "gala"));

        let mut changed = fields();
        changed[2]["label"] = json!("Contact number");
        let saved = store
            .save_mini_app(&app.id, &renamed.name, "gala", &changed, &app.settings)
            .unwrap();
        assert_eq!(saved.revision, 2);
        assert_eq!(saved.fields, changed);
        let settings = MiniAppSettings {
            submit_label: "RSVP".into(),
            ..app.settings.clone()
        };
        let saved = store
            .save_mini_app(&app.id, &renamed.name, "gala", &changed, &settings)
            .unwrap();
        assert_eq!(saved.revision, 3);
        // Old revisions stay as they were.
        assert_eq!(
            store.mini_app_revision(&app.id, Some(1)).unwrap().fields,
            fields()
        );
        assert_eq!(store.mini_apps().unwrap().len(), 2);
    }

    #[test]
    fn records_are_checked_against_the_revision_they_name() {
        let store = Store::open_in_memory().unwrap();
        let app = gala(&store);
        let err = add(&store, &app, json!({ "name": "Ada", "email": "nope" })).unwrap_err();
        assert_eq!(err.to_string(), "Email: Enter an email address");
        let ada = add(
            &store,
            &app,
            json!({ "name": "Ada", "email": "ada@example.com", "phone": "555", "x": 1 }),
        )
        .unwrap();
        assert_eq!(
            ada.values,
            json!({ "name": "Ada", "email": "ada@example.com", "phone": "555" })
        );
        assert_eq!(ada.revision, 1);
        assert!(ada.confirmation.starts_with("GALA-") && ada.confirmation.len() == 10);
        assert!(!ada.confirmation[5..].contains(['0', 'O', '1', 'I']));

        // A revision that doesn't exist is refused, not guessed.
        let wrong = store.add_record(
            NewRecord {
                app_id: &app.id,
                revision: 9,
                values: &Map::new(),
                source: RecordSource::Page,
                source_run: None,
                source_workflow: None,
            },
            &check,
        );
        assert!(wrong.unwrap_err().to_string().contains("no revision 9"));

        // Removing a field keeps old records' values; new ones lack it.
        let fewer = json!([fields()[0], fields()[1]]);
        let app2 = store
            .save_mini_app(&app.id, &app.name, &app.slug, &fewer, &app.settings)
            .unwrap();
        let bo = add(
            &store,
            &app2,
            json!({ "name": "Bo", "email": "bo@example.com", "phone": "1" }),
        )
        .unwrap();
        assert_eq!(
            bo.values,
            json!({ "name": "Bo", "email": "bo@example.com" })
        );
        assert_eq!(store.record(&ada.id).unwrap().values["phone"], "555");
        assert_eq!(store.mini_app(&app.id).unwrap().records, 2);
    }

    #[test]
    fn in_order_numbers_have_no_gaps_and_are_never_reused() {
        let store = Store::open_in_memory().unwrap();
        let settings = MiniAppSettings {
            confirmation: ConfirmationFormat {
                prefix: String::new(),
                style: ConfirmationStyle::InOrder,
            },
            ..Default::default()
        };
        let app = store
            .create_mini_app("Gala RSVP", "", &fields(), &settings)
            .unwrap();
        let ok = json!({ "name": "A", "email": "a@b.co" });
        let a = add(&store, &app, ok.clone()).unwrap();
        // A refused record takes no number.
        add(&store, &app, json!({ "email": "x" })).unwrap_err();
        let b = add(&store, &app, ok.clone()).unwrap();
        assert_eq!(
            (a.confirmation.as_str(), b.confirmation.as_str()),
            ("GALA-0001", "GALA-0002")
        );
        store.delete_record(&b.id).unwrap();
        assert_eq!(
            add(&store, &app, ok.clone()).unwrap().confirmation,
            "GALA-0003"
        );

        let custom = MiniAppSettings {
            confirmation: ConfirmationFormat {
                prefix: "RSVP".into(),
                style: ConfirmationStyle::InOrder,
            },
            ..Default::default()
        };
        let app = store
            .save_mini_app(&app.id, &app.name, &app.slug, &fields(), &custom)
            .unwrap();
        assert_eq!(add(&store, &app, ok).unwrap().confirmation, "RSVP-0004");
        assert_eq!(default_prefix("  gala night"), "GALA");
        assert_eq!(default_prefix("!!"), "APP");
        assert_eq!(slugify(" Gala RSVP / 2026! "), "gala-rsvp-2026");
    }

    #[test]
    fn records_page_newest_first_with_date_and_text_filters() {
        let store = Store::open_in_memory().unwrap();
        let app = gala(&store);
        let mut ids = Vec::new();
        for i in 0..7 {
            let r = add(
                &store,
                &app,
                json!({ "name": format!("Guest {i}"), "email": format!("g{i}@example.com") }),
            )
            .unwrap();
            // Two share a time, so the cursor has to break the tie.
            set_time(&store, &r.id, 1_000 + (i / 2) * 100);
            ids.push(r.id);
        }
        let names = |page: &RecordPage| -> Vec<String> {
            page.records
                .iter()
                .map(|r| r.values["name"].as_str().unwrap().to_string())
                .collect()
        };

        let mut query = RecordQuery {
            limit: Some(3),
            ..Default::default()
        };
        let mut seen = Vec::new();
        loop {
            let page = store.records(&app.id, &query).unwrap();
            assert_eq!(page.total, 7);
            seen.extend(names(&page));
            match page.next {
                Some(n) => query.after = Some(n),
                None => break,
            }
        }
        assert_eq!(
            seen,
            [
                "Guest 6", "Guest 5", "Guest 4", "Guest 3", "Guest 2", "Guest 1", "Guest 0"
            ]
        );

        // [1100, 1300): guests 2–5.
        let range = RecordQuery {
            from: Some(1_100),
            to: Some(1_300),
            ..Default::default()
        };
        let page = store.records(&app.id, &range).unwrap();
        assert_eq!(
            (names(&page), page.total),
            (
                vec![
                    "Guest 5".to_string(),
                    "Guest 4".into(),
                    "Guest 3".into(),
                    "Guest 2".into()
                ],
                4
            )
        );

        // Text in any answer, or the confirmation number; `%` is literal.
        let by_text = RecordQuery {
            search: Some("g3@EXAMPLE".into()),
            ..Default::default()
        };
        assert_eq!(
            names(&store.records(&app.id, &by_text).unwrap()),
            ["Guest 3"]
        );
        let number = store.record(&ids[4]).unwrap().confirmation;
        let by_number = RecordQuery {
            search: Some(number[5..].to_lowercase()),
            ..Default::default()
        };
        assert_eq!(
            names(&store.records(&app.id, &by_number).unwrap()),
            ["Guest 4"]
        );
        let literal = RecordQuery {
            search: Some("%".into()),
            ..Default::default()
        };
        assert_eq!(store.records(&app.id, &literal).unwrap().total, 0);
        assert!(
            store
                .records(
                    &app.id,
                    &RecordQuery {
                        after: Some("x".into()),
                        ..Default::default()
                    }
                )
                .is_err()
        );

        assert_eq!(store.all_records(&app.id, &range).unwrap().len(), 4);

        // One event's records only (#319).
        for id in [&ids[1], &ids[5]] {
            store
                .conn
                .execute(
                    "UPDATE mini_app_records SET event_id = 'morning' WHERE id = ?1",
                    params![id],
                )
                .unwrap();
        }
        let morning = RecordQuery {
            event_id: Some("morning".into()),
            ..Default::default()
        };
        let page = store.records(&app.id, &morning).unwrap();
        assert_eq!(
            (names(&page), page.total),
            (vec!["Guest 5".to_string(), "Guest 1".into()], 2)
        );
        assert_eq!(store.all_records(&app.id, &morning).unwrap().len(), 2);
    }

    #[test]
    fn deleting_an_app_takes_its_records() {
        let store = Store::open_in_memory().unwrap();
        let app = gala(&store);
        let other = store
            .create_mini_app("Workshop", "", &fields(), &MiniAppSettings::default())
            .unwrap();
        add(&store, &app, json!({ "name": "A", "email": "a@b.co" })).unwrap();
        add(&store, &app, json!({ "name": "B", "email": "b@b.co" })).unwrap();
        add(&store, &other, json!({ "name": "C", "email": "c@b.co" })).unwrap();
        let confirmed = store.mini_app_delete_state(&app.id).unwrap();
        assert_eq!(
            store.delete_mini_app(&app.id, confirmed).unwrap(),
            MiniAppDeleteResult::Deleted { records: 2 }
        );
        assert!(store.mini_app(&app.id).is_err());
        assert!(store.delete_mini_app(&app.id, confirmed).is_err());
        assert_eq!(
            store
                .records(&app.id, &RecordQuery::default())
                .unwrap()
                .total,
            0
        );
        assert_eq!(
            store
                .records(&other.id, &RecordQuery::default())
                .unwrap()
                .total,
            1
        );
    }

    /// A workflow whose node `node` of `kind` is bound to `app`.
    fn listening(store: &Store, id: &str, kind: &str, app: &str, on: bool) -> flow_core::Workflow {
        let wf: flow_core::Workflow = serde_json::from_value(json!({
            "id": id, "name": id,
            "nodes": [{ "id": "n", "kind": kind, "position": { "x": 0, "y": 0 },
                        "config": { "miniApp": app } }],
            "edges": []
        }))
        .unwrap();
        store.import(&wf).unwrap();
        store.set_triggers_enabled(id, on).unwrap();
        wf
    }

    #[test]
    fn the_published_switch_is_kept_outside_revisions() {
        let store = Store::open_in_memory().unwrap();
        let app = store
            .create_mini_app("Gala RSVP", "", &fields(), &MiniAppSettings::default())
            .unwrap();
        assert!(!app.published);
        assert!(!store.any_mini_app_published().unwrap());
        let on = store.set_mini_app_published(&app.id, true).unwrap();
        assert!(on.published);
        assert_eq!(on.revision, app.revision, "publishing makes no revision");
        assert!(store.any_mini_app_published().unwrap());
        assert!(store.mini_apps().unwrap()[0].published);
        let found = store.mini_app_by_slug("gala-rsvp").unwrap().unwrap();
        assert_eq!(found.id, app.id);
        assert!(
            store.mini_app_by_slug(&app.id).unwrap().is_none(),
            "only by slug"
        );
        assert!(store.mini_app_by_slug("nope").unwrap().is_none());
        // Saving keeps the switch.
        let saved = store
            .save_mini_app(&app.id, "Gala RSVP 2", "gala", &fields(), &app.settings)
            .unwrap();
        assert!(saved.published);
        assert!(
            !store
                .set_mini_app_published(&app.id, false)
                .unwrap()
                .published
        );
        assert!(store.set_mini_app_published("missing", true).is_err());
    }

    #[test]
    fn a_record_owes_each_listening_trigger_one_start() {
        let store = Store::open_in_memory().unwrap();
        let app = store
            .create_mini_app("Gala RSVP", "", &fields(), &MiniAppSettings::default())
            .unwrap();
        listening(&store, "by-id", SUBMITTED_KIND, &app.id, true);
        listening(&store, "by-slug", SUBMITTED_KIND, "gala-rsvp", true);
        listening(&store, "off", SUBMITTED_KIND, &app.id, false);
        listening(&store, "adder", "output.mini_app_add", &app.id, true);
        let published = listening(&store, "published", SUBMITTED_KIND, &app.id, true);
        store.publish(&published, &[], now_ms()).unwrap();

        let ada = add(
            &store,
            &app,
            json!({ "name": "Ada", "email": "ada@example.com" }),
        )
        .unwrap();
        let owed: Vec<_> = store
            .record_starts(&ada.id)
            .unwrap()
            .into_iter()
            .map(|s| (s.workflow_id, s.state))
            .collect();
        assert_eq!(
            owed,
            [
                ("by-id".into(), "pending".into()),
                ("by-slug".into(), "pending".into()),
                ("published".into(), "pending".into())
            ],
            "triggers that are off and other kinds aren't owed one"
        );

        // The published routine's start is the runner's, not the editor's.
        let routine = store.claim_routine_starts().unwrap();
        assert_eq!(routine.len(), 1);
        assert_eq!(routine[0].workflow_id, "published");
        assert_eq!(store.recover_routine_starts().unwrap(), 1);
        assert_eq!(
            store.recover_starts().unwrap(),
            0,
            "the editor's are its own"
        );
        assert_eq!(store.claim_routine_starts().unwrap().len(), 1);
        assert_eq!(store.mini_app_routines(&app.id).unwrap(), ["published"]);

        // Claimed once: a second claim (another process) gets nothing.
        let claimed = store.claim_starts().unwrap();
        assert_eq!(claimed.len(), 2);
        assert!(store.claim_starts().unwrap().is_empty());
        store
            .settle_start(
                &claimed[0],
                &StartOutcome::Started {
                    run_id: "r1".into(),
                },
            )
            .unwrap();
        store
            .settle_start(&claimed[1], &StartOutcome::Retry)
            .unwrap();
        assert_eq!(store.claim_starts().unwrap(), [claimed[1].clone()]);
        // A process that stopped holding a claim gives it back on restart.
        assert_eq!(store.recover_starts().unwrap(), 1);
        assert_eq!(store.claim_starts().unwrap().len(), 1);
        let rows = store.record_starts(&ada.id).unwrap();
        assert_eq!(rows[0].run_id.as_deref(), Some("r1"));

        // The loop guard: a record a run of `by-id` adds doesn't start it.
        let values = json!({ "name": "Bo", "email": "bo@example.com" });
        let bo = store
            .add_record(
                NewRecord {
                    app_id: &app.id,
                    revision: app.revision,
                    values: values.as_object().unwrap(),
                    source: RecordSource::Workflow,
                    source_run: Some("run-of-by-id"),
                    source_workflow: Some("by-id"),
                },
                &check,
            )
            .unwrap();
        let owed: Vec<_> = store
            .record_starts(&bo.id)
            .unwrap()
            .into_iter()
            .map(|s| s.workflow_id)
            .collect();
        assert_eq!(owed, ["by-slug", "published"]);

        // A refused record owes nothing, and nor does an imported one.
        assert!(add(&store, &app, json!({ "name": "Cy", "email": "nope" })).is_err());
        let dee = json!({ "name": "Dee", "email": "dee@example.com" });
        let imported = store
            .import_record(
                NewRecord {
                    app_id: &app.id,
                    revision: app.revision,
                    values: dee.as_object().unwrap(),
                    source: RecordSource::Import,
                    source_run: None,
                    source_workflow: None,
                },
                &check,
                now_ms() - 60_000,
            )
            .unwrap();
        assert!(store.record_starts(&imported.id).unwrap().is_empty());
        assert_eq!(store.claim_starts().unwrap().len(), 1, "only Bo's start");

        let users = store.mini_app_users(&app.id).unwrap();
        assert_eq!(users, ["adder", "by-id", "by-slug", "off", "published"]);
        assert_eq!(store.mini_app_id("gala-rsvp").unwrap(), app.id);
        assert_eq!(store.latest_record(&app.id).unwrap().unwrap().id, bo.id);
    }

    #[test]
    fn one_event_requires_selection_and_distinguishes_unselected_from_deleted() {
        let store = Store::open_in_memory().unwrap();
        let unselected = MiniAppSettings {
            event: EventLink {
                mode: EventMode::One,
                event_id: None,
                ..Default::default()
            },
            ..Default::default()
        };
        let err = store
            .create_mini_app("Gala RSVP", "", &fields(), &unselected)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Pick an event in Settings, or set Event to None"
        );

        let app = store
            .create_mini_app("Gala RSVP", "", &fields(), &MiniAppSettings::default())
            .unwrap();
        let save_err = store
            .save_mini_app(&app.id, &app.name, &app.slug, &fields(), &unselected)
            .unwrap_err();
        assert_eq!(
            save_err.to_string(),
            "Pick an event in Settings, or set Event to None"
        );

        let rev_with = |event_id: Option<&str>, revision: i64| {
            let settings = MiniAppSettings {
                event: EventLink {
                    mode: EventMode::One,
                    event_id: event_id.map(str::to_string),
                    ..Default::default()
                },
                ..Default::default()
            };
            let tx = store.conn.unchecked_transaction().unwrap();
            insert_revision(&tx, &app.id, revision, &fields(), &settings, now_ms()).unwrap();
            tx.commit().unwrap();
        };

        // Revision 2: One event with no event chosen.
        rev_with(None, 2);
        let values = json!({ "name": "Ada", "email": "ada@example.com" });
        let missing_err = store
            .add_record(
                NewRecord {
                    app_id: &app.id,
                    revision: 2,
                    values: values.as_object().unwrap(),
                    source: RecordSource::Page,
                    source_run: None,
                    source_workflow: None,
                },
                &check,
            )
            .unwrap_err();
        assert_eq!(
            missing_err.to_string(),
            "No event is selected for this form; pick one in its Settings"
        );

        // Revision 3: One event pointing to an event that no longer exists.
        rev_with(Some("deleted-event-id"), 3);
        let deleted_err = store
            .add_record(
                NewRecord {
                    app_id: &app.id,
                    revision: 3,
                    values: values.as_object().unwrap(),
                    source: RecordSource::Page,
                    source_run: None,
                    source_workflow: None,
                },
                &check,
            )
            .unwrap_err();
        assert_eq!(
            deleted_err.to_string(),
            "This form's event was deleted; pick another in its Settings"
        );
    }

    #[test]
    fn duplicate_field_keys_cannot_replace_a_saved_mini_app() {
        let store = Store::open_in_memory().unwrap();
        let original = json!([
            {"name": "first_name", "label": "First name", "required": true},
            {"name": "last_name", "label": "Last name", "required": true}
        ]);
        let app = store
            .create_mini_app("Guest details", "", &original, &MiniAppSettings::default())
            .unwrap();
        let duplicate = json!([
            {"name": "first_name", "label": "First name", "required": true},
            {"label": " First name ", "required": true}
        ]);
        let result = store.save_mini_app(&app.id, &app.name, &app.slug, &duplicate, &app.settings);
        assert!(
            matches!(result, Err(StoreError::Invalid(message)) if message.contains("first_name"))
        );
        assert_eq!(store.mini_app(&app.id).unwrap().fields, original);
    }

    #[test]
    fn required_choice_fields_require_at_least_one_option() {
        let store = Store::open_in_memory().unwrap();
        let empty_select = json!([
            { "label": "Meal", "name": "meal", "type": "select", "required": true, "options": "   \n  " }
        ]);
        let err = store
            .create_mini_app("Dinner", "", &empty_select, &MiniAppSettings::default())
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Add at least one choice for required field “Meal”"
        );

        let optional_select = json!([
            { "label": "Meal", "name": "meal", "type": "select", "required": false, "options": "" }
        ]);
        let app = store
            .create_mini_app("Dinner", "", &optional_select, &MiniAppSettings::default())
            .unwrap();

        let empty_multiple = json!([
            { "label": "Days", "name": "days", "type": "multiple", "required": true, "options": [] }
        ]);
        let save_err = store
            .save_mini_app(
                &app.id,
                &app.name,
                &app.slug,
                &empty_multiple,
                &MiniAppSettings::default(),
            )
            .unwrap_err();
        assert_eq!(
            save_err.to_string(),
            "Add at least one choice for required field “Days”"
        );

        let valid_select = json!([
            { "label": "Meal", "name": "meal", "type": "select", "required": true, "options": "Veg" }
        ]);
        let saved = store
            .save_mini_app(
                &app.id,
                &app.name,
                &app.slug,
                &valid_select,
                &MiniAppSettings::default(),
            )
            .unwrap();
        assert_eq!(saved.revision, 2);
    }

    #[test]
    fn find_filters_by_equals_contains_empty_and_time_with_a_limit() {
        let store = Store::open_in_memory().unwrap();
        let mut f = fields();
        f.as_array_mut()
            .unwrap()
            .push(json!({ "label": "Guests", "name": "guests", "type": "number" }));
        f.as_array_mut().unwrap().push(json!({ "label": "Diet", "name": "diet", "type": "multiple", "options": "Vegan\nNut-free" }));
        let app = store
            .create_mini_app("Gala RSVP", "", &f, &MiniAppSettings::default())
            .unwrap();
        let rows = [
            json!({ "name": "Ada", "email": "ada@example.com", "phone": "", "guests": 2, "diet": ["Vegan"] }),
            json!({ "name": "Bo", "email": "bo@example.com", "phone": "555 0100", "guests": 1, "diet": [] }),
            json!({ "name": "Ada L", "email": " ADA@example.com ", "phone": null, "guests": 3, "diet": ["Nut-free", "Vegan"] }),
            json!({ "name": "Cy 100%", "email": "cy@example.com", "phone": "555", "guests": 2, "diet": [] }),
        ];
        for (i, r) in rows.iter().enumerate() {
            let rec = add(&store, &app, r.clone()).unwrap();
            set_time(&store, &rec.id, 1_000 + i as i64 * 100);
        }
        let find = |filters: Value, extra: Value| {
            let mut q = json!({ "filters": filters });
            q.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let q: FindQuery = serde_json::from_value(q).unwrap();
            let found = store.find_records(&app.id, &q).unwrap();
            let names: Vec<String> = found
                .records
                .iter()
                .map(|r| r.values["name"].as_str().unwrap().to_string())
                .collect();
            (names, found.count)
        };

        // Equals ignores case and surrounding spaces; newest first.
        assert_eq!(
            find(
                json!([{ "field": "email", "op": "equals", "value": "Ada@Example.com" }]),
                json!({})
            ),
            (vec!["Ada L".to_string(), "Ada".into()], 2)
        );
        assert_eq!(
            find(
                json!([{ "field": "guests", "op": "equals", "value": "2" }]),
                json!({ "oldestFirst": true })
            ),
            (vec!["Ada".to_string(), "Cy 100%".into()], 2),
            "a number compares as a number, oldest first"
        );
        assert_eq!(
            find(
                json!([{ "field": "diet", "op": "equals", "value": "vegan" }]),
                json!({})
            )
            .1,
            2,
            "a multiple choice matches one of its choices"
        );
        // Contains, with LIKE's own characters taken literally.
        assert_eq!(
            find(
                json!([{ "field": "name", "op": "contains", "value": "ada" }]),
                json!({})
            )
            .1,
            2
        );
        assert_eq!(
            find(
                json!([{ "field": "name", "op": "contains", "value": "0%" }]),
                json!({})
            )
            .0,
            vec!["Cy 100%".to_string()]
        );
        assert_eq!(
            find(
                json!([{ "field": "name", "op": "contains", "value": "_" }]),
                json!({})
            )
            .1,
            0
        );
        // Is empty: blank, null, missing or no choices.
        assert_eq!(
            find(
                json!([{ "field": "phone", "op": "is_empty" }]),
                json!({ "oldestFirst": true })
            )
            .0,
            vec!["Ada".to_string(), "Ada L".into()]
        );
        assert_eq!(
            find(json!([{ "field": "diet", "op": "is_empty" }]), json!({})).1,
            2
        );
        assert_eq!(
            find(json!([{ "field": "nope", "op": "is_empty" }]), json!({})).1,
            4,
            "a field no record has is empty in all of them"
        );
        // Every filter must match.
        assert_eq!(
            find(
                json!([
                    { "field": "email", "op": "equals", "value": "ada@example.com" },
                    { "field": "guests", "op": "equals", "value": "3" }
                ]),
                json!({})
            )
            .0,
            vec!["Ada L".to_string()]
        );
        // Created after (inclusive) and before (exclusive).
        assert_eq!(
            find(
                json!([]),
                json!({ "createdAfter": 1_100, "createdBefore": 1_300, "oldestFirst": true })
            )
            .0,
            vec!["Bo".to_string(), "Ada L".into()]
        );
        // The limit caps the records, not the count; default 20, max 500.
        assert_eq!(
            find(json!([]), json!({ "limit": 1 })),
            (vec!["Cy 100%".to_string()], 4)
        );
        assert_eq!(
            find(json!([]), json!({ "limit": 0 })).0.len(),
            1,
            "at least one"
        );
        for i in 0..30 {
            add(
                &store,
                &app,
                json!({ "name": format!("N{i}"), "email": "n@example.com" }),
            )
            .unwrap();
        }
        assert_eq!(
            find(json!([]), json!({})),
            (find(json!([]), json!({ "limit": 20 })).0, 34)
        );
        assert_eq!(find(json!([]), json!({})).0.len(), FIND_DEFAULT as usize);
        assert_eq!(find(json!([]), json!({ "limit": 9_999 })).0.len(), 34);
        let mut many = FindQuery {
            limit: Some(9_999),
            ..FindQuery::default()
        };
        for i in 0..(FIND_MAX as usize + 20 - 34) {
            add(
                &store,
                &app,
                json!({ "name": format!("M{i}"), "email": "m@example.com" }),
            )
            .unwrap();
        }
        assert_eq!(
            store.find_records(&app.id, &many).unwrap().records.len(),
            FIND_MAX as usize
        );
        many.filters = vec![FindFilter {
            field: " ".into(),
            op: FindOp::Equals,
            value: "x".into(),
        }];
        assert!(
            store.find_records(&app.id, &many).is_err(),
            "a filter needs a field"
        );
        // Another app's records are never found.
        let other = store
            .create_mini_app("Other", "", &fields(), &MiniAppSettings::default())
            .unwrap();
        assert_eq!(
            store
                .find_records(&other.id, &FindQuery::default())
                .unwrap()
                .count,
            0
        );
    }

    #[test]
    fn find_reads_through_the_app_and_time_index() {
        let store = Store::open_in_memory().unwrap();
        let app = gala(&store);
        let plan: Vec<String> = store
            .conn
            .prepare(
                "EXPLAIN QUERY PLAN SELECT id FROM mini_app_records
                 WHERE app_id = ?1 AND created_at >= ?2 ORDER BY created_at DESC LIMIT 5",
            )
            .unwrap()
            .query_map(params![app.id, 0], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(
            plan.iter().any(|p| p.contains("mini_app_records_by_time")),
            "{plan:?}"
        );
    }
}
