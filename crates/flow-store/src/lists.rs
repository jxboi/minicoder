//! Lists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2): named groups of people.
//!
//! A list doesn't know what it's for. It is **ordered** or not, and its
//! members are added **by hand** (including by workflows) or, from Phase 6,
//! by a **rule**. What a list does comes from where it's used: a form's
//! gate, an event's overflow or priority, a workflow's recipients.
//!
//! - A person is on a list at most once (`list_members` is keyed by both).
//!   Leaving keeps the row, with state `left`; joining again reactivates it.
//! - An ordered list's active members have positions 1, 2, 3…: a new one
//!   joins at the end and positions close up when someone leaves.
//! - Every change is one transaction: the member, a row in
//!   `list_member_changes`, and the runs owed to listening **List changed**
//!   triggers, written to `mini_app_starts` with kind `list_change` so the
//!   editor and the runner claim them the way they claim record starts. A
//!   retry or restart never runs a workflow twice for one change.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::people::{self, Person};
use crate::{Result, Store, StoreError, now_ms};

/// Schema: lists, their members, membership history, and which starts
/// are for a list change rather than a record.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE lists (
        id          TEXT PRIMARY KEY,
        name        TEXT NOT NULL UNIQUE COLLATE NOCASE,
        ordered     INTEGER NOT NULL DEFAULT 0,
        membership  TEXT NOT NULL DEFAULT 'manual',
        rule        TEXT,
        created_at  INTEGER NOT NULL,
        updated_at  INTEGER NOT NULL
    );
    CREATE TABLE list_members (
        list_id     TEXT NOT NULL,
        person_id   TEXT NOT NULL,
        record_id   TEXT,
        state       TEXT NOT NULL,
        position    INTEGER,
        source      TEXT NOT NULL,
        added_at    INTEGER NOT NULL,
        expires_at  INTEGER,
        PRIMARY KEY (list_id, person_id)
    );
    CREATE INDEX list_members_by_person ON list_members (person_id);
    CREATE TABLE list_member_changes (
        id         TEXT PRIMARY KEY,
        list_id    TEXT NOT NULL,
        person_id  TEXT NOT NULL,
        change     TEXT NOT NULL,
        reason     TEXT NOT NULL DEFAULT '',
        run_id     TEXT,
        at         INTEGER NOT NULL
    );
    CREATE INDEX list_member_changes_by_list ON list_member_changes (list_id, at);
    CREATE INDEX list_member_changes_by_person ON list_member_changes (person_id);
    ALTER TABLE mini_app_starts ADD COLUMN kind TEXT NOT NULL DEFAULT 'record';";

/// The kind of **List changed** nodes (`flow_nodes::kinds::LIST_CHANGED`).
pub const CHANGED_KIND: &str = "trigger.list_changed";

/// How a list's members are added.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Membership {
    /// By hand, or by workflows.
    #[default]
    Manual,
    /// Worked out from a rule (Phase 6).
    Rule,
}

impl Membership {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Rule => "rule",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "rule" => Self::Rule,
            _ => Self::Manual,
        }
    }
}

/// A member's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MemberState {
    Active,
    Left,
    /// Moved off a waitlist into a seat (Phase 4).
    Promoted,
    Expired,
}

impl MemberState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Left => "left",
            Self::Promoted => "promoted",
            Self::Expired => "expired",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "left" => Self::Left,
            "promoted" => Self::Promoted,
            "expired" => Self::Expired,
            _ => Self::Active,
        }
    }
}

/// How a member was added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MemberSource {
    Hand,
    Workflow,
    Form,
    Rule,
    Overflow,
}

impl MemberSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hand => "hand",
            Self::Workflow => "workflow",
            Self::Form => "form",
            Self::Rule => "rule",
            Self::Overflow => "overflow",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "workflow" => Self::Workflow,
            "form" => Self::Form,
            "rule" => Self::Rule,
            "overflow" => Self::Overflow,
            _ => Self::Hand,
        }
    }
}

/// What happened to a member: what **List changed** fires on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename = "ListChange")]
pub enum Change {
    Joined,
    Left,
    Promoted,
    Expired,
}

impl Change {
    pub const ALL: [Change; 4] = [Self::Joined, Self::Left, Self::Promoted, Self::Expired];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Joined => "joined",
            Self::Left => "left",
            Self::Promoted => "promoted",
            Self::Expired => "expired",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

/// A row of the Lists page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "PeopleList")]
pub struct List {
    pub id: String,
    pub name: String,
    pub ordered: bool,
    pub membership: Membership,
    /// Phase 6's rule, as **Find records** filters.
    pub rule: Option<Value>,
    /// Active members.
    #[ts(type = "number")]
    pub members: i64,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

/// One person on one list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "ListMember")]
pub struct Member {
    pub list_id: String,
    pub person: Person,
    /// The record that put them there, such as a waitlisted sign-up.
    pub record_id: Option<String>,
    pub state: MemberState,
    /// 1, 2, 3… on an ordered list while active.
    #[ts(type = "number | null")]
    pub position: Option<i64>,
    pub source: MemberSource,
    #[ts(type = "number")]
    pub added_at: i64,
    #[ts(type = "number | null")]
    pub expires_at: Option<i64>,
}

/// One entry of a list's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemberChange {
    pub id: String,
    pub list_id: String,
    pub person_id: String,
    /// Their name and customer ID as they are now.
    pub person_name: String,
    pub customer_id: String,
    pub change: Change,
    pub reason: String,
    pub run_id: Option<String>,
    #[ts(type = "number")]
    pub at: i64,
}

/// What an add or remove did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemberResult {
    pub member: Member,
    /// False when there was nothing to do: already on, or already off.
    pub changed: bool,
    /// The change it made, if any.
    pub change_id: Option<String>,
}

/// Who an add or remove is about, as workflows name them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "by", content = "value", rename_all = "snake_case")]
#[ts(export)]
pub enum Who {
    /// A person's id.
    Person(String),
    CustomerId(String),
    /// An email: the earliest person with it, or a new person.
    Email(String),
    /// A record: its person.
    Record(String),
}

/// What else a change says: why, and which run made it.
#[derive(Debug, Clone, Default)]
pub struct ChangeContext<'a> {
    pub reason: &'a str,
    pub run_id: Option<&'a str>,
    /// The workflow of `run_id`: its own **List changed** triggers don't
    /// start again for this change (the loop guard).
    pub workflow_id: Option<&'a str>,
}

fn not_found(id: &str) -> StoreError {
    StoreError::Invalid(format!("There's no list `{id}`"))
}

fn list_row(r: &rusqlite::Row) -> rusqlite::Result<List> {
    let rule: Option<String> = r.get(4)?;
    Ok(List {
        id: r.get(0)?,
        name: r.get(1)?,
        ordered: r.get(2)?,
        membership: Membership::parse(&r.get::<_, String>(3)?),
        rule: rule.and_then(|r| serde_json::from_str(&r).ok()),
        created_at: r.get(5)?,
        updated_at: r.get(6)?,
        members: r.get(7)?,
    })
}

const LIST_COLUMNS: &str =
    "l.id, l.name, l.ordered, l.membership, l.rule, l.created_at, l.updated_at,
    (SELECT COUNT(*) FROM list_members m WHERE m.list_id = l.id AND m.state = 'active')";

/// A list by id or exact name (case ignored).
pub(crate) fn list_in(conn: &Connection, id: &str) -> Result<List> {
    conn.query_row(
        &format!(
            "SELECT {LIST_COLUMNS} FROM lists l WHERE l.id = ?1
             UNION ALL SELECT {LIST_COLUMNS} FROM lists l WHERE l.name = ?1 COLLATE NOCASE LIMIT 1"
        ),
        [id.trim()],
        list_row,
    )
    .optional()?
    .ok_or_else(|| not_found(id))
}

fn member_row(r: &rusqlite::Row) -> rusqlite::Result<Member> {
    Ok(Member {
        list_id: r.get(0)?,
        record_id: r.get(1)?,
        state: MemberState::parse(&r.get::<_, String>(2)?),
        position: r.get(3)?,
        source: MemberSource::parse(&r.get::<_, String>(4)?),
        added_at: r.get(5)?,
        expires_at: r.get(6)?,
        person: Person {
            id: r.get(7)?,
            customer_id: r.get(8)?,
            name: r.get(9)?,
            email: r.get(10)?,
            phone: r.get(11)?,
            created_at: r.get(12)?,
            updated_at: r.get(13)?,
            records: r.get(14)?,
        },
    })
}

const MEMBER_COLUMNS: &str =
    "m.list_id, m.record_id, m.state, m.position, m.source, m.added_at, m.expires_at,
    p.id, p.customer_id, p.name, p.email, p.phone, p.created_at, p.updated_at,
    (SELECT COUNT(*) FROM mini_app_records r WHERE r.person_id = p.id)";

pub(crate) fn member_in(conn: &Connection, list: &str, person: &str) -> Result<Option<Member>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {MEMBER_COLUMNS} FROM list_members m JOIN people p ON p.id = m.person_id
                 WHERE m.list_id = ?1 AND m.person_id = ?2"
            ),
            params![list, person],
            member_row,
        )
        .optional()?)
}

/// The person `who` names, made from an email if nobody has it yet.
pub(crate) fn resolve(conn: &Connection, who: &Who, now: i64) -> Result<String> {
    let missing = |what: &str| StoreError::Invalid(format!("Nobody has the {what}"));
    match who {
        Who::Person(id) => conn
            .query_row("SELECT id FROM people WHERE id = ?1", [id.trim()], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| missing(&format!("id `{id}`"))),
        Who::CustomerId(id) => conn
            .query_row(
                "SELECT id FROM people WHERE customer_id = ?1 COLLATE NOCASE",
                [id.trim()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| missing(&format!("customer ID `{id}`"))),
        Who::Email(email) => {
            let Some(email) = people::normal_email(email) else {
                return Err(StoreError::Invalid(
                    "No email to look the person up by".into(),
                ));
            };
            let contact = people::Contact {
                email: Some(email),
                ..Default::default()
            };
            people::link(conn, people::MatchBy::Email, &contact, now)?
                .map(|(id, _)| id)
                .ok_or_else(|| missing("email"))
        }
        Who::Record(id) => {
            let person: Option<Option<String>> = conn
                .query_row(
                    "SELECT person_id FROM mini_app_records WHERE id = ?1",
                    [id.trim()],
                    |r| r.get(0),
                )
                .optional()?;
            match person {
                None => Err(StoreError::Invalid(format!("There's no record `{id}`"))),
                Some(None) => Err(StoreError::Invalid(
                    "That record has no person: its form doesn't match people, or it has no contact details".into(),
                )),
                Some(Some(p)) => Ok(p),
            }
        }
    }
}

/// Positions 1, 2, 3… for an ordered list's active members, in their
/// current order.
pub(crate) fn close_up(tx: &Connection, list: &str) -> Result<()> {
    tx.execute(
        "UPDATE list_members SET position = (
            SELECT COUNT(*) FROM list_members o
            WHERE o.list_id = list_members.list_id AND o.state = 'active'
              AND (o.position < list_members.position
                   OR (o.position = list_members.position AND o.added_at < list_members.added_at)
                   OR (o.position = list_members.position AND o.added_at = list_members.added_at
                       AND o.person_id <= list_members.person_id))
         )
         WHERE list_id = ?1 AND state = 'active'
           AND EXISTS (SELECT 1 FROM lists l WHERE l.id = ?1 AND l.ordered = 1)",
        [list],
    )?;
    tx.execute(
        "UPDATE list_members SET position = NULL WHERE list_id = ?1 AND state != 'active'",
        [list],
    )?;
    Ok(())
}

/// The workflows (and nodes) whose **List changed** trigger listens to
/// `list` for `change`: enabled ones in the editor, and published routines.
fn listeners(
    tx: &Connection,
    list: &List,
    change: Change,
    except: Option<&str>,
) -> Result<Vec<(String, String, bool)>> {
    let mut stmt = tx.prepare_cached(
        "SELECT w.id, json_extract(n.value, '$.id'), 0, json_extract(n.value, '$.config.changes')
         FROM workflows w, json_each(w.graph, '$.nodes') n
         WHERE w.triggers_enabled = 1
           AND w.id IS NOT ?4
           AND NOT EXISTS (SELECT 1 FROM published p WHERE p.workflow_id = w.id)
           AND json_extract(n.value, '$.kind') = ?1
           AND json_extract(n.value, '$.config.list') IN (?2, ?3)
         UNION ALL
         SELECT p.workflow_id, json_extract(n.value, '$.id'), 1, json_extract(n.value, '$.config.changes')
         FROM published p
         JOIN workflow_revisions r ON r.id = p.revision_id,
              json_each(r.graph, '$.nodes') n
         WHERE p.workflow_id IS NOT ?4
           AND json_extract(n.value, '$.kind') = ?1
           AND json_extract(n.value, '$.config.list') IN (?2, ?3)
         ORDER BY 1, 2",
    )?;
    let rows = stmt.query_map(params![CHANGED_KIND, list.id, list.name, except], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, bool>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (workflow, node, routine, changes) = row?;
        // `changes` is one change, `any`, or (from JSON) a list of them.
        let wanted: Vec<String> = match changes.as_deref().map(str::trim) {
            None | Some("") | Some("any") => vec![],
            Some(c) => serde_json::from_str(c).unwrap_or_else(|_| vec![c.to_string()]),
        };
        if wanted.is_empty() || wanted.iter().any(|w| w == change.as_str()) {
            out.push((workflow, node, routine));
        }
    }
    Ok(out)
}

/// Writes one change: its history row and the runs it owes.
pub(crate) fn record_change(
    tx: &Connection,
    list: &List,
    person: &str,
    change: Change,
    ctx: &ChangeContext,
    now: i64,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO list_member_changes (id, list_id, person_id, change, reason, run_id, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            list.id,
            person,
            change.as_str(),
            ctx.reason,
            ctx.run_id,
            now
        ],
    )?;
    for (workflow, node, routine) in listeners(tx, list, change, ctx.workflow_id)? {
        tx.execute(
            "INSERT OR IGNORE INTO mini_app_starts
               (record_id, app_id, workflow_id, node_id, state, created_at, routine, kind)
             VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6, 'list_change')",
            params![id, list.id, workflow, node, now, routine],
        )?;
    }
    tx.execute(
        "UPDATE lists SET updated_at = ?2 WHERE id = ?1",
        params![list.id, now],
    )?;
    Ok(id)
}

/// Puts a person on a list, at the end if it's ordered. Does nothing when
/// they're already on it.
pub(crate) fn join(
    tx: &Connection,
    list: &List,
    person: &str,
    source: MemberSource,
    record: Option<&str>,
    ctx: &ChangeContext,
    now: i64,
) -> Result<MemberResult> {
    if let Some(m) = member_in(tx, &list.id, person)?
        && m.state == MemberState::Active
    {
        return Ok(MemberResult {
            member: m,
            changed: false,
            change_id: None,
        });
    }
    let position: Option<i64> = if list.ordered {
        Some(tx.query_row(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM list_members
             WHERE list_id = ?1 AND state = 'active'",
            [&list.id],
            |r| r.get(0),
        )?)
    } else {
        None
    };
    tx.execute(
        "INSERT INTO list_members (list_id, person_id, record_id, state, position, source, added_at)
         VALUES (?1, ?2, ?3, 'active', ?4, ?5, ?6)
         ON CONFLICT (list_id, person_id) DO UPDATE SET
            record_id = excluded.record_id, state = 'active', position = excluded.position,
            source = excluded.source, added_at = excluded.added_at, expires_at = NULL",
        params![list.id, person, record, position, source.as_str(), now],
    )?;
    let change_id = record_change(tx, list, person, Change::Joined, ctx, now)?;
    Ok(MemberResult {
        member: member_in(tx, &list.id, person)?.expect("just added"),
        changed: true,
        change_id: Some(change_id),
    })
}

/// Takes a person off a list with `state` (left, promoted or expired),
/// closing up positions.
pub(crate) fn leave(
    tx: &Connection,
    list: &List,
    person: &str,
    state: MemberState,
    ctx: &ChangeContext,
    now: i64,
) -> Result<Option<MemberResult>> {
    let Some(m) = member_in(tx, &list.id, person)? else {
        return Ok(None);
    };
    if m.state != MemberState::Active {
        return Ok(Some(MemberResult {
            member: m,
            changed: false,
            change_id: None,
        }));
    }
    tx.execute(
        "UPDATE list_members SET state = ?3, position = NULL WHERE list_id = ?1 AND person_id = ?2",
        params![list.id, person, state.as_str()],
    )?;
    close_up(tx, &list.id)?;
    let change = match state {
        MemberState::Promoted => Change::Promoted,
        MemberState::Expired => Change::Expired,
        _ => Change::Left,
    };
    let change_id = record_change(tx, list, person, change, ctx, now)?;
    Ok(Some(MemberResult {
        member: member_in(tx, &list.id, person)?.expect("still there"),
        changed: true,
        change_id: Some(change_id),
    }))
}

fn check_name(name: &str) -> Result<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(StoreError::Invalid("Give the list a name".into()));
    }
    if name.chars().count() > 80 {
        return Err(StoreError::Invalid(
            "Use a list name under 80 characters".into(),
        ));
    }
    Ok(name)
}

fn name_taken(e: rusqlite::Error, name: &str) -> StoreError {
    match e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            StoreError::Invalid(format!("There's already a list named “{name}”"))
        }
        e => e.into(),
    }
}

fn refuse_rule(list: &List) -> Result<()> {
    if list.membership == Membership::Rule {
        return Err(StoreError::Invalid(format!(
            "“{}” works out its members from a rule, so people can't be added or removed by hand",
            list.name
        )));
    }
    Ok(())
}

impl Store {
    /// Every list, by name.
    pub fn lists(&self) -> Result<Vec<List>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {LIST_COLUMNS} FROM lists l ORDER BY l.name COLLATE NOCASE"
        ))?;
        let rows = stmt.query_map([], list_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A list by id or exact name.
    pub fn get_list(&self, id: &str) -> Result<List> {
        list_in(&self.conn, id)
    }

    pub fn create_list(&self, name: &str, ordered: bool) -> Result<List> {
        let name = check_name(name)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_ms();
        self.conn
            .execute(
                "INSERT INTO lists (id, name, ordered, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![id, name, ordered, now],
            )
            .map_err(|e| name_taken(e, &name))?;
        self.get_list(&id)
    }

    /// Renames a list, or changes whether it's ordered (turning order on
    /// numbers the members by when they joined).
    pub fn update_list(&self, id: &str, name: &str, ordered: bool) -> Result<List> {
        let name = check_name(name)?;
        // Inside Chat's transaction, or its own.
        let transaction = self.begin_if_needed()?;
        let tx = &self.conn;
        let list = list_in(tx, id)?;
        tx.execute(
            "UPDATE lists SET name = ?2, ordered = ?3, updated_at = ?4 WHERE id = ?1",
            params![list.id, name, ordered, now_ms()],
        )
        .map_err(|e| name_taken(e, &name))?;
        if ordered && !list.ordered {
            tx.execute(
                "UPDATE list_members SET position = (
                    SELECT COUNT(*) FROM list_members o WHERE o.list_id = list_members.list_id
                      AND o.state = 'active'
                      AND (o.added_at < list_members.added_at
                           OR (o.added_at = list_members.added_at AND o.person_id <= list_members.person_id)))
                 WHERE list_id = ?1 AND state = 'active'",
                [&list.id],
            )?;
        } else if !ordered {
            tx.execute(
                "UPDATE list_members SET position = NULL WHERE list_id = ?1",
                [&list.id],
            )?;
        }
        if let Some(t) = transaction {
            t.commit()?;
        }
        self.get_list(id)
    }

    /// Makes a list's members come from `rule` (Phase 6), or by hand again
    /// with none (its members stay). Recomputes at once.
    pub fn save_list_rule(&self, id: &str, rule: Option<ListRule>) -> Result<List> {
        // Inside Chat's transaction, or its own.
        let transaction = self.begin_if_needed()?;
        let tx = &self.conn;
        let list = list_in(tx, id)?;
        match &rule {
            Some(r) => {
                matched(tx, r)?;
                for f in &r.filters {
                    if f.field.trim().is_empty() {
                        return Err(StoreError::Invalid(
                            "Each rule needs a field to look at".into(),
                        ));
                    }
                }
                tx.execute(
                    "UPDATE lists SET membership = 'rule', rule = ?2, updated_at = ?3 WHERE id = ?1",
                    params![list.id, serde_json::to_string(r)?, now_ms()],
                )?;
            }
            None => {
                tx.execute(
                    "UPDATE lists SET membership = 'manual', rule = NULL, updated_at = ?2 WHERE id = ?1",
                    params![list.id, now_ms()],
                )?;
            }
        }
        let list = list_in(tx, &list.id)?;
        recompute(tx, &list, now_ms())?;
        if let Some(t) = transaction {
            t.commit()?;
        }
        self.get_list(id)
    }

    /// Deletes a list with its members and history. Refused while a form
    /// or event uses it.
    pub fn delete_list(&self, id: &str) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let list = list_in(&tx, id)?;
        if let Some(user) = list_user(&tx, &list.id)? {
            return Err(StoreError::Invalid(format!(
                "“{}” is used by {user}; stop using it there first",
                list.name
            )));
        }
        tx.execute("DELETE FROM list_members WHERE list_id = ?1", [&list.id])?;
        tx.execute(
            "DELETE FROM list_member_changes WHERE list_id = ?1",
            [&list.id],
        )?;
        tx.execute("DELETE FROM lists WHERE id = ?1", [&list.id])?;
        tx.commit()?;
        Ok(())
    }

    /// A list's members: the active ones in order (by position, else by
    /// name), then, with `all`, everyone who left. At most `limit`.
    pub fn list_members(&self, id: &str, all: bool, limit: Option<u32>) -> Result<Vec<Member>> {
        let list = self.get_list(id)?;
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {MEMBER_COLUMNS} FROM list_members m JOIN people p ON p.id = m.person_id
             WHERE m.list_id = ?1 AND (?2 OR m.state = 'active')
             ORDER BY m.state != 'active', m.position, p.name COLLATE NOCASE, m.added_at
             LIMIT ?3"
        ))?;
        let limit = limit.map_or(-1, i64::from);
        let rows = stmt.query_map(params![list.id, all, limit], member_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether `who` is an active member, with their membership if so.
    pub fn list_member(&self, id: &str, who: &Who) -> Result<Option<Member>> {
        let list = self.get_list(id)?;
        // Looking up never makes a person.
        let person = match who {
            Who::Email(email) => match people::normal_email(email) {
                Some(e) => self
                    .conn
                    .query_row(
                        "SELECT p.id FROM people p JOIN list_members m ON m.person_id = p.id
                         WHERE p.email = ?1 AND m.list_id = ?2 AND m.state = 'active' LIMIT 1",
                        params![e, list.id],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?,
                None => None,
            },
            other => resolve(&self.conn, other, now_ms()).ok(),
        };
        let Some(person) = person else {
            return Ok(None);
        };
        Ok(member_in(&self.conn, &list.id, &person)?.filter(|m| m.state == MemberState::Active))
    }

    /// Puts `who` on a list. Already on: nothing changes, and the result
    /// says so.
    pub fn add_to_list(
        &self,
        id: &str,
        who: &Who,
        source: MemberSource,
        ctx: &ChangeContext,
    ) -> Result<MemberResult> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let list = list_in(&tx, id)?;
        refuse_rule(&list)?;
        let now = now_ms();
        let person = resolve(&tx, who, now)?;
        let record = match who {
            Who::Record(r) => Some(r.as_str()),
            _ => None,
        };
        let out = join(&tx, &list, &person, source, record, ctx, now)?;
        tx.commit()?;
        Ok(out)
    }

    /// Takes `who` off a list. Not on it: nothing changes, and the result
    /// says so.
    pub fn remove_from_list(
        &self,
        id: &str,
        who: &Who,
        ctx: &ChangeContext,
    ) -> Result<Option<MemberResult>> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let list = list_in(&tx, id)?;
        refuse_rule(&list)?;
        let now = now_ms();
        let person = match who {
            Who::Email(email) => {
                let e = people::normal_email(email).unwrap_or_default();
                tx.query_row(
                    "SELECT p.id FROM people p JOIN list_members m ON m.person_id = p.id
                     WHERE p.email = ?1 AND m.list_id = ?2 ORDER BY m.state != 'active' LIMIT 1",
                    params![e, list.id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            }
            other => Some(resolve(&tx, other, now)?),
        };
        let Some(person) = person else {
            return Ok(None);
        };
        let out = leave(&tx, &list, &person, MemberState::Left, ctx, now)?;
        tx.commit()?;
        Ok(out)
    }

    /// Moves an active member of an ordered list to `position` (1 is
    /// first), shifting the others.
    pub fn move_member(&self, id: &str, person: &str, position: i64) -> Result<Vec<Member>> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let list = list_in(&tx, id)?;
        if !list.ordered {
            return Err(StoreError::Invalid(format!(
                "“{}” isn't ordered",
                list.name
            )));
        }
        let Some(m) = member_in(&tx, &list.id, person)?.filter(|m| m.state == MemberState::Active)
        else {
            return Err(StoreError::Invalid("They're not on this list".into()));
        };
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM list_members WHERE list_id = ?1 AND state = 'active'",
            [&list.id],
            |r| r.get(0),
        )?;
        let to = position.clamp(1, count.max(1));
        let from = m.position.unwrap_or(to);
        if to < from {
            tx.execute(
                "UPDATE list_members SET position = position + 1
                 WHERE list_id = ?1 AND state = 'active' AND position >= ?2 AND position < ?3",
                params![list.id, to, from],
            )?;
        } else if to > from {
            tx.execute(
                "UPDATE list_members SET position = position - 1
                 WHERE list_id = ?1 AND state = 'active' AND position > ?2 AND position <= ?3",
                params![list.id, from, to],
            )?;
        }
        tx.execute(
            "UPDATE list_members SET position = ?3 WHERE list_id = ?1 AND person_id = ?2",
            params![list.id, person, to],
        )?;
        tx.commit()?;
        self.list_members(id, false, None)
    }

    /// A list's history, newest first; only `person`'s when given.
    pub fn list_history(
        &self,
        id: &str,
        person: Option<&str>,
        limit: u32,
    ) -> Result<Vec<MemberChange>> {
        let list = self.get_list(id)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT c.id, c.list_id, c.person_id, COALESCE(p.name, ''), COALESCE(p.customer_id, ''),
                    c.change, c.reason, c.run_id, c.at
             FROM list_member_changes c LEFT JOIN people p ON p.id = c.person_id
             WHERE c.list_id = ?1 AND (?2 IS NULL OR c.person_id = ?2)
             ORDER BY c.at DESC, c.rowid DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![list.id, person, limit], |r| {
            Ok(MemberChange {
                id: r.get(0)?,
                list_id: r.get(1)?,
                person_id: r.get(2)?,
                person_name: r.get(3)?,
                customer_id: r.get(4)?,
                change: Change::parse(&r.get::<_, String>(5)?).unwrap_or(Change::Joined),
                reason: r.get(6)?,
                run_id: r.get(7)?,
                at: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What **List changed** emits for one change, and its run's one-line
    /// detail.
    pub fn list_change_submission(&self, change_id: &str) -> Result<(Value, String)> {
        let (list_id, person_id, change, reason, at): (String, String, String, String, i64) =
            self.conn
                .query_row(
                    "SELECT list_id, person_id, change, reason, at FROM list_member_changes WHERE id = ?1",
                    [change_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::Invalid(format!("change `{change_id}` is gone")))?;
        let list = self.get_list(&list_id)?;
        let person = self.person(&person_id)?;
        let member = member_in(&self.conn, &list.id, &person.id)?;
        let record = match member.as_ref().and_then(|m| m.record_id.as_deref()) {
            Some(r) => self.record(r).ok(),
            None => None,
        };
        let detail = format!(
            "{} {change} {}",
            if person.name.is_empty() {
                &person.customer_id
            } else {
                &person.name
            },
            list.name
        );
        let input = serde_json::json!({
            "change": change,
            "reason": reason,
            "at": at,
            "list": { "id": list.id, "name": list.name, "ordered": list.ordered },
            "person": person,
            "member": member,
            "position": member.as_ref().and_then(|m| m.position),
            "record": record,
        });
        Ok((input, detail))
    }
}

/// A rule list's rule (Phase 6): a form, and **Find records**' filters
/// and time bounds. A person is a member while their latest record on the
/// form, in that time, matches every filter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ListRule {
    /// The form, by id or slug.
    pub app_id: String,
    pub filters: Vec<crate::mini_apps::FindFilter>,
    #[ts(type = "number | null")]
    pub created_after: Option<i64>,
    #[ts(type = "number | null")]
    pub created_before: Option<i64>,
}

/// The people a rule matches now.
fn matched(conn: &Connection, rule: &ListRule) -> Result<Vec<String>> {
    let app = conn
        .query_row(
            "SELECT id FROM mini_apps WHERE id = ?1 UNION ALL SELECT id FROM mini_apps WHERE slug = ?1 LIMIT 1",
            [rule.app_id.trim()],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .ok_or_else(|| StoreError::Invalid(format!("The rule's form `{}` is gone", rule.app_id)))?;
    let query = crate::mini_apps::FindQuery {
        filters: rule.filters.clone(),
        created_after: rule.created_after,
        created_before: rule.created_before,
        ..Default::default()
    };
    let (filter, args) = crate::mini_apps::find_filter(&app, &query)?;
    // Only each person's latest record in range counts.
    let sql = format!(
        "SELECT DISTINCT person_id FROM mini_app_records
         WHERE person_id IS NOT NULL AND {filter}
           AND mini_app_records.rowid = (
             SELECT l.rowid FROM mini_app_records l
             WHERE l.app_id = mini_app_records.app_id AND l.person_id = mini_app_records.person_id
               AND (?2 IS NULL OR l.created_at >= ?2) AND (?3 IS NULL OR l.created_at < ?3)
             ORDER BY l.created_at DESC, l.rowid DESC LIMIT 1)"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Brings a rule list's members in line with its rule: who now matches
/// joins (*became eligible*), who doesn't leaves (*no longer eligible*),
/// each a change **List changed** fires on.
pub(crate) fn recompute(conn: &Connection, list: &List, now: i64) -> Result<()> {
    let Some(rule) = list
        .rule
        .clone()
        .filter(|_| list.membership == Membership::Rule)
        .and_then(|r| serde_json::from_value::<ListRule>(r).ok())
    else {
        return Ok(());
    };
    let want: std::collections::BTreeSet<String> = matched(conn, &rule)?.into_iter().collect();
    let have: std::collections::BTreeSet<String> = {
        let mut stmt = conn.prepare(
            "SELECT person_id FROM list_members WHERE list_id = ?1 AND state = 'active'",
        )?;
        stmt.query_map([&list.id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for person in want.difference(&have) {
        join(
            conn,
            list,
            person,
            MemberSource::Rule,
            None,
            &ChangeContext {
                reason: "became eligible",
                ..Default::default()
            },
            now,
        )?;
    }
    for person in have.difference(&want) {
        leave(
            conn,
            list,
            person,
            MemberState::Left,
            &ChangeContext {
                reason: "no longer eligible",
                ..Default::default()
            },
            now,
        )?;
    }
    Ok(())
}

/// After a record of `app_id` is added, changed or deleted: every rule
/// list on that form is recomputed, in the same transaction.
pub(crate) fn record_changed(conn: &Connection, app_id: &str, now: i64) -> Result<()> {
    let slug: Option<String> = conn
        .query_row("SELECT slug FROM mini_apps WHERE id = ?1", [app_id], |r| {
            r.get(0)
        })
        .optional()?;
    let ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM lists WHERE membership = 'rule'
               AND json_extract(rule, '$.appId') IN (?1, ?2)",
        )?;
        stmt.query_map(params![app_id, slug], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for id in ids {
        let list = list_in(conn, &id)?;
        recompute(conn, &list, now)?;
    }
    Ok(())
}

/// What uses a list, for refusing to delete it: a form's gate or an
/// event's overflow or priority (Phases 3 to 5).
pub(crate) fn list_user(conn: &Connection, list: &str) -> Result<Option<String>> {
    let form: Option<String> = conn
        .query_row(
            "SELECT a.name FROM mini_apps a JOIN mini_app_revisions r
               ON r.app_id = a.id AND r.revision = a.revision
             WHERE json_extract(r.settings, '$.gate.listId') = ?1 LIMIT 1",
            [list],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(name) = form {
        return Ok(Some(format!("the form “{name}”")));
    }
    let has_column = |c: &str| -> Result<bool> {
        Ok(conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('events') WHERE name = ?1)",
            [c],
            |r| r.get(0),
        )?)
    };
    for column in ["overflow_list", "priority_list"] {
        if has_column(column)? {
            let event: Option<String> = conn
                .query_row(
                    &format!("SELECT name FROM events WHERE {column} = ?1 LIMIT 1"),
                    [list],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(name) = event {
                return Ok(Some(format!("the event “{name}”")));
            }
        }
    }
    Ok(None)
}

/// A forgotten person's memberships and history go, closing up positions.
pub(crate) fn forget(tx: &Connection, person: &str) -> Result<()> {
    let lists: Vec<String> = {
        let mut stmt = tx.prepare("SELECT list_id FROM list_members WHERE person_id = ?1")?;
        stmt.query_map([person], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    tx.execute("DELETE FROM list_members WHERE person_id = ?1", [person])?;
    tx.execute(
        "DELETE FROM mini_app_starts WHERE kind = 'list_change' AND record_id IN
           (SELECT id FROM list_member_changes WHERE person_id = ?1)",
        [person],
    )?;
    tx.execute(
        "DELETE FROM list_member_changes WHERE person_id = ?1",
        [person],
    )?;
    for list in lists {
        close_up(tx, &list)?;
    }
    Ok(())
}

/// How many lists a person is on, active or not.
pub(crate) fn membership_count(conn: &Connection, person: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM list_members WHERE person_id = ?1",
        [person],
        |r| r.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mini_apps::StartKind;
    use serde_json::json;

    fn email(e: &str) -> Who {
        Who::Email(e.into())
    }

    fn hand() -> ChangeContext<'static> {
        ChangeContext::default()
    }

    fn positions(store: &Store, list: &str) -> Vec<(String, Option<i64>)> {
        store
            .list_members(list, false, None)
            .unwrap()
            .into_iter()
            .map(|m| (m.person.email.unwrap_or_default(), m.position))
            .collect()
    }

    /// A workflow whose **List changed** trigger listens to `list`.
    fn listening(store: &Store, list: &str, changes: Value) -> String {
        let mut wf = store.create("Welcome").unwrap();
        wf.nodes = serde_json::from_value(json!([{
            "id": "changed", "kind": CHANGED_KIND, "position": {"x": 0, "y": 0},
            "config": {"list": list, "changes": changes}
        }]))
        .unwrap();
        store.save(&wf).unwrap();
        store.set_triggers_enabled(&wf.id, true).unwrap();
        wf.id
    }

    #[test]
    fn a_person_is_on_a_list_once_and_positions_close_up() {
        let store = Store::open_in_memory().unwrap();
        let wait = store.create_list("Waitlist", true).unwrap();
        assert!(
            store.create_list(" waitlist ", false).is_err(),
            "names are unique, case ignored"
        );
        for e in ["a@x.io", "b@x.io", "c@x.io"] {
            let r = store
                .add_to_list(&wait.id, &email(e), MemberSource::Hand, &hand())
                .unwrap();
            assert!(r.changed);
        }
        let again = store
            .add_to_list(&wait.id, &email("B@x.io"), MemberSource::Hand, &hand())
            .unwrap();
        assert!(!again.changed, "already on: nothing to do");
        assert_eq!(again.member.position, Some(2));
        assert_eq!(
            positions(&store, &wait.id),
            [
                ("a@x.io".into(), Some(1)),
                ("b@x.io".into(), Some(2)),
                ("c@x.io".into(), Some(3))
            ]
        );
        let gone = store
            .remove_from_list(&wait.id, &email("a@x.io"), &hand())
            .unwrap()
            .unwrap();
        assert_eq!((gone.changed, gone.member.state), (true, MemberState::Left));
        assert_eq!(
            positions(&store, &wait.id),
            [("b@x.io".into(), Some(1)), ("c@x.io".into(), Some(2))]
        );
        assert!(
            !store
                .remove_from_list(&wait.id, &email("a@x.io"), &hand())
                .unwrap()
                .unwrap()
                .changed
        );
        // Joining again puts them at the end.
        store
            .add_to_list(&wait.id, &email("a@x.io"), MemberSource::Hand, &hand())
            .unwrap();
        assert_eq!(positions(&store, &wait.id)[2], ("a@x.io".into(), Some(3)));
        // Moving to the front shifts the others down.
        let a = store
            .list_member(&wait.id, &email("a@x.io"))
            .unwrap()
            .unwrap();
        store.move_member(&wait.id, &a.person.id, 1).unwrap();
        assert_eq!(
            positions(&store, &wait.id),
            [
                ("a@x.io".into(), Some(1)),
                ("b@x.io".into(), Some(2)),
                ("c@x.io".into(), Some(3))
            ]
        );
        assert_eq!(store.get_list(&wait.id).unwrap().members, 3);
        let history = store
            .list_history(&wait.id, Some(&a.person.id), 10)
            .unwrap();
        assert_eq!(
            history.iter().map(|c| c.change).collect::<Vec<_>>(),
            [Change::Joined, Change::Left, Change::Joined]
        );
        assert_eq!(
            store.list_member(&wait.id, &email("nobody@x.io")).unwrap(),
            None
        );
        assert!(
            store.people(Some("nobody")).unwrap().is_empty(),
            "looking up makes nobody"
        );
    }

    #[test]
    fn people_are_found_by_id_customer_id_email_or_record() {
        let store = Store::open_in_memory().unwrap();
        let vip = store.create_list("VIP", false).unwrap();
        let r = store
            .add_to_list(&vip.id, &email("Ann@X.io"), MemberSource::Hand, &hand())
            .unwrap();
        let ann = r.member.person.clone();
        assert_eq!(
            (ann.customer_id.as_str(), ann.email.as_deref()),
            ("C-0001", Some("ann@x.io"))
        );
        for who in [
            Who::Person(ann.id.clone()),
            Who::CustomerId("c-0001".into()),
            email("ann@x.io"),
        ] {
            assert!(
                store.list_member(&vip.id, &who).unwrap().is_some(),
                "{who:?}"
            );
        }
        assert!(
            store
                .add_to_list(
                    &vip.id,
                    &Who::CustomerId("C-9999".into()),
                    MemberSource::Hand,
                    &hand()
                )
                .is_err()
        );
        assert!(
            store
                .add_to_list(
                    &vip.id,
                    &Who::Record("nope".into()),
                    MemberSource::Hand,
                    &hand()
                )
                .is_err()
        );
    }

    #[test]
    fn each_change_owes_listening_workflows_one_run() {
        let store = Store::open_in_memory().unwrap();
        let news = store.create_list("Newsletter", false).unwrap();
        let all = listening(&store, &news.name, json!("any"));
        let left_only = listening(&store, &news.id, json!("left"));
        store
            .add_to_list(&news.id, &email("a@x.io"), MemberSource::Hand, &hand())
            .unwrap();
        store
            .add_to_list(&news.id, &email("a@x.io"), MemberSource::Hand, &hand())
            .unwrap();
        // A workflow's own change doesn't start it again.
        let ctx = ChangeContext {
            reason: "unsubscribed",
            run_id: Some("run-1"),
            workflow_id: Some(&all),
        };
        store
            .remove_from_list(&news.id, &email("a@x.io"), &ctx)
            .unwrap();
        let claimed = store.claim_starts().unwrap();
        let mut got: Vec<_> = claimed
            .iter()
            .map(|s| (s.workflow_id.as_str(), s.kind))
            .collect();
        got.sort();
        let mut want = vec![
            (all.as_str(), StartKind::ListChange),
            (left_only.as_str(), StartKind::ListChange),
        ];
        want.sort();
        assert_eq!(
            got, want,
            "joined once for `all`, left once for `left only`"
        );
        assert!(store.claim_starts().unwrap().is_empty(), "claimed once");
        let left = claimed.iter().find(|s| s.workflow_id == left_only).unwrap();
        let (input, detail) = store.list_change_submission(&left.record_id).unwrap();
        assert_eq!(
            (input["change"].as_str(), input["reason"].as_str()),
            (Some("left"), Some("unsubscribed"))
        );
        assert_eq!(input["person"]["email"], "a@x.io");
        assert_eq!(input["list"]["name"], "Newsletter");
        assert_eq!(detail, "C-0001 left Newsletter");
    }

    #[test]
    fn forgetting_a_person_takes_them_off_every_list() {
        let store = Store::open_in_memory().unwrap();
        let wait = store.create_list("Waitlist", true).unwrap();
        let vip = store.create_list("VIP", false).unwrap();
        for e in ["a@x.io", "b@x.io"] {
            store
                .add_to_list(&wait.id, &email(e), MemberSource::Hand, &hand())
                .unwrap();
        }
        store
            .add_to_list(&vip.id, &email("a@x.io"), MemberSource::Hand, &hand())
            .unwrap();
        let a = store
            .list_member(&wait.id, &email("a@x.io"))
            .unwrap()
            .unwrap()
            .person;
        assert_eq!(store.forget_preview(&a.id).unwrap().lists, 2);
        store.forget_person(&a.id).unwrap();
        assert_eq!(positions(&store, &wait.id), [("b@x.io".into(), Some(1))]);
        assert_eq!(store.get_list(&vip.id).unwrap().members, 0);
        assert!(
            store
                .list_history(&wait.id, Some(&a.id), 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rule_lists_refuse_hand_changes_and_lists_can_go() {
        let store = Store::open_in_memory().unwrap();
        let members = store.create_list("Members only", false).unwrap();
        store
            .conn
            .execute(
                "UPDATE lists SET membership = 'rule' WHERE id = ?1",
                [&members.id],
            )
            .unwrap();
        let e = store
            .add_to_list(
                &members.id,
                &email("a@x.io"),
                MemberSource::Workflow,
                &hand(),
            )
            .unwrap_err();
        assert!(e.to_string().contains("from a rule"), "{e}");
        let renamed = store.update_list(&members.id, "Members", true).unwrap();
        assert_eq!((renamed.name.as_str(), renamed.ordered), ("Members", true));
        store.delete_list("members").unwrap();
        assert!(store.lists().unwrap().is_empty());
    }

    fn members_only(store: &Store, list: &str, message: &str) -> crate::mini_apps::MiniApp {
        store
            .create_mini_app(
                "Members only",
                "",
                &json!([
                    { "label": "Name", "name": "name", "type": "text" },
                    { "label": "Email", "name": "email", "type": "email" }
                ]),
                &crate::mini_apps::MiniAppSettings {
                    gate: crate::mini_apps::Gate {
                        list_id: Some(list.into()),
                        message: message.into(),
                    },
                    ..Default::default()
                },
            )
            .unwrap()
    }

    fn submit(
        store: &Store,
        app: &crate::mini_apps::MiniApp,
        email: &str,
        source: crate::mini_apps::RecordSource,
    ) -> Result<crate::mini_apps::MiniAppRecord> {
        let check = |fields: &Value, values: &serde_json::Map<String, Value>| {
            Ok(fields
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    let k = f["name"].as_str().unwrap().to_string();
                    let v = values.get(&k).cloned().unwrap_or(json!(""));
                    (k, v)
                })
                .collect())
        };
        store.add_record(
            crate::mini_apps::NewRecord {
                app_id: &app.id,
                revision: app.revision,
                values: json!({ "name": "Guest", "email": email })
                    .as_object()
                    .unwrap(),
                source,
                source_run: None,
                source_workflow: None,
            },
            &check,
        )
    }

    /// Phase 3's release check: a *Members only* form refuses an email
    /// that isn't on the list, accepts one that is, and accepts it again
    /// right after the person is added.
    #[test]
    fn a_gated_form_accepts_only_the_lists_members() {
        use crate::mini_apps::RecordSource::{Page, Workflow};
        let store = Store::open_in_memory().unwrap();
        let members = store.create_list("Members", false).unwrap();
        store
            .add_to_list(&members.id, &email("ann@x.io"), MemberSource::Hand, &hand())
            .unwrap();
        let form = members_only(&store, "Members", "");
        let refused = submit(&store, &form, "bo@x.io", Page).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "Sorry, this form is only for people on the Members list"
        );
        assert!(
            store
                .records(&form.id, &Default::default())
                .unwrap()
                .records
                .is_empty(),
            "nothing saved"
        );
        assert!(submit(&store, &form, " ANN@x.io ", Page).is_ok());
        // Added a moment ago: accepted at once.
        store
            .add_to_list(&members.id, &email("bo@x.io"), MemberSource::Hand, &hand())
            .unwrap();
        assert!(submit(&store, &form, "bo@x.io", Page).is_ok());
        // Gone from the list: refused again, from a workflow too.
        store
            .remove_from_list(&members.id, &email("bo@x.io"), &hand())
            .unwrap();
        let e = submit(&store, &form, "bo@x.io", Workflow).unwrap_err();
        assert!(
            e.to_string()
                .contains("only for people on the Members list"),
            "{e}"
        );
        // Its own message, and a list in use can't be deleted.
        let custom = members_only(&store, &members.id, "Members only: ask the desk to join.");
        assert_eq!(
            submit(&store, &custom, "cy@x.io", Page)
                .unwrap_err()
                .to_string(),
            "Members only: ask the desk to join."
        );
        assert!(
            store
                .delete_list(&members.id)
                .unwrap_err()
                .to_string()
                .contains("used by the form")
        );
        // A gate must name a list that exists.
        let bad = store.create_mini_app(
            "Bad",
            "",
            &json!([]),
            &crate::mini_apps::MiniAppSettings {
                gate: crate::mini_apps::Gate {
                    list_id: Some("Nope".into()),
                    message: String::new(),
                },
                ..Default::default()
            },
        );
        assert!(
            bad.unwrap_err()
                .to_string()
                .contains("there's no list “Nope”")
        );
    }

    fn annual(store: &Store) -> crate::mini_apps::MiniApp {
        store
            .create_mini_app(
                "Annual signup",
                "",
                &json!([
                    { "label": "Name", "name": "name", "type": "text" },
                    { "label": "Email", "name": "email", "type": "email" },
                    { "label": "Member?", "name": "member", "type": "select", "options": "Yes\nNo" }
                ]),
                &Default::default(),
            )
            .unwrap()
    }

    fn answer(
        store: &Store,
        app: &crate::mini_apps::MiniApp,
        email: &str,
        member: &str,
    ) -> crate::mini_apps::MiniAppRecord {
        let check = |fields: &Value, values: &serde_json::Map<String, Value>| {
            Ok(fields
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    let k = f["name"].as_str().unwrap().to_string();
                    (k.clone(), values.get(&k).cloned().unwrap_or(json!("")))
                })
                .collect())
        };
        store
            .add_record(
                crate::mini_apps::NewRecord {
                    app_id: &app.id,
                    revision: app.revision,
                    values: json!({ "name": "Guest", "email": email, "member": member })
                        .as_object()
                        .unwrap(),
                    source: crate::mini_apps::RecordSource::Page,
                    source_run: None,
                    source_workflow: None,
                },
                &check,
            )
            .unwrap()
    }

    /// Phase 6's release check: a new *Annual signup* record with
    /// *Member? = Yes* makes that person able to submit the *Members only*
    /// form in the same request; answering *No* removes them and fires one
    /// change.
    #[test]
    fn a_rule_list_follows_the_forms_answers() {
        use crate::mini_apps::{FindFilter, FindOp, RecordSource::Page};
        let store = Store::open_in_memory().unwrap();
        let app = annual(&store);
        let members = store.create_list("Members", false).unwrap();
        let rule = ListRule {
            app_id: app.slug.clone(),
            filters: vec![FindFilter {
                field: "member".into(),
                op: FindOp::Equals,
                value: "yes".into(),
            }],
            ..Default::default()
        };
        // Someone who answered before the rule was saved joins when it is.
        answer(&store, &app, "early@x.io", "Yes");
        let saved = store.save_list_rule(&members.id, Some(rule)).unwrap();
        assert_eq!((saved.membership, saved.members), (Membership::Rule, 1));
        let gated = members_only(&store, "Members", "");
        listening(&store, "Members", json!("any"));
        assert!(submit(&store, &gated, "ann@x.io", Page).is_err());
        answer(&store, &app, "ann@x.io", "Yes");
        assert!(
            submit(&store, &gated, "ann@x.io", Page).is_ok(),
            "eligible at once"
        );
        let ann = store
            .list_member("Members", &email("ann@x.io"))
            .unwrap()
            .unwrap();
        assert_eq!(ann.source, MemberSource::Rule);
        // Answering No again takes her off, with exactly one change.
        let before = store
            .list_history("Members", Some(&ann.person.id), 10)
            .unwrap()
            .len();
        answer(&store, &app, "ann@x.io", "No");
        assert!(
            store
                .list_member("Members", &email("ann@x.io"))
                .unwrap()
                .is_none()
        );
        let history = store
            .list_history("Members", Some(&ann.person.id), 10)
            .unwrap();
        assert_eq!(history.len(), before + 1);
        assert_eq!(
            (history[0].change, history[0].reason.as_str()),
            (Change::Left, "no longer eligible")
        );
        assert!(submit(&store, &gated, "ann@x.io", Page).is_err());
        // Ann's joining and leaving each owe the listening workflow one run.
        let starts = store.claim_starts().unwrap();
        assert_eq!(
            starts
                .iter()
                .filter(|s| s.kind == crate::mini_apps::StartKind::ListChange)
                .count(),
            2
        );
        // People can't be added by hand; back to manual, members stay.
        assert!(
            store
                .add_to_list("Members", &email("bo@x.io"), MemberSource::Hand, &hand())
                .is_err()
        );
        let manual = store.save_list_rule("Members", None).unwrap();
        assert_eq!((manual.membership, manual.members), (Membership::Manual, 1));
        assert!(
            store
                .add_to_list("Members", &email("bo@x.io"), MemberSource::Hand, &hand())
                .is_ok()
        );
    }

    #[test]
    fn deleting_the_matching_record_takes_them_off() {
        use crate::mini_apps::{FindFilter, FindOp};
        let store = Store::open_in_memory().unwrap();
        let app = annual(&store);
        store.create_list("Members", false).unwrap();
        store
            .save_list_rule(
                "Members",
                Some(ListRule {
                    app_id: app.id.clone(),
                    filters: vec![FindFilter {
                        field: "member".into(),
                        op: FindOp::Equals,
                        value: "Yes".into(),
                    }],
                    ..Default::default()
                }),
            )
            .unwrap();
        let r = answer(&store, &app, "cy@x.io", "Yes");
        assert_eq!(store.get_list("Members").unwrap().members, 1);
        store.delete_record(&r.id).unwrap();
        assert_eq!(store.get_list("Members").unwrap().members, 0);
        assert!(
            store
                .save_list_rule(
                    "Members",
                    Some(ListRule {
                        app_id: "gone".into(),
                        ..Default::default()
                    })
                )
                .is_err()
        );
    }
}
