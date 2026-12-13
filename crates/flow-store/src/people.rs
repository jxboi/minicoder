//! People and customer IDs (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1).
//!
//! A person is someone who signed up or was added, across every form: a
//! customer ID such as `C-0042`, a name, an email and a phone. A record is
//! one submission and points to its person; a person can have many.
//!
//! - **Matching.** [`link`] runs inside the record's own transaction and
//!   finds or makes its person by the form's **Match people by** setting.
//!   People are matched, never guessed, and merged only by hand.
//! - **Customer IDs** are one sequence for the whole workspace, kept in
//!   `people_counter`, and every one given out stays in `people_numbers`,
//!   so none is reused even after its person is forgotten.
//! - **Forgetting** ([`Store::forget_person`]) removes a person everywhere
//!   the store keeps them, in one transaction: their records' answers,
//!   their mail, the runs that touched them, saved tests and chats.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use flow_core::form::field_key;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::mini_apps::{MiniAppRecord, MiniAppSettings, record_row};
use crate::{Result, Store, StoreError, now_ms};

/// Schema: people, their customer IDs, the records and runs they're on.
/// A forgotten record's confirmation becomes `forgotten`, so the
/// confirmation index skips those.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE people (
        id          TEXT PRIMARY KEY,
        customer_id TEXT NOT NULL UNIQUE,
        name        TEXT NOT NULL DEFAULT '',
        email       TEXT,
        phone       TEXT,
        created_at  INTEGER NOT NULL,
        updated_at  INTEGER NOT NULL
    );
    CREATE INDEX people_by_email ON people (email);
    CREATE INDEX people_by_phone ON people (phone);
    CREATE TABLE people_numbers (customer_id TEXT PRIMARY KEY);
    CREATE TABLE people_counter (
        id           INTEGER PRIMARY KEY CHECK (id = 1),
        prefix       TEXT NOT NULL DEFAULT 'C-',
        width        INTEGER NOT NULL DEFAULT 4,
        next_number  INTEGER NOT NULL DEFAULT 1
    );
    INSERT INTO people_counter (id) VALUES (1);
    ALTER TABLE mini_app_records ADD COLUMN person_id TEXT;
    CREATE INDEX mini_app_records_by_person ON mini_app_records (person_id);
    CREATE TABLE run_people (
        run_id     TEXT NOT NULL,
        person_id  TEXT NOT NULL,
        PRIMARY KEY (run_id, person_id)
    );
    CREATE INDEX run_people_by_person ON run_people (person_id);
    DROP INDEX mini_app_records_by_confirmation;
    CREATE UNIQUE INDEX mini_app_records_by_confirmation
        ON mini_app_records (app_id, confirmation) WHERE confirmation != 'forgotten';";

/// What a forgotten answer, run input or step output reads.
pub const FORGOTTEN: &str = "[forgotten]";
/// A forgotten record's confirmation number.
pub const FORGOTTEN_NUMBER: &str = "forgotten";

/// How a form finds the person a sign-up belongs to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MatchBy {
    /// The Email field, trimmed and lower-cased; with no email, the Phone
    /// field's digits.
    #[default]
    Email,
    /// Both the name and the email: for families who share one email.
    NameAndEmail,
    Phone,
    /// Every sign-up makes a new person.
    DontMatch,
}

impl crate::choice::Choice for MatchBy {
    const ALL: &'static [Self] = &[
        Self::Email,
        Self::NameAndEmail,
        Self::Phone,
        Self::DontMatch,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Email => "Email",
            Self::NameAndEmail => "Name and email",
            Self::Phone => "Phone",
            Self::DontMatch => "Don't match",
        }
    }
}

/// A form's people settings, kept in each revision with its fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct PeopleSettings {
    pub match_by: MatchBy,
    /// Adds the person's customer ID to each record's values as
    /// `customer_id`, for templates and the thanks page.
    pub customer_id: bool,
    /// Which field holds the name, email and phone. None: the first field
    /// of that type (for the name, the first whose name says so, else the
    /// first text field).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name_field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub email_field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub phone_field: Option<String>,
}

/// One person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Person {
    pub id: String,
    pub customer_id: String,
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    /// How many records point to them.
    #[ts(type = "number")]
    pub records: i64,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

/// One of a person's records, with its form's name.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PersonRecord {
    pub app_name: String,
    pub record: MiniAppRecord,
}

/// A person with their records across forms, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PersonDetail {
    pub person: Person,
    pub records: Vec<PersonRecord>,
}

/// How customer IDs look: `C-` and 4 digits by default. Set once, before
/// the first one is given out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CustomerIdFormat {
    pub prefix: String,
    #[ts(type = "number")]
    pub width: u32,
    /// Whether any has been given out: the format can't change after.
    pub locked: bool,
    /// What the next one will be.
    pub next: String,
}

/// What forgetting a person wipes, for the confirmation and the result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ForgetCounts {
    #[ts(type = "number")]
    pub records: i64,
    /// List memberships (Phase 2).
    #[ts(type = "number")]
    pub lists: i64,
    /// Runs whose inputs and outputs are wiped or that mention them.
    #[ts(type = "number")]
    pub runs: i64,
    /// Saved tests deleted because they mention them.
    #[ts(type = "number")]
    pub tests: i64,
    /// Emails to them, queued (dropped) or sent (blanked).
    #[ts(type = "number")]
    pub emails: i64,
}

/// The contact details a record gives, by its form's people settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contact {
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
}

/// `  Ada@Example.COM ` → `ada@example.com`; none when blank.
pub fn normal_email(v: &str) -> Option<String> {
    let v = v.trim().to_lowercase();
    (!v.is_empty()).then_some(v)
}

/// `+65 9123-4567` → `+6591234567`: digits and a leading `+`; none
/// without digits.
pub fn normal_phone(v: &str) -> Option<String> {
    let v = v.trim();
    let digits: String = v.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    Some(if v.starts_with('+') {
        format!("+{digits}")
    } else {
        digits
    })
}

/// A name with its spaces tidied.
pub fn normal_name(v: &str) -> String {
    v.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// The keys of the fields that hold the name, email and phone.
pub fn contact_fields(fields: &Value, settings: &PeopleSettings) -> [Option<String>; 3] {
    let list = fields.as_array().map(Vec::as_slice).unwrap_or_default();
    let key = |f: &Value| field_key(f);
    let of_type = |t: &str| {
        list.iter()
            .find(|f| f["type"].as_str() == Some(t))
            .and_then(key)
    };
    let text = |f: &&Value| f["type"].as_str().unwrap_or("text") == "text";
    let named = || {
        list.iter()
            .filter(text)
            .find(|f| {
                [
                    key(f).unwrap_or_default(),
                    f["label"].as_str().unwrap_or("").to_string(),
                ]
                .iter()
                .any(|s| s.to_lowercase().contains("name"))
            })
            .or_else(|| list.iter().find(text))
            .and_then(key)
    };
    [
        settings.name_field.clone().or_else(named),
        settings.email_field.clone().or_else(|| of_type("email")),
        settings.phone_field.clone().or_else(|| of_type("phone")),
    ]
}

/// The contact details in a record's values.
pub fn contact(fields: &Value, settings: &PeopleSettings, values: &Map<String, Value>) -> Contact {
    let [name, email, phone] = contact_fields(fields, settings);
    let get = |k: Option<String>| text_of(k.and_then(|k| values.get(&k)));
    Contact {
        name: normal_name(&get(name)),
        email: normal_email(&get(email)),
        phone: normal_phone(&get(phone)),
    }
}

/// The next customer ID, given out for good.
fn issue_customer_id(tx: &Connection) -> Result<String> {
    let (prefix, width, mut next): (String, i64, i64) = tx.query_row(
        "SELECT prefix, width, next_number FROM people_counter WHERE id = 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    loop {
        let id = format!("{prefix}{next:0width$}", width = width.max(1) as usize);
        next += 1;
        if tx.execute(
            "INSERT OR IGNORE INTO people_numbers (customer_id) VALUES (?1)",
            [&id],
        )? == 1
        {
            tx.execute(
                "UPDATE people_counter SET next_number = ?1 WHERE id = 1",
                [next],
            )?;
            return Ok(id);
        }
    }
}

/// Finds or makes the person a record belongs to, by `match_by`. None
/// when the record has none of the fields the setting needs.
pub(crate) fn link(
    tx: &Connection,
    match_by: MatchBy,
    c: &Contact,
    now: i64,
) -> Result<Option<(String, String)>> {
    let found: Option<(String, String)> = match match_by {
        MatchBy::Email => match (&c.email, &c.phone) {
            (Some(email), _) => find(tx, "email = ?1", &[email])?,
            (None, Some(phone)) => find(tx, "phone = ?1", &[phone])?,
            (None, None) => return Ok(None),
        },
        MatchBy::NameAndEmail => match &c.email {
            Some(email) if !c.name.is_empty() => find(
                tx,
                "email = ?1 AND lower(name) = lower(?2)",
                &[email, &c.name],
            )?,
            _ => return Ok(None),
        },
        MatchBy::Phone => match &c.phone {
            Some(phone) => find(tx, "phone = ?1", &[phone])?,
            None => return Ok(None),
        },
        MatchBy::DontMatch => {
            if c.name.is_empty() && c.email.is_none() && c.phone.is_none() {
                return Ok(None);
            }
            None
        }
    };
    if let Some((id, customer_id)) = found {
        // Fills in what they hadn't given before; never overwrites.
        tx.execute(
            "UPDATE people SET
                name = CASE WHEN name = '' THEN ?2 ELSE name END,
                email = COALESCE(email, ?3),
                phone = COALESCE(phone, ?4),
                updated_at = ?5
             WHERE id = ?1",
            params![id, c.name, c.email, c.phone, now],
        )?;
        return Ok(Some((id, customer_id)));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let customer_id = issue_customer_id(tx)?;
    tx.execute(
        "INSERT INTO people (id, customer_id, name, email, phone, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![id, customer_id, c.name, c.email, c.phone, now],
    )?;
    Ok(Some((id, customer_id)))
}

fn find(tx: &Connection, cond: &str, args: &[&String]) -> Result<Option<(String, String)>> {
    Ok(tx
        .query_row(
            &format!(
                "SELECT id, customer_id FROM people WHERE {cond} ORDER BY created_at, rowid LIMIT 1"
            ),
            rusqlite::params_from_iter(args.iter()),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// Links every record that has no person yet, oldest first, so the
/// earliest sign-up gets the lowest customer ID; the same records give the
/// same IDs every time. Runs once, when the schema reaches people.
pub(crate) fn backfill(tx: &Connection) -> Result<()> {
    let rows: Vec<(String, String, i64, String, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT id, app_id, revision, \"values\", created_at FROM mini_app_records
             WHERE person_id IS NULL
             ORDER BY created_at, rowid",
        )?;
        stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    let mut revisions: HashMap<(String, i64), (Value, MiniAppSettings)> = HashMap::new();
    for (id, app_id, revision, values, at) in rows {
        let key = (app_id.clone(), revision);
        if !revisions.contains_key(&key) {
            let rev: Option<(String, String)> = tx
                .query_row(
                    "SELECT fields, settings FROM mini_app_revisions
                     WHERE app_id = ?1 AND revision = ?2",
                    params![app_id, revision],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((fields, settings)) = rev else {
                continue;
            };
            revisions.insert(
                key.clone(),
                (
                    serde_json::from_str(&fields)?,
                    serde_json::from_str(&settings).unwrap_or_default(),
                ),
            );
        }
        let (fields, settings) = &revisions[&key];
        let values: Map<String, Value> = serde_json::from_str(&values).unwrap_or_default();
        let c = contact(fields, &settings.people, &values);
        if let Some((person, _)) = link(tx, settings.people.match_by, &c, at)? {
            tx.execute(
                "UPDATE mini_app_records SET person_id = ?2 WHERE id = ?1",
                params![id, person],
            )?;
        }
    }
    Ok(())
}

/// Keys a run's JSON names records and people by.
const ID_KEYS: &[&str] = &[
    "id",
    "recordId",
    "record_id",
    "personId",
    "person_id",
    "customerId",
    "customer_id",
];

fn collect_ids(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(map) => {
            for (k, v) in map {
                if let Value::String(s) = v
                    && ID_KEYS.contains(&k.as_str())
                    && !s.is_empty()
                    && s.len() <= 64
                {
                    out.insert(s.clone());
                }
                collect_ids(v, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect_ids(v, out)),
        _ => {}
    }
}

/// Notes which people a run touched, as it's saved: the people of records
/// it started from, added or output, and people or customer IDs it names.
pub(crate) fn link_run(conn: &Connection, run_id: &str, run: &Value) -> Result<()> {
    let mut ids = BTreeSet::new();
    collect_ids(&run["input"], &mut ids);
    if let Some(nodes) = run["nodes"].as_object() {
        for trace in nodes.values() {
            collect_ids(&trace["outputs"], &mut ids);
        }
    }
    let ids: Vec<String> = ids.into_iter().collect();
    for chunk in ids.chunks(400) {
        let marks = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "INSERT OR IGNORE INTO run_people (run_id, person_id)
             SELECT ?, person_id FROM mini_app_records
               WHERE person_id IS NOT NULL AND id IN ({marks})
             UNION SELECT ?, id FROM people WHERE id IN ({marks}) OR customer_id IN ({marks})"
        );
        let mut args: Vec<&str> = vec![run_id];
        args.extend(chunk.iter().map(String::as_str));
        args.push(run_id);
        for _ in 0..2 {
            args.extend(chunk.iter().map(String::as_str));
        }
        conn.execute(&sql, rusqlite::params_from_iter(args))?;
    }
    conn.execute(
        "INSERT OR IGNORE INTO run_people (run_id, person_id)
         SELECT ?1, person_id FROM mini_app_records
         WHERE source_run = ?1 AND person_id IS NOT NULL",
        [run_id],
    )?;
    Ok(())
}

fn person_row(r: &rusqlite::Row) -> rusqlite::Result<Person> {
    Ok(Person {
        id: r.get(0)?,
        customer_id: r.get(1)?,
        name: r.get(2)?,
        email: r.get(3)?,
        phone: r.get(4)?,
        created_at: r.get(5)?,
        updated_at: r.get(6)?,
        records: r.get(7)?,
    })
}

const PERSON_COLUMNS: &str =
    "p.id, p.customer_id, p.name, p.email, p.phone, p.created_at, p.updated_at,
    (SELECT COUNT(*) FROM mini_app_records r WHERE r.person_id = p.id)";

/// Field types whose answers a forgotten record keeps, because the
/// Overview counts them and they don't say who someone is.
const KEPT_TYPES: &[&str] = &[
    "number", "select", "multiple", "checkbox", "rating", "event",
];

/// `%` and `_` taken literally in a `LIKE … ESCAPE '\'` pattern.
fn like(needle: &str) -> String {
    let mut out = String::from("%");
    for c in needle.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Replaces every `needle` in `hay`, ignoring ASCII case. None when there
/// was nothing to replace.
fn replace_ci(hay: &str, needles: &[String]) -> Option<String> {
    let mut out = hay.to_string();
    let mut changed = false;
    for needle in needles {
        let lower_needle = needle.to_ascii_lowercase();
        let mut result = String::with_capacity(out.len());
        let lower = out.to_ascii_lowercase();
        let mut last = 0;
        for (at, _) in lower.match_indices(&lower_needle) {
            if at < last {
                continue;
            }
            result.push_str(&out[last..at]);
            result.push_str(FORGOTTEN);
            last = at + needle.len();
            changed = true;
        }
        result.push_str(&out[last..]);
        out = result;
    }
    changed.then_some(out)
}

/// Tables that hold what people set up rather than what happened, which a
/// forgotten person's details are never scrubbed from: workflows, forms,
/// events, connections, published versions and the IDs never to reuse.
const DEFINITIONS: &[&str] = &[
    "workflows",
    "workflow_revisions",
    "published",
    "connections",
    "mcp_servers",
    "mini_apps",
    "mini_app_revisions",
    "mini_app_templates",
    "mini_app_numbers",
    "events",
    "people_numbers",
    "people_counter",
];

/// Every table and text column a forgotten person's details may be in.
fn text_columns(tx: &Connection) -> Result<Vec<(String, String)>> {
    let tables: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut out = Vec::new();
    for table in tables {
        if DEFINITIONS.contains(&table.as_str()) {
            continue;
        }
        let mut stmt = tx.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
        let cols: Vec<(String, String, i64)> = stmt
            .query_map([], |r| Ok((r.get(1)?, r.get(2)?, r.get(5)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (name, kind, pk) in cols {
            // Keys are ids, never someone's details.
            if pk == 0 && kind.eq_ignore_ascii_case("TEXT") {
                out.push((table.clone(), name));
            }
        }
    }
    Ok(out)
}

/// What a person can be found by in text: their email, phone, customer ID
/// and name (only a name of two words or more, so *Ann* doesn't wipe every
/// *Annual*), and each of those as their records typed them.
fn needles(person: &Person, records: &[(MiniAppRecord, Value, MiniAppSettings)]) -> Vec<String> {
    let mut out = BTreeSet::new();
    let mut add = |s: &str, name: bool| {
        let s = s.trim();
        let ok = if name {
            s.split_whitespace().count() >= 2
        } else {
            s.chars().filter(char::is_ascii_alphanumeric).count() >= 5
        };
        if ok {
            out.insert(s.to_string());
        }
    };
    add(&person.customer_id, false);
    add(person.email.as_deref().unwrap_or(""), false);
    add(person.phone.as_deref().unwrap_or(""), false);
    add(&person.name, true);
    for (record, fields, settings) in records {
        let [name, email, phone] = contact_fields(fields, &settings.people);
        let values = record.values.as_object();
        let get = |k: &Option<String>| text_of(k.as_ref().and_then(|k| values?.get(k)));
        add(&get(&name), true);
        add(&get(&email), false);
        add(&get(&phone), false);
    }
    // Longest first, so `ada@example.com` goes before `ada`.
    let mut out: Vec<String> = out.into_iter().collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.len()));
    out
}

/// A run record with its input and every step's inputs, outputs, logs and
/// streamed text wiped. Its workflow, times and statuses stay.
fn blank_run(record: &mut Value) {
    record["input"] = Value::String(FORGOTTEN.into());
    if let Some(nodes) = record["nodes"].as_object_mut() {
        for trace in nodes.values_mut() {
            for port in ["inputs", "outputs"] {
                if let Some(ports) = trace.get_mut(port).and_then(Value::as_object_mut) {
                    for v in ports.values_mut() {
                        *v = Value::String(FORGOTTEN.into());
                    }
                }
            }
            if trace["logs"].as_array().is_some_and(|l| !l.is_empty()) {
                trace["logs"] = serde_json::json!([FORGOTTEN]);
            }
            if trace["tokens"].as_str().is_some_and(|t| !t.is_empty()) {
                trace["tokens"] = Value::String(FORGOTTEN.into());
            }
        }
    }
}

struct Plan {
    person: Person,
    records: Vec<(MiniAppRecord, Value, MiniAppSettings)>,
    needles: Vec<String>,
    linked_runs: BTreeSet<String>,
    other_runs: BTreeSet<String>,
    tests: BTreeSet<String>,
    emails: BTreeSet<String>,
    lists: i64,
}

impl Store {
    /// People, newest first, matching `search` (customer ID, name, email
    /// or phone, case ignored) when given.
    pub fn people(&self, search: Option<&str>) -> Result<Vec<Person>> {
        let search = search.map(str::trim).filter(|s| !s.is_empty());
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {PERSON_COLUMNS} FROM people p
             WHERE ?1 IS NULL OR p.customer_id LIKE ?1 ESCAPE '\\' OR p.name LIKE ?1 ESCAPE '\\'
                OR p.email LIKE ?1 ESCAPE '\\' OR p.phone LIKE ?1 ESCAPE '\\'
             ORDER BY p.created_at DESC, p.rowid DESC"
        ))?;
        let rows = stmt.query_map([search.map(like)], person_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A person by id or customer ID.
    pub fn person(&self, id: &str) -> Result<Person> {
        person_in(&self.conn, id)
    }

    /// A person with their records across forms, newest first.
    pub fn person_detail(&self, id: &str) -> Result<PersonDetail> {
        let person = self.person(id)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT r.id, r.app_id, r.revision, r.\"values\", r.source, r.source_run, r.confirmation,
                    r.event_id, r.status, r.reason, r.seats, r.created_at, r.person_id, a.name
             FROM mini_app_records r JOIN mini_apps a ON a.id = r.app_id
             WHERE r.person_id = ?1 ORDER BY r.created_at DESC, r.rowid DESC",
        )?;
        let rows = stmt.query_map([&person.id], |r| {
            Ok((record_row(r)?, r.get::<_, String>(13)?))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (record, app_name) = row?;
            records.push(PersonRecord {
                app_name,
                record: record?,
            });
        }
        Ok(PersonDetail { person, records })
    }

    /// How customer IDs look, and the next one.
    pub fn customer_id_format(&self) -> Result<CustomerIdFormat> {
        let (prefix, width, next, issued): (String, i64, i64, bool) = self.conn.query_row(
            "SELECT prefix, width, next_number, EXISTS (SELECT 1 FROM people_numbers)
             FROM people_counter WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        Ok(CustomerIdFormat {
            next: format!("{prefix}{next:0width$}", width = width.max(1) as usize),
            prefix,
            width: width as u32,
            locked: issued,
        })
    }

    /// Sets how customer IDs look. Refused once any has been given out, so
    /// every person's ID keeps one shape.
    pub fn save_customer_id_format(&self, prefix: &str, width: u32) -> Result<CustomerIdFormat> {
        let prefix = prefix.trim();
        if prefix.chars().count() > 12 || prefix.chars().any(char::is_whitespace) {
            return Err(StoreError::Invalid(
                "Use a short prefix with no spaces, such as C-".into(),
            ));
        }
        if !(1..=9).contains(&width) {
            return Err(StoreError::Invalid(
                "Customer IDs have 1 to 9 digits".into(),
            ));
        }
        let changed = self.conn.execute(
            "UPDATE people_counter SET prefix = ?1, width = ?2
             WHERE id = 1 AND NOT EXISTS (SELECT 1 FROM people_numbers)",
            params![prefix, width],
        )?;
        if changed == 0 {
            return Err(StoreError::Invalid(
                "Customer IDs have already been given out, so their format can't change".into(),
            ));
        }
        self.customer_id_format()
    }

    /// What forgetting the person would wipe.
    pub fn forget_preview(&self, id: &str) -> Result<ForgetCounts> {
        let plan = plan_forget(&self.conn, id)?;
        Ok(counts(&plan))
    }

    /// Forgets a person everywhere the store keeps them, in one
    /// transaction:
    ///
    /// - their records keep only what the counts need (the form, revision,
    ///   event, status, seats, source, time, and number and choice
    ///   answers); every other answer goes and the confirmation number
    ///   becomes `forgotten`
    /// - their list memberships and membership history go (Phase 2)
    /// - mail queued to them is dropped, and mail sent to them loses its
    ///   recipients, subject and body; its state and key stay, so the
    ///   sending limits and the never-send-twice check still work
    /// - runs that started from, added or output their records lose their
    ///   input and every step's input and output; other runs, chats and
    ///   Inbox items lose every mention of them
    /// - saved tests that mention them are deleted
    /// - the person goes; their customer ID is never given to anyone else
    ///
    /// Seat counts and Overview totals don't change.
    pub fn forget_person(&self, id: &str) -> Result<ForgetCounts> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let plan = plan_forget(&tx, id)?;
        let done = counts(&plan);
        let now = now_ms();
        for (record, fields, _) in &plan.records {
            let kept: Map<String, Value> = fields
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| KEPT_TYPES.contains(&f["type"].as_str().unwrap_or("text")))
                .filter_map(|f| {
                    let key = field_key(f)?;
                    record.values.get(&key).map(|v| (key, v.clone()))
                })
                .collect();
            tx.execute(
                "UPDATE mini_app_records SET \"values\" = ?2, confirmation = ?3, person_id = NULL
                 WHERE id = ?1",
                params![record.id, serde_json::to_string(&kept)?, FORGOTTEN_NUMBER],
            )?;
        }
        forget_memberships(&tx, &plan.person.id)?;
        for email in &plan.emails {
            tx.execute(
                "UPDATE outbox SET recipients = '[]', subject = '', body = '', updated_at = ?2,
                    state = CASE WHEN state IN ('proposed', 'queued', 'failed') THEN 'rejected' ELSE state END,
                    outcome = CASE WHEN state IN ('proposed', 'queued', 'failed') THEN 'forgotten' ELSE outcome END
                 WHERE id = ?1",
                params![email, now],
            )?;
        }
        for run in &plan.linked_runs {
            let raw: Option<String> = tx
                .query_row("SELECT record FROM runs WHERE id = ?1", [run], |r| r.get(0))
                .optional()?;
            let Some(raw) = raw else { continue };
            let mut record: Value = serde_json::from_str(&raw)?;
            blank_run(&mut record);
            tx.execute(
                "UPDATE runs SET input = ?2, record = ?3 WHERE id = ?1",
                params![
                    run,
                    serde_json::to_string(&Value::String(FORGOTTEN.into()))?,
                    serde_json::to_string(&record)?
                ],
            )?;
            tx.execute(
                "UPDATE run_queue SET input = ?2 WHERE run_id = ?1",
                params![
                    run,
                    serde_json::to_string(&Value::String(FORGOTTEN.into()))?
                ],
            )?;
        }
        for test in &plan.tests {
            tx.execute("DELETE FROM workflow_tests WHERE id = ?1", [test])?;
        }
        scrub(&tx, &plan.needles)?;
        tx.execute(
            "DELETE FROM run_people WHERE person_id = ?1",
            [&plan.person.id],
        )?;
        tx.execute("DELETE FROM people WHERE id = ?1", [&plan.person.id])?;
        tx.commit()?;
        Ok(done)
    }
}

fn person_in(conn: &Connection, id: &str) -> Result<Person> {
    conn.query_row(
        &format!("SELECT {PERSON_COLUMNS} FROM people p WHERE p.id = ?1 OR p.customer_id = ?1"),
        [id.trim()],
        person_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::Invalid(format!("Nobody has the id `{id}`")))
}

/// Their list memberships and history (Phase 2).
fn forget_memberships(tx: &Connection, person: &str) -> Result<()> {
    crate::lists::forget(tx, person)
}

fn membership_count(conn: &Connection, person: &str) -> Result<i64> {
    crate::lists::membership_count(conn, person)
}

fn counts(plan: &Plan) -> ForgetCounts {
    ForgetCounts {
        records: plan.records.len() as i64,
        lists: plan.lists,
        runs: plan.linked_runs.union(&plan.other_runs).count() as i64,
        tests: plan.tests.len() as i64,
        emails: plan.emails.len() as i64,
    }
}

/// Finds everything forgetting a person touches, without changing it.
fn plan_forget(conn: &Connection, id: &str) -> Result<Plan> {
    let person = person_in(conn, id)?;
    let mut records = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT r.id, r.app_id, r.revision, r.\"values\", r.source, r.source_run, r.confirmation,
                    r.event_id, r.status, r.reason, r.seats, r.created_at, r.person_id,
                    v.fields, v.settings
             FROM mini_app_records r
             LEFT JOIN mini_app_revisions v ON v.app_id = r.app_id AND v.revision = r.revision
             WHERE r.person_id = ?1",
        )?;
        let rows = stmt.query_map([&person.id], |r| {
            Ok((
                record_row(r)?,
                r.get::<_, Option<String>>(13)?,
                r.get::<_, Option<String>>(14)?,
            ))
        })?;
        for row in rows {
            let (record, fields, settings) = row?;
            let fields: Value = fields
                .map(|f| serde_json::from_str(&f))
                .transpose()?
                .unwrap_or(Value::Null);
            let settings: MiniAppSettings = settings
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            records.push((record?, fields, settings));
        }
    }
    let needles = needles(&person, &records);
    let record_ids: Vec<&str> = records.iter().map(|(r, _, _)| r.id.as_str()).collect();

    let mut linked_runs = BTreeSet::new();
    let mut add_runs = |sql: &str, arg: &str| -> Result<()> {
        let mut stmt = conn.prepare_cached(sql)?;
        for run in stmt.query_map([arg], |r| r.get::<_, String>(0))? {
            linked_runs.insert(run?);
        }
        Ok(())
    };
    add_runs(
        "SELECT run_id FROM run_people WHERE person_id = ?1",
        &person.id,
    )?;
    for record in &record_ids {
        add_runs(
            "SELECT run_id FROM mini_app_starts WHERE record_id = ?1 AND run_id IS NOT NULL",
            record,
        )?;
        add_runs(
            "SELECT source_run FROM mini_app_records WHERE id = ?1 AND source_run IS NOT NULL",
            record,
        )?;
    }
    // Only the runs still kept.
    linked_runs.retain(|run| {
        conn.query_row("SELECT 1 FROM runs WHERE id = ?1", [run], |_| Ok(()))
            .optional()
            .ok()
            .flatten()
            .is_some()
    });

    let mut other_runs = BTreeSet::new();
    let mut tests = BTreeSet::new();
    let mut emails = BTreeSet::new();
    for needle in &needles {
        let pattern = like(needle);
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM runs WHERE record LIKE ?1 ESCAPE '\\' OR input LIKE ?1 ESCAPE '\\'
                OR error LIKE ?1 ESCAPE '\\'",
        )?;
        for run in stmt.query_map([&pattern], |r| r.get::<_, String>(0))? {
            other_runs.insert(run?);
        }
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM workflow_tests WHERE input LIKE ?1 ESCAPE '\\'
                OR recorded LIKE ?1 ESCAPE '\\' OR expectations LIKE ?1 ESCAPE '\\'",
        )?;
        for test in stmt.query_map([&pattern], |r| r.get::<_, String>(0))? {
            tests.insert(test?);
        }
        let mut stmt =
            conn.prepare_cached("SELECT id FROM outbox WHERE recipients LIKE ?1 ESCAPE '\\'")?;
        for email in stmt.query_map([&pattern], |r| r.get::<_, String>(0))? {
            emails.insert(email?);
        }
    }
    for run in &linked_runs {
        let mut stmt =
            conn.prepare_cached("SELECT id FROM workflow_tests WHERE source_run_id = ?1")?;
        for test in stmt.query_map([run], |r| r.get::<_, String>(0))? {
            tests.insert(test?);
        }
    }
    for record in &record_ids {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM outbox WHERE source = 'mini_app_record' AND source_id = ?1",
        )?;
        for email in stmt.query_map([record], |r| r.get::<_, String>(0))? {
            emails.insert(email?);
        }
    }
    let lists = membership_count(conn, &person.id)?;
    Ok(Plan {
        person,
        records,
        needles,
        linked_runs,
        other_runs,
        tests,
        emails,
        lists,
    })
}

/// Replaces every mention of the needles in every table that records what
/// happened (runs, chats, Inbox items, mail, memory…).
fn scrub(tx: &Connection, needles: &[String]) -> Result<()> {
    if needles.is_empty() {
        return Ok(());
    }
    for (table, column) in text_columns(tx)? {
        let cond = needles
            .iter()
            .map(|_| format!("\"{column}\" LIKE ? ESCAPE '\\'"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT rowid, \"{column}\" FROM \"{table}\" WHERE {cond}"
            ))?;
            stmt.query_map(
                rusqlite::params_from_iter(needles.iter().map(|n| like(n))),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
            .collect::<rusqlite::Result<_>>()?
        };
        for (rowid, text) in rows {
            if let Some(clean) = replace_ci(&text, needles) {
                tx.execute(
                    &format!("UPDATE \"{table}\" SET \"{column}\" = ?2 WHERE rowid = ?1"),
                    params![rowid, clean],
                )?;
            }
        }
    }
    Ok(())
}

/// Every person's id by customer ID, for tests and diagnostics.
pub fn customer_ids(store: &Store) -> Result<BTreeMap<String, String>> {
    let mut stmt = store
        .conn
        .prepare("SELECT customer_id, id FROM people ORDER BY customer_id")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventLink, EventMode, EventRow};
    use crate::mini_apps::{MiniApp, NewRecord, RecordSource};
    use flow_core::run::{NodeStatus, NodeTrace, RunRecord, RunStatus};
    use serde_json::json;

    fn fields() -> Value {
        json!([
            { "label": "Name", "name": "name", "type": "text", "required": true },
            { "label": "Email", "name": "email", "type": "email" },
            { "label": "Phone", "name": "phone", "type": "phone" },
            { "label": "Guests", "name": "guests", "type": "number" },
            { "label": "Address", "name": "address", "type": "long_text" }
        ])
    }

    fn check(
        fields: &Value,
        values: &Map<String, Value>,
    ) -> std::result::Result<Map<String, Value>, String> {
        let mut out = Map::new();
        for f in fields.as_array().unwrap() {
            let key = f["name"].as_str().unwrap();
            out.insert(key.into(), values.get(key).cloned().unwrap_or(json!("")));
        }
        Ok(out)
    }

    fn form(store: &Store, name: &str, people: PeopleSettings) -> MiniApp {
        store
            .create_mini_app(
                name,
                "",
                &fields(),
                &MiniAppSettings {
                    people,
                    ..Default::default()
                },
            )
            .unwrap()
    }

    fn sign_up(store: &Store, app: &MiniApp, values: Value) -> MiniAppRecord {
        sign_up_from(store, app, values, RecordSource::Page, None)
    }

    fn sign_up_from(
        store: &Store,
        app: &MiniApp,
        values: Value,
        source: RecordSource,
        run: Option<&str>,
    ) -> MiniAppRecord {
        store
            .add_record(
                NewRecord {
                    app_id: &app.id,
                    revision: app.revision,
                    values: values.as_object().unwrap(),
                    source,
                    source_run: run,
                    source_workflow: None,
                },
                &check,
            )
            .unwrap()
    }

    fn customer_id(store: &Store, record: &MiniAppRecord) -> String {
        store
            .person(record.person_id.as_deref().expect("linked"))
            .unwrap()
            .customer_id
    }

    #[test]
    fn two_forms_that_share_an_email_share_one_person() {
        let store = Store::open_in_memory().unwrap();
        let rsvp = form(&store, "Gala RSVP", PeopleSettings::default());
        let survey = form(&store, "Survey", PeopleSettings::default());
        let a = sign_up(
            &store,
            &rsvp,
            json!({"name": "Ada Lovelace", "email": " Ada@Example.com "}),
        );
        let b = sign_up(
            &store,
            &survey,
            json!({"name": "", "email": "ada@example.COM", "phone": "+65 9123 4567"}),
        );
        assert_eq!(a.person_id, b.person_id);
        assert_eq!(customer_id(&store, &a), "C-0001");
        let ada = store.person("C-0001").unwrap();
        assert_eq!(
            (
                ada.name.as_str(),
                ada.email.as_deref(),
                ada.phone.as_deref(),
                ada.records
            ),
            (
                "Ada Lovelace",
                Some("ada@example.com"),
                Some("+6591234567"),
                2
            ),
            "the second sign-up fills in the phone it didn't have"
        );
        let detail = store.person_detail("C-0001").unwrap();
        assert_eq!(
            detail
                .records
                .iter()
                .map(|r| r.app_name.as_str())
                .collect::<Vec<_>>(),
            ["Survey", "Gala RSVP"]
        );
        // With no email, the phone matches.
        let c = sign_up(
            &store,
            &survey,
            json!({"name": "Ada", "phone": "+6591234567"}),
        );
        assert_eq!(c.person_id, a.person_id);
        // Nothing to match by: not linked.
        let d = sign_up(&store, &survey, json!({"name": "Someone"}));
        assert_eq!(d.person_id, None);
        // Practice submissions are linked too, as the page will link them.
        let e = sign_up_from(
            &store,
            &rsvp,
            json!({"name": "Me", "email": "me@example.com"}),
            RecordSource::Practice,
            None,
        );
        assert!(e.person_id.is_some());
        assert_eq!(store.people(None).unwrap().len(), 2);
        assert_eq!(store.people(Some("ADA@")).unwrap().len(), 1);
        assert!(store.people(Some("nobody")).unwrap().is_empty());
    }

    #[test]
    fn name_and_email_tells_children_who_share_a_parents_email_apart() {
        let store = Store::open_in_memory().unwrap();
        let camp = form(
            &store,
            "Camp",
            PeopleSettings {
                match_by: MatchBy::NameAndEmail,
                customer_id: true,
                ..Default::default()
            },
        );
        let a = sign_up(
            &store,
            &camp,
            json!({"name": "Mia Tan", "email": "parent@example.com"}),
        );
        let b = sign_up(
            &store,
            &camp,
            json!({"name": "Leo Tan", "email": "parent@example.com"}),
        );
        let again = sign_up(
            &store,
            &camp,
            json!({"name": " mia  tan ", "email": "PARENT@example.com"}),
        );
        assert_ne!(a.person_id, b.person_id);
        assert_eq!(a.person_id, again.person_id);
        assert_eq!(
            a.values["customer_id"], "C-0001",
            "Customer ID is on for this form"
        );
        assert_eq!(b.values["customer_id"], "C-0002");

        let phone = form(
            &store,
            "Phone",
            PeopleSettings {
                match_by: MatchBy::Phone,
                ..Default::default()
            },
        );
        let p = sign_up(
            &store,
            &phone,
            json!({"name": "Mia Tan", "email": "parent@example.com", "phone": "9123 4567"}),
        );
        assert_ne!(p.person_id, a.person_id, "phone matches by phone only");
        assert!(
            p.values.get("customer_id").is_none(),
            "Customer ID is off by default"
        );

        let each = form(
            &store,
            "Each",
            PeopleSettings {
                match_by: MatchBy::DontMatch,
                ..Default::default()
            },
        );
        let x = sign_up(
            &store,
            &each,
            json!({"name": "Mia Tan", "email": "parent@example.com"}),
        );
        let y = sign_up(
            &store,
            &each,
            json!({"name": "Mia Tan", "email": "parent@example.com"}),
        );
        assert_ne!(x.person_id, y.person_id);
    }

    #[test]
    fn customer_ids_are_never_reused() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.customer_id_format().unwrap().next, "C-0001");
        store.save_customer_id_format("GUEST-", 3).unwrap();
        let app = form(&store, "Gala RSVP", PeopleSettings::default());
        let mut fiftieth = None;
        for i in 1..=99 {
            let r = sign_up(
                &store,
                &app,
                json!({"name": format!("Guest {i}"), "email": format!("g{i}@example.com")}),
            );
            if i == 50 {
                fiftieth = r.person_id;
            }
        }
        assert!(store.save_customer_id_format("C-", 4).is_err(), "set once");
        store.forget_person(fiftieth.as_deref().unwrap()).unwrap();
        let r = sign_up(
            &store,
            &app,
            json!({"name": "Guest 100", "email": "g100@example.com"}),
        );
        assert_eq!(customer_id(&store, &r), "GUEST-100");
        assert!(store.person("GUEST-050").is_err());
        // Even a widened sequence skips IDs already given out.
        store
            .conn
            .execute("UPDATE people_counter SET next_number = 50", [])
            .unwrap();
        let r = sign_up(
            &store,
            &app,
            json!({"name": "Guest 101", "email": "g101@example.com"}),
        );
        assert_eq!(customer_id(&store, &r), "GUEST-101");
    }

    #[test]
    fn the_backfill_gives_the_same_ids_oldest_first() {
        let store = Store::open_in_memory().unwrap();
        let app = form(&store, "Gala RSVP", PeopleSettings::default());
        let records: Vec<_> = ["c@x.io", "a@x.io", "c@x.io", "b@x.io"]
            .iter()
            .enumerate()
            .map(|(i, email)| {
                let r = sign_up(&store, &app, json!({"name": "", "email": email}));
                // Arrived in the reverse order of being added.
                store
                    .conn
                    .execute(
                        "UPDATE mini_app_records SET created_at = ?2 WHERE id = ?1",
                        params![r.id, 1_000 - i as i64],
                    )
                    .unwrap();
                r
            })
            .collect();
        let backfilled = || {
            store
                .conn
                .execute_batch(
                    "UPDATE mini_app_records SET person_id = NULL; DELETE FROM people;
                     DELETE FROM people_numbers; UPDATE people_counter SET next_number = 1;",
                )
                .unwrap();
            backfill(&store.conn).unwrap();
            records
                .iter()
                .map(|r| customer_id(&store, &store.record(&r.id).unwrap()))
                .collect::<Vec<_>>()
        };
        let first = backfilled();
        assert_eq!(
            first,
            ["C-0002", "C-0003", "C-0002", "C-0001"],
            "b@ arrived first, then c@"
        );
        assert_eq!(backfilled(), first);
    }

    #[test]
    fn a_store_from_before_people_is_backfilled_when_it_opens() {
        let dir = tempfile_dir();
        let path = dir.join("old.sqlite");
        {
            let store = Store::open(&path).unwrap();
            let app = form(&store, "Gala RSVP", PeopleSettings::default());
            sign_up(
                &store,
                &app,
                json!({"name": "Ada", "email": "ada@example.com"}),
            );
            // Back to the schema before people.
            store
                .conn
                .execute_batch(&format!(
                    "ALTER TABLE events DROP COLUMN priority_list; ALTER TABLE events DROP COLUMN reserved_seats;
                     ALTER TABLE events DROP COLUMN reserve_until; ALTER TABLE events DROP COLUMN reserve_until_at;
                     ALTER TABLE events DROP COLUMN reserved_released;
                     ALTER TABLE mini_app_records DROP COLUMN reserved_seats;
                     ALTER TABLE events DROP COLUMN overflow_list; ALTER TABLE events DROP COLUMN strict_order;
                     ALTER TABLE events DROP COLUMN carry_over;
                     DROP TABLE lists; DROP TABLE list_members; DROP TABLE list_member_changes;
                     ALTER TABLE mini_app_starts DROP COLUMN kind;
                     DROP TABLE people; DROP TABLE people_numbers; DROP TABLE people_counter;
                     DROP TABLE run_people; DROP INDEX mini_app_records_by_person;
                     ALTER TABLE mini_app_records DROP COLUMN person_id;
                     DROP INDEX mini_app_records_by_confirmation;
                     CREATE UNIQUE INDEX mini_app_records_by_confirmation ON mini_app_records (app_id, confirmation);
                     PRAGMA user_version = {};",
                    crate::PEOPLE_MIGRATION
                ))
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let ada = store.person("C-0001").unwrap();
        assert_eq!(
            (ada.email.as_deref(), ada.records),
            (Some("ada@example.com"), 1)
        );
        std::fs::remove_dir_all(dir).ok();
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("minicoder-people-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The plan's test: sign a guest up, run *Register patron* for them,
    /// save that run as a test, then forget them and search every table's
    /// text for their details. History still shows the run as succeeded
    /// and the event keeps its seat count.
    #[test]
    fn forgetting_a_person_leaves_no_trace_of_their_answers() {
        let store = Store::open_in_memory().unwrap();
        let now = now_ms();
        let event = store
            .save_event(&EventRow {
                name: "Christmas".into(),
                starts: "2099-12-15T19:00".into(),
                ends: "2099-12-15T23:00".into(),
                time_zone: "UTC".into(),
                starts_at: now + 1_000_000,
                ends_at: now + 2_000_000,
                quota: Some(30),
                seats_by: Some("guests".into()),
                ..Default::default()
            })
            .unwrap();
        let app = store
            .create_mini_app(
                "Christmas registration",
                "",
                &fields(),
                &MiniAppSettings {
                    event: EventLink {
                        mode: EventMode::One,
                        event_id: Some(event.id.clone()),
                        ..Default::default()
                    },
                    people: PeopleSettings {
                        customer_id: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .unwrap();
        let wf = store.create("Register patron").unwrap();
        let guest = json!({"name": "Ann Lee", "email": "Ann.Lee@Example.com", "phone": "+65 9123 4567",
            "guests": 2, "address": "1 Holly Lane"});
        let record = sign_up(&store, &app, guest);
        let other = sign_up(
            &store,
            &app,
            json!({"name": "Bob Ng", "email": "bob@example.com", "guests": 1}),
        );
        let cid = record.values["customer_id"].as_str().unwrap().to_string();
        assert_eq!(store.event(&event.id).unwrap().seats_taken, 3);

        // The run *Register patron* made for her, as the trigger emits it.
        let input = json!({"name": "Ann Lee", "email": "Ann.Lee@Example.com", "record": record});
        let mut nodes = std::collections::BTreeMap::new();
        nodes.insert(
            "mail".to_string(),
            NodeTrace {
                status: NodeStatus::Done,
                outputs: Some(
                    serde_json::from_value(
                        json!({"out": {"to": "ann.lee@example.com", "body": "Dear Ann Lee"}}),
                    )
                    .unwrap(),
                ),
                logs: vec!["Sent to ann.lee@example.com".into()],
                ..serde_json::from_value(json!({"status": "done"})).unwrap()
            },
        );
        let run = RunRecord {
            id: "run-ann".into(),
            workflow_id: wf.id.clone(),
            started_at: now,
            duration_ms: 5,
            status: RunStatus::Succeeded,
            error: None,
            input: input.clone(),
            from_node: None,
            trigger: None,
            workflow: Default::default(),
            nodes,
            waits: vec![],
        };
        store.save_run(&run).unwrap();
        // A run that only mentions her in passing, and one about Bob.
        let mention = RunRecord {
            id: "run-mention".into(),
            input: json!({"note": "Call +65 9123 4567 about Annual dinner"}),
            nodes: Default::default(),
            ..run.clone()
        };
        store.save_run(&mention).unwrap();
        let bob = RunRecord {
            id: "run-bob".into(),
            input: json!({"record": other}),
            nodes: Default::default(),
            ..run.clone()
        };
        store.save_run(&bob).unwrap();
        store
            .save_case(&crate::cases::StoredCase {
                id: "case-ann".into(),
                workflow_id: wf.id.clone(),
                name: "Ann signs up".into(),
                trigger_node: "start".into(),
                input,
                redacted: vec![],
                expectations: json!([]),
                source_run_id: Some("run-ann".into()),
                recorded: json!({}),
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        store
            .enqueue_email(
                &crate::outbox::NewEmail {
                    key: format!("mini_app:{}:mail", record.id),
                    connection: "c".into(),
                    account: "me@example.org".into(),
                    kind: crate::outbox::NEW.into(),
                    recipients: vec![crate::outbox::Recipient {
                        name: "Ann Lee".into(),
                        address: "ann.lee@example.com".into(),
                    }],
                    subject: "You're in, Ann Lee".into(),
                    body: format!("Your customer ID is {cid}"),
                    source: crate::outbox::FROM_MINI_APP.into(),
                    source_id: Some(record.id.clone()),
                    ..Default::default()
                },
                now,
            )
            .unwrap();
        store
            .save_chat(
                "chat-1",
                r#"{"messages":[{"prompt":"Add ann.lee@example.com to VIP"}]}"#,
            )
            .unwrap();

        let preview = store.forget_preview(&cid).unwrap();
        assert_eq!(
            preview,
            ForgetCounts {
                records: 1,
                lists: 0,
                runs: 2,
                tests: 1,
                emails: 1
            }
        );
        assert_eq!(store.forget_person(&cid).unwrap(), preview);

        // No table's text mentions her.
        let needles = [
            "ann.lee@example.com",
            "9123 4567",
            "+6591234567",
            cid.as_str(),
            "ann lee",
            "holly lane",
        ];
        for (table, column) in text_columns_all(&store) {
            let mut stmt = store
                .conn
                .prepare(&format!(
                    "SELECT \"{column}\" FROM \"{table}\" WHERE \"{column}\" IS NOT NULL"
                ))
                .unwrap();
            let texts: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|t| t.unwrap().to_lowercase())
                .collect();
            for text in texts {
                for needle in needles {
                    if table == "people_numbers" && needle == cid.as_str() {
                        continue; // kept so it's never given out again
                    }
                    assert!(
                        !text.contains(&needle.to_lowercase()),
                        "{table}.{column} still has {needle}: {text}"
                    );
                }
            }
        }
        // The counts are as they were.
        let kept = store.record(&record.id).unwrap();
        assert_eq!(kept.confirmation, FORGOTTEN_NUMBER);
        assert_eq!(kept.values, json!({"guests": 2}));
        assert_eq!((kept.seats, kept.person_id), (2, None));
        assert_eq!(store.event(&event.id).unwrap().seats_taken, 3);
        // History still shows the run, succeeded, with its input wiped.
        let saved = store.load_run("run-ann").unwrap();
        assert_eq!(saved.status, RunStatus::Succeeded);
        assert_eq!(saved.input, json!(FORGOTTEN));
        assert_eq!(saved.nodes["mail"].status, NodeStatus::Done);
        assert_eq!(
            saved.nodes["mail"].outputs.as_ref().unwrap()["out"],
            json!(FORGOTTEN)
        );
        // Runs about others are untouched; a mention loses only the mention.
        assert_eq!(
            store.load_run("run-bob").unwrap().input["record"]["values"]["name"],
            "Bob Ng"
        );
        assert_eq!(
            store.load_run("run-mention").unwrap().input["note"],
            "Call [forgotten] about Annual dinner"
        );
        assert!(
            store.cases(&wf.id).unwrap().is_empty(),
            "the saved test is deleted"
        );
        assert_eq!(store.people(None).unwrap().len(), 1);
        // Her number is never reused, and Bob's record keeps his.
        assert!(store.record(&other.id).unwrap().confirmation != FORGOTTEN_NUMBER);
        // A second forgotten record on the same form doesn't clash.
        store
            .forget_person(other.person_id.as_deref().unwrap())
            .unwrap();
    }

    /// Every text column of every table, definitions included.
    fn text_columns_all(store: &Store) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let tables: Vec<String> = store
            .conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for table in tables {
            let cols: Vec<(String, String)> = store
                .conn
                .prepare(&format!("PRAGMA table_info(\"{table}\")"))
                .unwrap()
                .query_map([], |r| Ok((r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            for (name, kind) in cols {
                if kind.eq_ignore_ascii_case("TEXT") {
                    out.push((table.clone(), name));
                }
            }
        }
        out
    }

    #[test]
    fn runs_note_the_people_they_touch() {
        let store = Store::open_in_memory().unwrap();
        let app = form(&store, "Gala RSVP", PeopleSettings::default());
        let wf = store.create("w").unwrap();
        let r = sign_up(
            &store,
            &app,
            json!({"name": "Ada", "email": "ada@example.com"}),
        );
        let run = RunRecord {
            id: "run-1".into(),
            workflow_id: wf.id.clone(),
            started_at: 1,
            duration_ms: 1,
            status: RunStatus::Succeeded,
            error: None,
            input: json!({"record": {"id": r.id}}),
            from_node: None,
            trigger: None,
            workflow: Default::default(),
            nodes: Default::default(),
            waits: vec![],
        };
        store.save_run(&run).unwrap();
        let linked: Vec<String> = store
            .conn
            .prepare("SELECT person_id FROM run_people WHERE run_id = 'run-1'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(linked, [r.person_id.clone().unwrap()]);
    }

    #[test]
    fn replacing_ignores_case_and_keeps_the_rest() {
        assert_eq!(
            replace_ci("Mail ANN@x.io or ann@X.IO now", &["ann@x.io".into()]).as_deref(),
            Some("Mail [forgotten] or [forgotten] now")
        );
        assert_eq!(replace_ci("nothing here", &["ann@x.io".into()]), None);
        assert_eq!(like("50%_off"), "%50\\%\\_off%");
    }
}
