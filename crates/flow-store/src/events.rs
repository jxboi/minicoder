//! Events and quotas (docs/MINI-APPS-PLAN.md, Phase 1b): things people sign
//! up for, with a quota of seats, linked to mini apps.
//!
//! An event doesn't belong to one mini app, so a web form and an email
//! intake can fill the same seats. Seats are taken only by
//! [`Store::add_record`](crate::Store::add_record), in the same transaction
//! as the record's insert, and given back when a `confirmed` record is
//! deleted. That transaction starts as `IMMEDIATE`, so two writers (the app
//! and the separate runner, say) take turns and can't both take the last
//! seat.
//!
//! Times are kept twice: as the organiser typed them (wall-clock text in
//! the event's time zone) and as UTC milliseconds, which `flow-app` works
//! out from the first with the time-zone database. The store compares only
//! the milliseconds.

use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::{Result, Store, StoreError, now_ms};

/// An event, with its seats as they stand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Event {
    pub id: String,
    pub name: String,
    pub description: String,
    pub location: String,
    /// As typed, in `time_zone`: `2027-01-12T19:00`, or `2027-01-12` for
    /// an all-day event.
    pub starts: String,
    pub ends: String,
    /// An IANA name, such as `Asia/Singapore`.
    pub time_zone: String,
    pub all_day: bool,
    /// `starts` and `ends` in UTC milliseconds. An all-day event ends at
    /// the midnight after its last day.
    #[ts(type = "number")]
    pub starts_at: i64,
    #[ts(type = "number")]
    pub ends_at: i64,
    /// Seats in all; null for no limit.
    #[ts(type = "number | null")]
    pub quota: Option<i64>,
    /// The key of a number field whose answer is the seats a record takes,
    /// such as `guests`. Null: one seat per record.
    pub seats_by: Option<String>,
    /// When registration opens and closes, as typed in `time_zone`. Null
    /// opens at once and closes when the event starts.
    pub opens: Option<String>,
    pub closes: Option<String>,
    #[ts(type = "number | null")]
    pub opens_at: Option<i64>,
    #[ts(type = "number | null")]
    pub closes_at: Option<i64>,
    /// Closed by hand: takes no more seats, whatever its dates.
    pub closed: bool,
    /// Seats `confirmed` records hold.
    #[ts(type = "number")]
    pub seats_taken: i64,
    /// What's left of the quota (never below 0); null for no limit.
    #[ts(type = "number | null")]
    pub seats_left: Option<i64>,
    /// Whether it takes registrations right now: not closed, and between
    /// opening and closing.
    pub open: bool,
    /// Records saved for it, `confirmed` or `full`.
    #[ts(type = "number")]
    pub records: i64,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    /// **When full, add to**: an ordered list sign-ups past the quota join
    /// (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4).
    pub overflow_list: Option<String>,
    /// Promotion stops at the first member who doesn't fit instead of
    /// skipping ahead.
    pub strict_order: bool,
    /// **Also offer seats on**: other events, in order, whose freed seats
    /// this event's waitlist may take when theirs has nobody who fits.
    pub carry_over: Vec<String>,
    /// Records waiting on its waitlist.
    #[ts(type = "number")]
    pub waitlisted: i64,
    /// **Reserve seats for** (Phase 5): a list whose members get
    /// `reserved_seats` of the quota until `reserve_until`.
    pub priority_list: Option<String>,
    #[ts(type = "number")]
    pub reserved_seats: i64,
    /// When the reserved seats go to everyone, as typed in `time_zone`;
    /// null: when registration closes.
    pub reserve_until: Option<String>,
    #[ts(type = "number | null")]
    pub reserve_until_at: Option<i64>,
    /// Reserved seats members hold now.
    #[ts(type = "number")]
    pub reserved_used: i64,
    /// Whether the reservation still holds seats back: set, not released,
    /// and before its time.
    pub reserving: bool,
}

impl Event {
    /// When registration closes: as set, else when the event starts.
    pub fn closes_at_or_start(&self) -> i64 {
        self.closes_at.unwrap_or(self.starts_at)
    }

    pub fn registration_open(&self, now: i64) -> bool {
        !self.closed && self.opens_at.is_none_or(|o| now >= o) && now < self.closes_at_or_start()
    }

    /// No seats left. An event whose quota was lowered below its seats
    /// taken is over quota, and full too.
    pub fn full(&self) -> bool {
        self.seats_left == Some(0)
    }
}

/// An event to save, its times already worked out in UTC (`flow-app`'s
/// `EventDraft` does that).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EventRow {
    /// **When full, add to** (Phase 4): an ordered list's id, or none.
    pub overflow_list: Option<String>,
    pub strict_order: bool,
    /// **Also offer seats on**: event ids, in order.
    pub carry_over: Vec<String>,
    /// **Reserve seats for** (Phase 5): a list's id or name, how many seats
    /// and until when.
    pub priority_list: Option<String>,
    pub reserved_seats: i64,
    pub reserve_until: Option<String>,
    pub reserve_until_at: Option<i64>,
    /// None for a new event.
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub location: String,
    pub starts: String,
    pub ends: String,
    pub time_zone: String,
    pub all_day: bool,
    pub starts_at: i64,
    pub ends_at: i64,
    pub quota: Option<i64>,
    pub seats_by: Option<String>,
    pub opens: Option<String>,
    pub closes: Option<String>,
    pub opens_at: Option<i64>,
    pub closes_at: Option<i64>,
    pub closed: bool,
}

/// Whether a record that names an event got a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RecordStatus {
    /// It took its seats.
    Confirmed,
    /// It took none, for [`FullReason`]; kept so the workflow can tell the
    /// patron.
    Full,
    /// It took none and waits on the event's overflow list for a seat
    /// (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4).
    Waitlisted,
}

impl RecordStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Full => "full",
            Self::Waitlisted => "waitlisted",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "confirmed" => Some(Self::Confirmed),
            "full" => Some(Self::Full),
            "waitlisted" => Some(Self::Waitlisted),
            _ => None,
        }
    }
}

/// Why a record is `full`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FullReason {
    /// Its seats didn't fit what's left of the quota.
    NoSeats,
    /// Registration wasn't open, or the event was closed by hand.
    Closed,
}

impl FullReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoSeats => "no_seats",
            Self::Closed => "closed",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "no_seats" => Some(Self::NoSeats),
            "closed" => Some(Self::Closed),
            _ => None,
        }
    }
}

/// How a mini app links to events, in its settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct EventLink {
    /// **Carry over without asking** (Phase 4): a waitlisted record may move
    /// to another event its event carries over to. On by default.
    #[serde(default = "yes")]
    pub carry_over: bool,
    pub mode: EventMode,
    /// For **One event**: the event every record is for.
    pub event_id: Option<String>,
    /// For **Guest picks**: the events the guest may pick from.
    pub event_ids: Vec<String>,
    /// What the page does when the event is full or closed.
    pub when_full: WhenFull,
}

fn yes() -> bool {
    true
}

impl Default for EventLink {
    fn default() -> Self {
        Self {
            carry_over: true,
            mode: EventMode::default(),
            event_id: None,
            event_ids: Vec::new(),
            when_full: WhenFull::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EventMode {
    /// A plain form, with no seats or status.
    #[default]
    None,
    /// Every record is for one event.
    One,
    /// The form's **Event** field picks one of `event_ids`.
    GuestPicks,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WhenFull {
    /// Save the record as `full` and say so after submitting.
    #[default]
    Tell,
    /// Refuse a page submission and save nothing. Records from a workflow
    /// are still saved as `full`, so it can tell the patron.
    Refuse,
}

impl crate::choice::Choice for EventMode {
    const ALL: &'static [Self] = &[Self::None, Self::One, Self::GuestPicks];
    fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::One => "One event",
            Self::GuestPicks => "Guest picks",
        }
    }
}

impl crate::choice::Choice for WhenFull {
    const ALL: &'static [Self] = &[Self::Tell, Self::Refuse];
    fn label(self) -> &'static str {
        match self {
            Self::Tell => "Tell them",
            Self::Refuse => "Refuse",
        }
    }
}

/// The type of a mini app field that picks an event.
pub const EVENT_FIELD_TYPE: &str = "event";

/// The key and label of the first **Event** field in a revision's fields.
pub fn event_field(fields: &Value) -> Option<(String, String)> {
    fields.as_array()?.iter().find_map(|f| {
        (f["type"].as_str() == Some(EVENT_FIELD_TYPE)).then(|| {
            let s = |k: &str| f[k].as_str().unwrap_or("").trim().to_string();
            let label = s("label");
            let name = match s("name") {
                n if n.is_empty() => label.to_lowercase().replace(' ', "_"),
                n => n,
            };
            let label = if label.is_empty() {
                name.clone()
            } else {
                label
            };
            (name, label)
        })
    })
}

/// The seats a record takes: the number in its `seats_by` answer (at least
/// one, rounded up), else one.
pub fn seats_for(seats_by: Option<&str>, values: &Map<String, Value>) -> i64 {
    let given = seats_by
        .and_then(|k| values.get(k))
        .and_then(|v| match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        })
        .filter(|n: &f64| n.is_finite());
    given.map_or(1, |n| (n.ceil() as i64).max(1))
}

/// Finds the event a guest's answer names among `allowed`: by id, else by
/// exact name with case ignored. An unknown or ambiguous name is refused
/// in words for the guest, never guessed.
pub fn match_event<'a>(
    answer: &str,
    allowed: &'a [Event],
) -> std::result::Result<&'a Event, String> {
    let answer = answer.trim();
    if let Some(e) = allowed.iter().find(|e| e.id == answer) {
        return Ok(e);
    }
    let named: Vec<&Event> = allowed
        .iter()
        .filter(|e| e.name.trim().to_lowercase() == answer.to_lowercase())
        .collect();
    match named.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("No open event called “{answer}”")),
        _ => Err(format!(
            "{} events are called “{answer}”; pick one by its id",
            named.len()
        )),
    }
}

/// What linking a record to an event decided, before it's written.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Seating {
    pub event_id: String,
    pub status: RecordStatus,
    pub reason: Option<FullReason>,
    pub seats: i64,
    /// How many of `seats` are reserved ones (Phase 5).
    pub reserved: i64,
}

/// Decides a record's status for `event` and, when it's `confirmed`, takes
/// its seats. Runs inside the record's insert transaction. A member of the
/// event's priority list (`priority`) takes reserved seats first; anyone
/// else only the unreserved ones while the reservation holds (Phase 5).
pub(crate) fn take_seats(
    tx: &Transaction,
    event: &Event,
    seats: i64,
    now: i64,
    priority: bool,
) -> Result<Seating> {
    let fit = fits(event, seats, priority);
    let (status, reason) = if !event.registration_open(now) {
        (RecordStatus::Full, Some(FullReason::Closed))
    } else if fit.is_none() {
        (RecordStatus::Full, Some(FullReason::NoSeats))
    } else {
        (RecordStatus::Confirmed, None)
    };
    if status == RecordStatus::Confirmed {
        tx.execute(
            "UPDATE events SET seats_taken = seats_taken + ?2 WHERE id = ?1",
            params![event.id, seats],
        )?;
    }
    Ok(Seating {
        event_id: event.id.clone(),
        status,
        reason,
        seats: if status == RecordStatus::Confirmed {
            seats
        } else {
            0
        },
        reserved: if status == RecordStatus::Confirmed {
            fit.unwrap_or(0)
        } else {
            0
        },
    })
}

/// Whether `seats` fit `event` now, and how many of them would be
/// reserved ones: a priority member's come out of the reserved seats
/// first; while the reservation holds, anyone else sees only the rest.
pub(crate) fn fits(event: &Event, seats: i64, priority: bool) -> Option<i64> {
    let Some(quota) = event.quota else {
        return Some(0);
    };
    if !event.reserving {
        return (event.seats_taken + seats <= quota).then_some(0);
    }
    let reserved_left = (event.reserved_seats - event.reserved_used).max(0);
    let general_taken = event.seats_taken - event.reserved_used;
    let general_left = (quota - event.reserved_seats - general_taken).max(0);
    if priority {
        let from_reserved = seats.min(reserved_left);
        (seats - from_reserved <= general_left).then_some(from_reserved)
    } else {
        (seats <= general_left).then_some(0)
    }
}

/// Gives back the seats a deleted record held.
pub(crate) fn give_back(tx: &Transaction, event_id: &str, seats: i64) -> Result<()> {
    tx.execute(
        "UPDATE events SET seats_taken = MAX(0, seats_taken - ?2) WHERE id = ?1",
        params![event_id, seats],
    )?;
    Ok(())
}

const EVENT_COLUMNS: &str = "e.id, e.name, e.description, e.location, e.starts, e.ends,
    e.time_zone, e.all_day, e.starts_at, e.ends_at, e.quota, e.seats_by, e.opens, e.closes,
    e.opens_at, e.closes_at, e.closed, e.seats_taken, e.created_at, e.updated_at,
    (SELECT COUNT(*) FROM mini_app_records WHERE event_id = e.id),
    e.overflow_list, e.strict_order, e.carry_over,
    (SELECT COUNT(*) FROM mini_app_records WHERE event_id = e.id AND status = 'waitlisted'),
    e.priority_list, e.reserved_seats, e.reserve_until, e.reserve_until_at, e.reserved_released,
    (SELECT COALESCE(SUM(reserved_seats), 0) FROM mini_app_records
       WHERE event_id = e.id AND status = 'confirmed')";

fn event_row(r: &rusqlite::Row, now: i64) -> rusqlite::Result<Event> {
    let mut e = Event {
        id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        location: r.get(3)?,
        starts: r.get(4)?,
        ends: r.get(5)?,
        time_zone: r.get(6)?,
        all_day: r.get(7)?,
        starts_at: r.get(8)?,
        ends_at: r.get(9)?,
        quota: r.get(10)?,
        seats_by: r.get(11)?,
        opens: r.get(12)?,
        closes: r.get(13)?,
        opens_at: r.get(14)?,
        closes_at: r.get(15)?,
        closed: r.get(16)?,
        seats_taken: r.get(17)?,
        created_at: r.get(18)?,
        updated_at: r.get(19)?,
        records: r.get(20)?,
        seats_left: None,
        open: false,
        overflow_list: r.get(21)?,
        strict_order: r.get(22)?,
        carry_over: r
            .get::<_, Option<String>>(23)?
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default(),
        waitlisted: r.get(24)?,
        priority_list: r.get(25)?,
        reserved_seats: r.get(26)?,
        reserve_until: r.get(27)?,
        reserve_until_at: r.get(28)?,
        reserving: false,
        reserved_used: r.get(30)?,
    };
    let released: bool = r.get(29)?;
    e.reserving = e.priority_list.is_some()
        && e.reserved_seats > 0
        && !released
        && now < e.reserve_until_at.unwrap_or_else(|| e.closes_at_or_start());
    e.seats_left = e.quota.map(|q| (q - e.seats_taken).max(0));
    e.open = e.registration_open(now);
    Ok(e)
}

pub(crate) fn event_in(tx: &rusqlite::Connection, id: &str, now: i64) -> Result<Option<Event>> {
    Ok(tx
        .query_row(
            &format!("SELECT {EVENT_COLUMNS} FROM events e WHERE e.id = ?1"),
            [id],
            |r| event_row(r, now),
        )
        .optional()?)
}

fn event_not_found(id: &str) -> StoreError {
    StoreError::Invalid(format!("event `{id}` not found"))
}

impl Store {
    /// Every event, soonest first.
    pub fn events(&self) -> Result<Vec<Event>> {
        let now = now_ms();
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events e ORDER BY e.starts_at, e.name"
        ))?;
        let rows = stmt.query_map([], |r| event_row(r, now))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn event(&self, id: &str) -> Result<Event> {
        let tx = self.conn.unchecked_transaction()?;
        event_in(&tx, id, now_ms())?.ok_or_else(|| event_not_found(id))
    }

    /// Creates (no id) or saves an event. Its seats taken stay as they
    /// are: lowering the quota below them is allowed, and the event then
    /// takes no more.
    pub fn save_event(&self, e: &EventRow) -> Result<Event> {
        let name = match e.name.trim() {
            "" => return Err(StoreError::Invalid("Give the event a name".into())),
            n => n.to_string(),
        };
        if e.ends_at <= e.starts_at {
            return Err(StoreError::Invalid("Ends must be after Starts".into()));
        }
        if e.quota.is_some_and(|q| q < 0) {
            return Err(StoreError::Invalid("A quota can't be below 0".into()));
        }
        if let (Some(o), Some(c)) = (e.opens_at, e.closes_at)
            && c <= o
        {
            return Err(StoreError::Invalid(
                "Registration must close after it opens".into(),
            ));
        }
        let seats_by = e
            .seats_by
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let now = now_ms();
        let transaction = self.begin_if_needed()?;
        let tx = &self.conn;
        let overflow = crate::waitlist::check_settings(tx, e)?;
        let priority = crate::waitlist::check_priority(tx, e)?;
        let carry = serde_json::to_string(&e.carry_over)?;
        let id = match &e.id {
            Some(id) => {
                let changed = tx.execute(
                    "UPDATE events SET name = ?2, description = ?3, location = ?4, starts = ?5,
                       ends = ?6, time_zone = ?7, all_day = ?8, starts_at = ?9, ends_at = ?10,
                       quota = ?11, seats_by = ?12, opens = ?13, closes = ?14, opens_at = ?15,
                       closes_at = ?16, closed = ?17, updated_at = ?18, overflow_list = ?19,
                       strict_order = ?20, carry_over = ?21, priority_list = ?22,
                       reserved_seats = ?23, reserve_until = ?24, reserve_until_at = ?25,
                       reserved_released = CASE WHEN ?25 IS NOT reserve_until_at
                         OR ?22 IS NOT priority_list THEN 0 ELSE reserved_released END
                     WHERE id = ?1",
                    params![
                        id,
                        name,
                        e.description.trim(),
                        e.location.trim(),
                        e.starts,
                        e.ends,
                        e.time_zone,
                        e.all_day,
                        e.starts_at,
                        e.ends_at,
                        e.quota,
                        seats_by,
                        e.opens,
                        e.closes,
                        e.opens_at,
                        e.closes_at,
                        e.closed,
                        now,
                        overflow,
                        e.strict_order,
                        carry,
                        priority,
                        e.reserved_seats.max(0),
                        e.reserve_until,
                        e.reserve_until_at
                    ],
                )?;
                if changed == 0 {
                    return Err(event_not_found(id));
                }
                id.clone()
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO events (id, name, description, location, starts, ends, time_zone,
                       all_day, starts_at, ends_at, quota, seats_by, opens, closes, opens_at,
                       closes_at, closed, seats_taken, created_at, updated_at, overflow_list,
                       strict_order, carry_over, priority_list, reserved_seats, reserve_until,
                       reserve_until_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                       ?16, ?17, 0, ?18, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)",
                    params![
                        id,
                        name,
                        e.description.trim(),
                        e.location.trim(),
                        e.starts,
                        e.ends,
                        e.time_zone,
                        e.all_day,
                        e.starts_at,
                        e.ends_at,
                        e.quota,
                        seats_by,
                        e.opens,
                        e.closes,
                        e.opens_at,
                        e.closes_at,
                        e.closed,
                        now,
                        overflow,
                        e.strict_order,
                        carry,
                        priority,
                        e.reserved_seats.max(0),
                        e.reserve_until,
                        e.reserve_until_at
                    ],
                )?;
                id
            }
        };
        // A raised quota or a reopened event frees seats: the waitlist moves up.
        crate::waitlist::promote(tx, &id, now)?;
        let saved = event_in(tx, &id, now)?.ok_or_else(|| event_not_found(&id))?;
        if let Some(tx) = transaction {
            tx.commit()?;
        }
        Ok(saved)
    }

    /// Closes an event by hand, or opens it again.
    pub fn set_event_closed(&self, id: &str, closed: bool) -> Result<Event> {
        let tx = Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let now = now_ms();
        let changed = tx.execute(
            "UPDATE events SET closed = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, closed, now],
        )?;
        if changed == 0 {
            return Err(event_not_found(id));
        }
        if !closed {
            crate::waitlist::promote(&tx, id, now)?;
        }
        tx.commit()?;
        self.event(id)
    }

    /// Deletes an event that has no records and that no mini app links.
    /// One with records can only be closed.
    pub fn delete_event(&self, id: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let event = event_in(&tx, id, now_ms())?.ok_or_else(|| event_not_found(id))?;
        if event.records > 0 {
            return Err(StoreError::Invalid(format!(
                "“{}” has {} {}, so it can't be deleted. Close it instead.",
                event.name,
                event.records,
                if event.records == 1 {
                    "record"
                } else {
                    "records"
                }
            )));
        }
        let linked: Option<String> = tx
            .query_row(
                "SELECT a.name FROM mini_apps a
                 JOIN mini_app_revisions r ON r.app_id = a.id AND r.revision = a.revision
                 WHERE instr(r.settings, ?1) > 0 LIMIT 1",
                [format!("\"{id}\"")],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(app) = linked {
            return Err(StoreError::Invalid(format!(
                "“{app}” links “{}”. Unlink it in the mini app's Settings first.",
                event.name
            )));
        }
        tx.execute("DELETE FROM events WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }
}

/// Events, and the seats and reason a record holds (docs/MINI-APPS-PLAN.md,
/// Phase 1b). `seats_taken` is kept in step with `confirmed` records'
/// `seats` in the same transaction as each insert or delete.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE events (
        id           TEXT PRIMARY KEY,
        name         TEXT NOT NULL,
        description  TEXT NOT NULL DEFAULT '',
        location     TEXT NOT NULL DEFAULT '',
        starts       TEXT NOT NULL,
        ends         TEXT NOT NULL,
        time_zone    TEXT NOT NULL,
        all_day      INTEGER NOT NULL DEFAULT 0,
        starts_at    INTEGER NOT NULL,
        ends_at      INTEGER NOT NULL,
        quota        INTEGER,
        seats_by     TEXT,
        opens        TEXT,
        closes       TEXT,
        opens_at     INTEGER,
        closes_at    INTEGER,
        closed       INTEGER NOT NULL DEFAULT 0,
        seats_taken  INTEGER NOT NULL DEFAULT 0,
        created_at   INTEGER NOT NULL,
        updated_at   INTEGER NOT NULL
    );
    ALTER TABLE mini_app_records ADD COLUMN reason TEXT;
    ALTER TABLE mini_app_records ADD COLUMN seats INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX mini_app_records_by_event ON mini_app_records (event_id);";

/// Waitlists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4): an event's overflow
/// list, strict order and the events it carries its waitlist over to.
pub(crate) const MIGRATION_WAITLIST: &str = "
    ALTER TABLE events ADD COLUMN overflow_list TEXT;
    ALTER TABLE events ADD COLUMN strict_order INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE events ADD COLUMN carry_over TEXT NOT NULL DEFAULT '[]';
    CREATE INDEX list_members_by_record ON list_members (record_id);";

/// Reserved seats (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 5): a priority list,
/// how many seats it holds back, until when, and whether they've been
/// released; and how many of a record's seats are reserved ones.
pub(crate) const MIGRATION_PRIORITY: &str = "
    ALTER TABLE events ADD COLUMN priority_list TEXT;
    ALTER TABLE events ADD COLUMN reserved_seats INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE events ADD COLUMN reserve_until TEXT;
    ALTER TABLE events ADD COLUMN reserve_until_at INTEGER;
    ALTER TABLE events ADD COLUMN reserved_released INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE mini_app_records ADD COLUMN reserved_seats INTEGER NOT NULL DEFAULT 0;";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mini_apps::{MiniApp, MiniAppRecord, MiniAppSettings, NewRecord, RecordSource};
    use serde_json::json;

    const HOUR: i64 = 3_600_000;

    fn fields() -> Value {
        json!([
            { "label": "Name", "name": "name", "type": "text", "required": true },
            { "label": "Guests", "name": "guests", "type": "number" },
            { "label": "Event", "name": "event", "type": "event", "required": true }
        ])
    }

    /// The Form trigger's check, reduced: keeps the fields' keys, `guests`
    /// as a number, and refuses an empty required answer.
    fn check(
        fields: &Value,
        values: &Map<String, Value>,
    ) -> std::result::Result<Map<String, Value>, String> {
        let mut out = Map::new();
        for f in fields.as_array().unwrap() {
            let key = f["name"].as_str().unwrap();
            let v = values.get(key).cloned().unwrap_or(json!(""));
            if f["required"] == json!(true) && v == json!("") {
                return Err(format!("{}: Required", f["label"].as_str().unwrap()));
            }
            out.insert(key.into(), v);
        }
        Ok(out)
    }

    fn event(store: &Store, name: &str, quota: Option<i64>, seats_by: Option<&str>) -> Event {
        let now = now_ms();
        store
            .save_event(&EventRow {
                name: name.into(),
                starts: "2099-01-12T19:00".into(),
                ends: "2099-01-12T23:00".into(),
                time_zone: "UTC".into(),
                starts_at: now + 1_000 * HOUR,
                ends_at: now + 1_004 * HOUR,
                quota,
                seats_by: seats_by.map(str::to_string),
                ..Default::default()
            })
            .unwrap()
    }

    fn app(store: &Store, link: EventLink) -> MiniApp {
        store
            .create_mini_app(
                "Gala RSVP",
                "",
                &fields(),
                &MiniAppSettings {
                    event: link,
                    ..Default::default()
                },
            )
            .unwrap()
    }

    fn picks(ids: &[&Event]) -> EventLink {
        EventLink {
            mode: EventMode::GuestPicks,
            event_ids: ids.iter().map(|e| e.id.clone()).collect(),
            ..Default::default()
        }
    }

    fn rsvp(
        store: &Store,
        app: &MiniApp,
        source: RecordSource,
        guests: i64,
        event: &str,
    ) -> Result<MiniAppRecord> {
        store.add_record(
            NewRecord {
                app_id: &app.id,
                revision: app.revision,
                values: json!({ "name": "Ada", "guests": guests, "event": event })
                    .as_object()
                    .unwrap(),
                source,
                source_run: None,
                source_workflow: None,
            },
            &check,
        )
    }

    fn page(store: &Store, app: &MiniApp, guests: i64, event: &str) -> MiniAppRecord {
        rsvp(store, app, RecordSource::Page, guests, event).unwrap()
    }

    #[test]
    fn seats_are_counted_by_guests_until_the_quota_is_full() {
        let store = Store::open_in_memory().unwrap();
        let gala = event(&store, "Gala Night", Some(3), Some("guests"));
        let workshop = event(&store, "Workshop", None, None);
        let app = app(&store, picks(&[&gala, &workshop]));

        let two = page(&store, &app, 2, "Gala Night");
        assert_eq!(
            (two.status, two.reason, two.seats, two.event_id.as_deref()),
            (
                Some(RecordStatus::Confirmed),
                None,
                2,
                Some(gala.id.as_str())
            )
        );
        assert_eq!(two.values["event"], "Gala Night", "kept by name");
        let one = page(&store, &app, 1, &gala.id);
        assert_eq!((one.status, one.seats), (Some(RecordStatus::Confirmed), 1));
        let gala_now = store.event(&gala.id).unwrap();
        assert_eq!((gala_now.seats_taken, gala_now.seats_left), (3, Some(0)));
        assert!(gala_now.full() && gala_now.open);

        // The next is kept as full and takes nothing.
        let late = page(&store, &app, 1, "gala night");
        assert_eq!(
            (late.status, late.reason, late.seats),
            (Some(RecordStatus::Full), Some(FullReason::NoSeats), 0)
        );
        assert_eq!(store.event(&gala.id).unwrap().seats_taken, 3);
        assert_eq!(store.event(&gala.id).unwrap().records, 3);

        // A record that doesn't fit what's left is full, though one seat is.
        store.delete_record(&one.id).unwrap();
        let three = page(&store, &app, 3, "Gala Night");
        assert_eq!(three.reason, Some(FullReason::NoSeats));
        // Deleting a full record gives nothing back; a confirmed one does.
        store.delete_record(&late.id).unwrap();
        assert_eq!(store.event(&gala.id).unwrap().seats_taken, 2);
        store.delete_record(&two.id).unwrap();
        assert_eq!(store.event(&gala.id).unwrap().seats_taken, 0);

        // No limit, and one seat per record.
        for _ in 0..5 {
            assert_eq!(
                page(&store, &app, 4, "Workshop").status,
                Some(RecordStatus::Confirmed)
            );
        }
        let w = store.event(&workshop.id).unwrap();
        assert_eq!((w.seats_taken, w.seats_left), (5, None));
    }

    #[test]
    fn closed_events_and_closed_registration_keep_records_as_full() {
        let store = Store::open_in_memory().unwrap();
        let gala = event(&store, "Gala Night", Some(10), None);
        let workshop = event(&store, "Workshop", None, None);
        let app = app(&store, picks(&[&gala, &workshop]));

        store.set_event_closed(&workshop.id, true).unwrap();
        let r = page(&store, &app, 1, "Workshop");
        assert_eq!(
            (r.status, r.reason, r.seats),
            (Some(RecordStatus::Full), Some(FullReason::Closed), 0)
        );

        // Registration that closed an hour ago.
        let mut row = row_of(&store.event(&gala.id).unwrap());
        row.closes_at = Some(now_ms() - HOUR);
        row.opens_at = Some(now_ms() - 2 * HOUR);
        let gala = store.save_event(&row).unwrap();
        assert!(!gala.open);
        assert_eq!(
            page(&store, &app, 1, "Gala Night").reason,
            Some(FullReason::Closed)
        );
        // Not open yet is closed too.
        row.opens_at = Some(now_ms() + HOUR);
        row.closes_at = None;
        store.save_event(&row).unwrap();
        assert_eq!(
            page(&store, &app, 1, "Gala Night").reason,
            Some(FullReason::Closed)
        );
        assert_eq!(store.event(&gala.id).unwrap().seats_taken, 0);

        // Lowering the quota below the seats taken: over quota, no more.
        row.opens_at = None;
        let gala = store.save_event(&row).unwrap();
        assert!(gala.open);
        page(&store, &app, 1, "Gala Night");
        page(&store, &app, 1, "Gala Night");
        row.quota = Some(1);
        let gala = store.save_event(&row).unwrap();
        assert_eq!((gala.seats_taken, gala.seats_left), (2, Some(0)));
        assert_eq!(
            page(&store, &app, 1, "Gala Night").reason,
            Some(FullReason::NoSeats)
        );
    }

    fn row_of(e: &Event) -> EventRow {
        EventRow {
            priority_list: e.priority_list.clone(),
            reserved_seats: e.reserved_seats,
            reserve_until: e.reserve_until.clone(),
            reserve_until_at: e.reserve_until_at,
            overflow_list: e.overflow_list.clone(),
            strict_order: e.strict_order,
            carry_over: e.carry_over.clone(),
            id: Some(e.id.clone()),
            name: e.name.clone(),
            description: e.description.clone(),
            location: e.location.clone(),
            starts: e.starts.clone(),
            ends: e.ends.clone(),
            time_zone: e.time_zone.clone(),
            all_day: e.all_day,
            starts_at: e.starts_at,
            ends_at: e.ends_at,
            quota: e.quota,
            seats_by: e.seats_by.clone(),
            opens: e.opens.clone(),
            closes: e.closes.clone(),
            opens_at: e.opens_at,
            closes_at: e.closes_at,
            closed: e.closed,
        }
    }

    #[test]
    fn guests_pick_by_id_or_exact_name_among_the_ticked_events() {
        let store = Store::open_in_memory().unwrap();
        let gala = event(&store, "Gala Night", None, None);
        let gala2 = event(&store, "Gala Lunch", None, None);
        let unticked = event(&store, "Picnic", None, None);
        let app = app(&store, picks(&[&gala, &gala2]));

        assert_eq!(
            page(&store, &app, 1, "  GALA night ").event_id,
            Some(gala.id.clone())
        );
        let err = |answer: &str| {
            rsvp(&store, &app, RecordSource::Workflow, 1, answer)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(err("Gala"), "Event: No open event called “Gala”");
        assert_eq!(err("Picnic"), "Event: No open event called “Picnic”");
        assert_eq!(
            err(&unticked.id),
            format!("Event: No open event called “{}”", unticked.id)
        );
        assert_eq!(err(""), "Event: Required");

        // Two ticked events with one name: refused, not guessed.
        let twin = event(&store, "gala night", None, None);
        let app = store
            .save_mini_app(
                &app.id,
                &app.name,
                &app.slug,
                &fields(),
                &MiniAppSettings {
                    event: picks(&[&gala, &twin]),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            rsvp(&store, &app, RecordSource::Workflow, 1, "Gala Night")
                .unwrap_err()
                .to_string(),
            "Event: 2 events are called “Gala Night”; pick one by its id"
        );
        assert_eq!(page(&store, &app, 1, &twin.id).event_id, Some(twin.id));
    }

    #[test]
    fn one_event_mode_and_refusing_full_page_submissions() {
        let store = Store::open_in_memory().unwrap();
        let gala = event(&store, "Gala Night", Some(1), None);
        let app = store
            .create_mini_app(
                "Gala RSVP",
                "",
                &json!([fields()[0], fields()[1]]),
                &MiniAppSettings {
                    event: EventLink {
                        mode: EventMode::One,
                        event_id: Some(gala.id.clone()),
                        when_full: WhenFull::Refuse,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .unwrap();
        // No Event field needed: every record is for the one event.
        let first = page(&store, &app, 1, "");
        assert_eq!(first.event_id.as_deref(), Some(gala.id.as_str()));
        assert_eq!(first.status, Some(RecordStatus::Confirmed));
        // The page is refused and saves nothing; a workflow's is kept.
        assert_eq!(
            rsvp(&store, &app, RecordSource::Page, 1, "")
                .unwrap_err()
                .to_string(),
            "Sorry, Gala Night is full"
        );
        assert_eq!(store.mini_app(&app.id).unwrap().records, 1);
        let wf = rsvp(&store, &app, RecordSource::Workflow, 1, "").unwrap();
        assert_eq!(wf.status, Some(RecordStatus::Full));

        // Deleting the app gives its seats back.
        let confirmed = store.mini_app_delete_state(&app.id).unwrap();
        store.delete_mini_app(&app.id, confirmed).unwrap();
        assert_eq!(store.event(&gala.id).unwrap().seats_taken, 0);
    }

    #[test]
    fn events_with_records_or_links_cant_be_deleted() {
        let store = Store::open_in_memory().unwrap();
        let gala = event(&store, "Gala Night", None, None);
        let spare = event(&store, "Spare", None, None);
        let app = app(&store, picks(&[&gala]));
        let r = page(&store, &app, 1, "Gala Night");
        let err = store.delete_event(&gala.id).unwrap_err().to_string();
        assert!(
            err.contains("has 1 record") && err.contains("Close it"),
            "{err}"
        );
        store.delete_record(&r.id).unwrap();
        let err = store.delete_event(&gala.id).unwrap_err().to_string();
        assert!(err.contains("“Gala RSVP” links"), "{err}");
        store.delete_event(&spare.id).unwrap();
        assert_eq!(store.events().unwrap().len(), 1);

        let bad = |f: &dyn Fn(&mut EventRow)| {
            let mut row = row_of(&gala);
            f(&mut row);
            store.save_event(&row).unwrap_err().to_string()
        };
        assert_eq!(
            bad(&|r| r.ends_at = r.starts_at),
            "Ends must be after Starts"
        );
        assert_eq!(bad(&|r| r.name = " ".into()), "Give the event a name");
        assert_eq!(bad(&|r| r.quota = Some(-1)), "A quota can't be below 0");
    }

    #[test]
    fn seats_come_from_the_number_answer() {
        let v = |x: Value| x.as_object().unwrap().clone();
        assert_eq!(seats_for(Some("guests"), &v(json!({ "guests": 3 }))), 3);
        assert_eq!(seats_for(Some("guests"), &v(json!({ "guests": 2.5 }))), 3);
        assert_eq!(seats_for(Some("guests"), &v(json!({ "guests": 0 }))), 1);
        assert_eq!(seats_for(Some("guests"), &v(json!({ "guests": null }))), 1);
        assert_eq!(seats_for(Some("guests"), &v(json!({ "guests": "4" }))), 4);
        assert_eq!(seats_for(None, &v(json!({ "guests": 4 }))), 1);
    }

    /// Two connections to one file (the app and the runner) submit for the
    /// last seat at the same moment, many times over: each time exactly one
    /// is confirmed and the quota is never passed.
    #[test]
    fn two_writers_cant_both_take_the_last_seat() {
        let dir = std::env::temp_dir().join(format!("minicoder-seats-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("minicoder.db");
        let store = Store::open(&path).unwrap();
        let gala = event(&store, "Gala Night", Some(1), Some("guests"));
        let app = app(&store, picks(&[&gala]));
        let first = page(&store, &app, 1, "Gala Night");

        for round in 0..20 {
            // Delete one to free the last seat, then race for it.
            let holder = if round == 0 {
                first.id.clone()
            } else {
                store
                    .conn
                    .query_row(
                        "SELECT id FROM mini_app_records WHERE status = 'confirmed'",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .unwrap()
            };
            store.delete_record(&holder).unwrap();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let racers: Vec<_> = (0..2)
                .map(|_| {
                    let (path, app, barrier) = (path.clone(), app.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let mine = Store::open(&path).unwrap();
                        barrier.wait();
                        rsvp(&mine, &app, RecordSource::Page, 1, "Gala Night").unwrap()
                    })
                })
                .collect();
            let mut got: Vec<_> = racers
                .into_iter()
                .map(|t| t.join().unwrap().status.unwrap())
                .collect();
            got.sort_by_key(|s| s.as_str());
            assert_eq!(
                got,
                [RecordStatus::Confirmed, RecordStatus::Full],
                "round {round}"
            );
            let e = store.event(&gala.id).unwrap();
            assert_eq!((e.seats_taken, e.seats_left), (1, Some(0)), "round {round}");
        }
        let confirmed: i64 = store
            .conn
            .query_row(
                "SELECT COALESCE(SUM(seats), 0) FROM mini_app_records WHERE status = 'confirmed'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(confirmed, 1);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Eight writers, each with its own connection to one database file
    /// (as the app, the runner and the server each hold theirs), submit at
    /// once behind a barrier against a quota of 5 counted by guests (1 or
    /// 2 each, so 12 asked). Half are page submissions and half come from
    /// a workflow. Repeated for Tell and Refuse, 10 rounds each.
    ///
    /// SQLITE_BUSY: `Store::open` sets a 5 s busy timeout, and `add_record`
    /// begins `IMMEDIATE`, so each writer takes the write lock before it
    /// reads the seats and the others wait in SQLite's busy handler rather
    /// than failing. The test doesn't retry: any error other than a Refuse
    /// mode "Sorry, … is full" fails it, so a BUSY surfacing would too.
    #[test]
    fn many_writers_at_once_never_overbook_a_small_quota() {
        const QUOTA: i64 = 5;
        const WRITERS: usize = 8;
        for when_full in [WhenFull::Tell, WhenFull::Refuse] {
            let dir =
                std::env::temp_dir().join(format!("minicoder-quota-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("minicoder.db");
            let store = Store::open(&path).unwrap();
            for round in 0..10 {
                let gala = event(
                    &store,
                    &format!("Gala {round}"),
                    Some(QUOTA),
                    Some("guests"),
                );
                let app = app(
                    &store,
                    EventLink {
                        when_full,
                        ..picks(&[&gala])
                    },
                );
                let barrier = std::sync::Arc::new(std::sync::Barrier::new(WRITERS));
                let writers: Vec<_> = (0..WRITERS)
                    .map(|i| {
                        let (path, app, barrier, name) = (
                            path.clone(),
                            app.clone(),
                            barrier.clone(),
                            gala.name.clone(),
                        );
                        std::thread::spawn(move || {
                            let mine = Store::open(&path).unwrap();
                            let source = if i % 2 == 0 {
                                RecordSource::Page
                            } else {
                                RecordSource::Workflow
                            };
                            let guests = 1 + (i as i64 % 3).min(1);
                            barrier.wait();
                            (source, guests, rsvp(&mine, &app, source, guests, &name))
                        })
                    })
                    .collect();

                let (mut confirmed_seats, mut confirmed, mut full, mut refused) = (0, 0, 0, 0);
                for w in writers {
                    let (source, guests, got) = w.join().unwrap();
                    match got {
                        Ok(r) => match r.status {
                            Some(RecordStatus::Confirmed) => {
                                assert_eq!(r.seats, guests);
                                confirmed_seats += r.seats;
                                confirmed += 1;
                            }
                            Some(RecordStatus::Full) => {
                                assert_eq!(r.reason, Some(FullReason::NoSeats));
                                // Refuse keeps only a workflow's full record.
                                if when_full == WhenFull::Refuse {
                                    assert_eq!(source, RecordSource::Workflow);
                                }
                                full += 1;
                            }
                            Some(RecordStatus::Waitlisted) => unreachable!("no waitlist here"),
                            None => panic!("round {round}: a record without a status"),
                        },
                        Err(e) => {
                            assert_eq!(when_full, WhenFull::Refuse, "round {round}: {e}");
                            assert_eq!(source, RecordSource::Page, "round {round}");
                            assert_eq!(e.to_string(), format!("Sorry, {} is full", gala.name));
                            refused += 1;
                        }
                    }
                }
                assert_eq!(confirmed + full + refused, WRITERS, "round {round}");
                assert!(
                    confirmed_seats <= QUOTA,
                    "round {round}: {confirmed_seats} seats"
                );
                // 12 seats asked of 5: someone always misses out, and the
                // quota is never left with room a 1-seat ask would fit.
                assert!(
                    full + refused > 0 && confirmed_seats >= QUOTA - 1,
                    "round {round}"
                );
                let e = store.event(&gala.id).unwrap();
                assert_eq!(e.seats_taken, confirmed_seats, "round {round}");
                assert!(e.seats_taken <= QUOTA, "round {round}");
                let saved: i64 = store
                    .conn
                    .query_row(
                        "SELECT COALESCE(SUM(seats), 0) FROM mini_app_records
                         WHERE event_id = ?1 AND status = 'confirmed'",
                        [&gala.id],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(saved, confirmed_seats, "round {round}");
            }
            drop(store);
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
