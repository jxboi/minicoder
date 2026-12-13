//! Waitlists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4): an event's
//! **overflow** use of an ordered list.
//!
//! A sign-up that doesn't fit the seats left is saved `waitlisted`, takes
//! no seats and joins the event's overflow list with its record. Anything
//! that frees seats (deleting a confirmed record, raising the quota,
//! reopening the event, Phase 5's released reserved seats) promotes in the
//! same transaction: it walks the list in order and confirms the first
//! member whose seats fit, then repeats until nothing more fits. With
//! **Strict order** it stops at the first member who doesn't fit.
//!
//! **Carry over**: when the event's own waitlist has nobody who fits, the
//! waitlists of events that carry over to it are tried, soonest event
//! first. A carried-over record moves to the event with the seat and keeps
//! its confirmation number. Its form must allow it (**Carry over without
//! asking**), and a **Guest picks** form must offer that event.
//!
//! Each promotion is a `promoted` change on the list, so **List changed**
//! fires once for it, written in the same transaction.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};

use crate::events::{self, Event, EventRow, event_in};
use crate::lists::{self, ChangeContext, MemberSource, MemberState};
use crate::mini_apps::MiniAppSettings;
use crate::{Result, Store, StoreError, now_ms};

/// Checks an event's waitlist settings before they're saved; answers its
/// overflow list's id.
pub(crate) fn check_settings(conn: &Connection, e: &EventRow) -> Result<Option<String>> {
    let overflow = match e
        .overflow_list
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        None => None,
        Some(l) => {
            let list = lists::list_in(conn, l).map_err(|_| {
                StoreError::Invalid(format!("When full, add to: there's no list “{l}”"))
            })?;
            if !list.ordered {
                return Err(StoreError::Invalid(format!(
                    "When full, add to: “{}” isn't ordered; a waitlist needs positions",
                    list.name
                )));
            }
            Some(list.id)
        }
    };
    for id in &e.carry_over {
        if e.id.as_deref() == Some(id.as_str()) {
            return Err(StoreError::Invalid(
                "Also offer seats on: an event can't carry over to itself".into(),
            ));
        }
        let exists: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(StoreError::Invalid(format!(
                "Also offer seats on: event `{id}` is gone"
            )));
        }
    }
    Ok(overflow)
}

/// Checks an event's **Reserve seats for** before it's saved; answers the
/// priority list's id (Phase 5).
pub(crate) fn check_priority(conn: &Connection, e: &EventRow) -> Result<Option<String>> {
    let Some(l) = e
        .priority_list
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    else {
        return Ok(None);
    };
    let list = lists::list_in(conn, l)
        .map_err(|_| StoreError::Invalid(format!("Reserve seats for: there's no list “{l}”")))?;
    if e.reserved_seats < 1 {
        return Err(StoreError::Invalid(
            "Reserve seats for: reserve at least one seat".into(),
        ));
    }
    match e.quota {
        None => {
            return Err(StoreError::Invalid(
                "Reserve seats for: an event with no limit has no seats to hold back".into(),
            ));
        }
        Some(q) if e.reserved_seats > q => {
            return Err(StoreError::Invalid(format!(
                "Reserve seats for: {} reserved is more than the {q} seats",
                e.reserved_seats
            )));
        }
        _ => {}
    }
    Ok(Some(list.id))
}

/// Whether `person` is an active member of the event's priority list.
pub(crate) fn is_priority(conn: &Connection, event: &Event, person: &str) -> Result<bool> {
    let Some(list) = &event.priority_list else {
        return Ok(false);
    };
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM list_members WHERE list_id = ?1 AND person_id = ?2
           AND state = 'active')",
        params![list, person],
        |r| r.get(0),
    )?)
}

/// Releases reserved seats whose time has come, once per event, and moves
/// each event's waitlist into them. Answers the events released. The
/// runner calls it on its tick; the app when it lists events.
pub(crate) fn release_due(tx: &Connection, now: i64) -> Result<Vec<String>> {
    let due: Vec<String> = {
        let mut stmt = tx.prepare(
            "UPDATE events SET reserved_released = 1
             WHERE priority_list IS NOT NULL AND reserved_seats > 0 AND reserved_released = 0
               AND COALESCE(reserve_until_at, closes_at, starts_at) <= ?1
             RETURNING id",
        )?;
        stmt.query_map([now], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for id in &due {
        promote(tx, id, now)?;
    }
    Ok(due)
}

/// One waitlisted record that might take a seat.
struct Candidate {
    record_id: String,
    person_id: String,
    list_id: String,
    /// The event it's waitlisted for.
    from_event: String,
    from_name: String,
    seats: i64,
    /// On the target event's priority list: goes first, takes reserved seats.
    priority: bool,
}

/// The waitlisted records on `list` for `event`, in position order, with
/// the seats each would take on `target`.
fn candidates(
    tx: &Connection,
    list: &str,
    event: &Event,
    target: &Event,
) -> Result<Vec<(Candidate, MiniAppSettings, Value)>> {
    // A priority list's members go ahead of everyone else, in their own
    // order (Phase 5).
    let mut stmt = tx.prepare_cached(
        "SELECT m.person_id, r.id, r.\"values\", v.settings, v.fields,
                EXISTS (SELECT 1 FROM list_members p WHERE p.list_id = ?3
                          AND p.person_id = m.person_id AND p.state = 'active') AS vip
         FROM list_members m
         JOIN mini_app_records r ON r.id = m.record_id
         LEFT JOIN mini_app_revisions v ON v.app_id = r.app_id AND v.revision = r.revision
         WHERE m.list_id = ?1 AND m.state = 'active' AND r.event_id = ?2 AND r.status = 'waitlisted'
         ORDER BY vip DESC, m.position, m.added_at",
    )?;
    let rows = stmt.query_map(params![list, event.id, target.priority_list], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, bool>(5)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (person_id, record_id, values, settings, fields, priority) = row?;
        let values: Map<String, Value> = serde_json::from_str(&values).unwrap_or_default();
        let settings: MiniAppSettings = settings
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let fields: Value = fields
            .and_then(|f| serde_json::from_str(&f).ok())
            .unwrap_or(Value::Null);
        out.push((
            Candidate {
                seats: events::seats_for(target.seats_by.as_deref(), &values),
                record_id,
                person_id,
                list_id: list.to_string(),
                from_event: event.id.clone(),
                from_name: event.name.clone(),
                priority,
            },
            settings,
            fields,
        ));
    }
    Ok(out)
}

/// The first of `list` that fits `left` seats, or none; with `strict`, only
/// the first in line may go.
fn first_fit(
    list: Vec<(Candidate, MiniAppSettings, Value)>,
    target: &Event,
    strict: bool,
    allowed: impl Fn(&MiniAppSettings) -> bool,
) -> (Option<Candidate>, bool) {
    let mut waiting = false;
    for (c, settings, _) in list {
        if !allowed(&settings) {
            continue;
        }
        waiting = true;
        if events::fits(target, c.seats, c.priority).is_some() {
            return (Some(c), true);
        }
        if strict {
            return (None, true);
        }
    }
    (None, waiting)
}

/// Who takes the next free seat on `event`, if anyone fits.
fn next(tx: &Connection, event: &Event) -> Result<Option<Candidate>> {
    if let Some(list) = &event.overflow_list {
        let own = candidates(tx, list, event, event)?;
        let (pick, waiting) = first_fit(own, event, event.strict_order, |_| true);
        if pick.is_some() {
            return Ok(pick);
        }
        // Someone of its own is still waiting in strict order: nobody jumps them.
        if waiting && event.strict_order {
            return Ok(None);
        }
    }
    // Waitlists of events that carry over to this one, soonest first.
    let carriers: Vec<String> = {
        let mut stmt = tx.prepare_cached(
            "SELECT id FROM events
             WHERE id != ?1 AND overflow_list IS NOT NULL
               AND EXISTS (SELECT 1 FROM json_each(carry_over) WHERE value = ?1)
             ORDER BY starts_at, name",
        )?;
        stmt.query_map([&event.id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for id in carriers {
        let Some(from) = event_in(tx, &id, now_ms())? else {
            continue;
        };
        let list = from.overflow_list.clone().unwrap_or_default();
        let found = candidates(tx, &list, &from, event)?;
        let (pick, _) = first_fit(found, event, from.strict_order, |s| {
            s.event.carry_over
                && (s.event.mode != events::EventMode::GuestPicks
                    || s.event.event_ids.contains(&event.id))
        });
        if pick.is_some() {
            return Ok(pick);
        }
    }
    Ok(None)
}

/// Confirms `c` on `event`: the record takes its seats there (moving to
/// it if it waited for another event), and the member is promoted.
fn confirm(tx: &Connection, event: &Event, c: Candidate, now: i64) -> Result<()> {
    let moved = c.from_event != event.id;
    if moved {
        // A Guest picks form's Event answer follows the record.
        let (values, fields): (String, Option<String>) = tx.query_row(
            "SELECT r.\"values\", v.fields FROM mini_app_records r
             LEFT JOIN mini_app_revisions v ON v.app_id = r.app_id AND v.revision = r.revision
             WHERE r.id = ?1",
            [&c.record_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut values: Map<String, Value> = serde_json::from_str(&values).unwrap_or_default();
        let fields: Value = fields
            .and_then(|f| serde_json::from_str(&f).ok())
            .unwrap_or(Value::Null);
        if let Some((key, _)) = events::event_field(&fields)
            && values.contains_key(&key)
        {
            values.insert(key, Value::String(event.name.clone()));
            tx.execute(
                "UPDATE mini_app_records SET \"values\" = ?2 WHERE id = ?1",
                params![c.record_id, serde_json::to_string(&values)?],
            )?;
        }
    }
    let reserved = events::fits(event, c.seats, c.priority).unwrap_or(0);
    tx.execute(
        "UPDATE mini_app_records SET status = 'confirmed', reason = NULL, seats = ?2, event_id = ?3,
           reserved_seats = ?4
         WHERE id = ?1",
        params![c.record_id, c.seats, event.id, reserved],
    )?;
    tx.execute(
        "UPDATE events SET seats_taken = seats_taken + ?2 WHERE id = ?1",
        params![event.id, c.seats],
    )?;
    let list = lists::list_in(tx, &c.list_id)?;
    let reason = if moved {
        format!("moved from {} to {}", c.from_name, event.name)
    } else {
        format!("a seat freed on {}", event.name)
    };
    lists::leave(
        tx,
        &list,
        &c.person_id,
        MemberState::Promoted,
        &ChangeContext {
            reason: &reason,
            ..Default::default()
        },
        now,
    )?;
    Ok(())
}

/// Moves `event`'s waitlist (and those carried over to it) up into its
/// free seats, until nobody more fits. Answers the records confirmed.
pub(crate) fn promote(tx: &Connection, event_id: &str, now: i64) -> Result<Vec<String>> {
    let mut promoted = Vec::new();
    loop {
        let Some(event) = event_in(tx, event_id, now)? else {
            break;
        };
        if !event.registration_open(now) || event.seats_left == Some(0) {
            break;
        }
        // Reserved seats past their time go to everyone first.
        if event.priority_list.is_some() && !event.reserving && event.reserved_seats > 0 {
            tx.execute(
                "UPDATE events SET reserved_released = 1 WHERE id = ?1 AND reserved_released = 0",
                [&event.id],
            )?;
        }
        let Some(c) = next(tx, &event)? else {
            break;
        };
        promoted.push(c.record_id.clone());
        confirm(tx, &event, c, now)?;
    }
    Ok(promoted)
}

/// Puts a record that didn't fit on its event's overflow list.
pub(crate) fn join(
    tx: &Connection,
    event: &Event,
    person: &str,
    record: &str,
    ctx: &ChangeContext,
    now: i64,
) -> Result<()> {
    let Some(list) = &event.overflow_list else {
        return Ok(());
    };
    let list = lists::list_in(tx, list)?;
    lists::join(
        tx,
        &list,
        person,
        MemberSource::Overflow,
        Some(record),
        ctx,
        now,
    )?;
    Ok(())
}

/// A deleted record's place: a waitlisted one leaves its list.
pub(crate) fn record_deleted(tx: &Connection, record: &str, now: i64) -> Result<()> {
    let member: Option<(String, String)> = tx
        .query_row(
            "SELECT list_id, person_id FROM list_members WHERE record_id = ?1 AND state = 'active'",
            [record],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((list, person)) = member {
        let list = lists::list_in(tx, &list)?;
        lists::leave(
            tx,
            &list,
            &person,
            MemberState::Left,
            &ChangeContext {
                reason: "sign-up deleted",
                ..Default::default()
            },
            now,
        )?;
    }
    Ok(())
}

/// A waitlisted record's place in line.
pub fn position_in(conn: &Connection, record: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT position FROM list_members WHERE record_id = ?1 AND state = 'active'",
            [record],
            |r| r.get(0),
        )
        .optional()?
        .flatten())
}

impl Store {
    /// Releases every reservation whose time has come (Phase 5), promoting
    /// into the freed seats. Safe to call any time: each happens once.
    pub fn release_due_reservations(&self) -> Result<Vec<String>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let released = release_due(&tx, now_ms())?;
        tx.commit()?;
        Ok(released)
    }

    /// A waitlisted record's place in line, if it has one.
    pub fn waitlist_position(&self, record: &str) -> Result<Option<i64>> {
        position_in(&self.conn, record)
    }

    /// An event's waitlist: the overflow list's members waiting for it, in
    /// order.
    pub fn event_waitlist(&self, event_id: &str) -> Result<Vec<lists::Member>> {
        let event = self.event(event_id)?;
        let Some(list) = event.overflow_list.clone() else {
            return Ok(Vec::new());
        };
        let mut members: Vec<lists::Member> = self
            .list_members(&list, false, None)?
            .into_iter()
            .filter(|m| {
                m.record_id.as_deref().is_some_and(|r| {
                    self.conn
                        .query_row(
                            "SELECT 1 FROM mini_app_records WHERE id = ?1 AND event_id = ?2
                               AND status = 'waitlisted'",
                            params![r, event_id],
                            |_| Ok(()),
                        )
                        .optional()
                        .ok()
                        .flatten()
                        .is_some()
                })
            })
            .collect();
        // Priority members go first, as promotion takes them (Phase 5).
        let mut vip = std::collections::HashMap::new();
        for m in &members {
            vip.insert(
                m.person.id.clone(),
                is_priority(&self.conn, &event, &m.person.id)?,
            );
        }
        members.sort_by_key(|m| (!vip[&m.person.id], m.position));
        Ok(members)
    }

    /// **Promote** by hand: confirms one person waiting for `event_id`,
    /// out of order, if their seats fit.
    pub fn promote_member(&self, event_id: &str, person: &str) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let now = now_ms();
        let event = event_in(&tx, event_id, now)?
            .ok_or_else(|| StoreError::Invalid(format!("event `{event_id}` not found")))?;
        let list = event
            .overflow_list
            .clone()
            .ok_or_else(|| StoreError::Invalid(format!("“{}” has no waitlist", event.name)))?;
        let found = candidates(&tx, &list, &event, &event)?
            .into_iter()
            .map(|(c, _, _)| c)
            .find(|c| c.person_id == person)
            .ok_or_else(|| StoreError::Invalid("They're not waiting for this event".into()))?;
        if !event.registration_open(now) {
            return Err(StoreError::Invalid(format!(
                "Registration for “{}” is closed; open it to promote anyone",
                event.name
            )));
        }
        if events::fits(&event, found.seats, found.priority).is_none() {
            let left = event.seats_left.unwrap_or(0);
            return Err(StoreError::Invalid(format!(
                "Only {left} {} left; they need {}",
                if left == 1 { "seat" } else { "seats" },
                found.seats
            )));
        }
        confirm(&tx, &event, found, now)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventLink, EventMode, RecordStatus};
    use crate::mini_apps::{MiniApp, MiniAppRecord, NewRecord, RecordSource};
    use serde_json::json;

    const HOUR: i64 = 3_600_000;

    fn fields() -> Value {
        json!([
            { "label": "Name", "name": "name", "type": "text" },
            { "label": "Email", "name": "email", "type": "email" },
            { "label": "Guests", "name": "guests", "type": "number" },
            { "label": "Event", "name": "event", "type": "event" }
        ])
    }

    fn check(
        fields: &Value,
        values: &Map<String, Value>,
    ) -> std::result::Result<Map<String, Value>, String> {
        Ok(fields
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| {
                let k = f["name"].as_str().unwrap().to_string();
                values.get(&k).map(|v| (k, v.clone()))
            })
            .collect())
    }

    fn event(
        store: &Store,
        name: &str,
        quota: i64,
        waitlist: Option<&str>,
        strict: bool,
        carry: Vec<String>,
    ) -> Event {
        let now = now_ms();
        store
            .save_event(&EventRow {
                name: name.into(),
                starts: "2099-12-15T19:00".into(),
                ends: "2099-12-15T23:00".into(),
                time_zone: "UTC".into(),
                starts_at: now + 1_000 * HOUR + name.len() as i64,
                ends_at: now + 1_004 * HOUR,
                quota: Some(quota),
                seats_by: Some("guests".into()),
                overflow_list: waitlist.map(str::to_string),
                strict_order: strict,
                carry_over: carry,
                ..Default::default()
            })
            .unwrap()
    }

    fn form(store: &Store, link: EventLink) -> MiniApp {
        store
            .create_mini_app(
                "Christmas registration",
                "",
                &fields(),
                &MiniAppSettings {
                    event: link,
                    ..Default::default()
                },
            )
            .unwrap()
    }

    fn one(e: &Event) -> EventLink {
        EventLink {
            mode: EventMode::One,
            event_id: Some(e.id.clone()),
            ..Default::default()
        }
    }

    fn sign_up(store: &Store, app: &MiniApp, n: usize, guests: i64) -> MiniAppRecord {
        sign_up_for(store, app, n, guests, None)
    }

    fn sign_up_for(
        store: &Store,
        app: &MiniApp,
        n: usize,
        guests: i64,
        event: Option<&str>,
    ) -> MiniAppRecord {
        let mut values = json!({ "name": format!("Guest {n}"), "email": format!("g{n}@x.io"), "guests": guests });
        if let Some(e) = event {
            values["event"] = json!(e);
        }
        store
            .add_record(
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
            .unwrap()
    }

    fn line(store: &Store, event: &Event) -> Vec<(String, i64)> {
        store
            .event_waitlist(&event.id)
            .unwrap()
            .into_iter()
            .map(|m| (m.person.email.unwrap(), m.position.unwrap()))
            .collect()
    }

    /// The plan's first two checks: with 30 seats the 31st and 32nd wait
    /// at positions 1 and 2; deleting a confirmed record confirms position
    /// 1, moves position 2 up, and owes one **List changed** run, once,
    /// even across a restart.
    #[test]
    fn past_the_quota_people_wait_in_line_and_move_up_into_freed_seats() {
        let dir = std::env::temp_dir().join(format!("minicoder-waitlist-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.sqlite");
        let store = Store::open(&path).unwrap();
        let wait = store.create_list("Christmas waitlist", true).unwrap();
        let xmas = event(
            &store,
            "Christmas",
            30,
            Some("Christmas waitlist"),
            false,
            vec![],
        );
        let app = form(&store, one(&xmas));
        // A workflow that says "You're in" when someone is promoted.
        let mut wf = store.create("You're in").unwrap();
        wf.nodes = serde_json::from_value(json!([{ "id": "in", "kind": "trigger.list_changed",
            "position": { "x": 0, "y": 0 }, "config": { "list": wait.name, "changes": "promoted" } }]))
        .unwrap();
        store.save(&wf).unwrap();
        store.set_triggers_enabled(&wf.id, true).unwrap();

        let first: Vec<_> = (1..=30).map(|n| sign_up(&store, &app, n, 1)).collect();
        assert!(
            first
                .iter()
                .all(|r| r.status == Some(RecordStatus::Confirmed))
        );
        let w31 = sign_up(&store, &app, 31, 1);
        let w32 = sign_up(&store, &app, 32, 1);
        assert_eq!(
            (w31.status, w31.seats, w31.reason),
            (
                Some(RecordStatus::Waitlisted),
                0,
                Some(events::FullReason::NoSeats)
            )
        );
        assert_eq!(
            line(&store, &xmas),
            [("g31@x.io".into(), 1), ("g32@x.io".into(), 2)]
        );
        assert_eq!(store.waitlist_position(&w32.id).unwrap(), Some(2));
        let e = store.event(&xmas.id).unwrap();
        assert_eq!((e.seats_taken, e.waitlisted), (30, 2));

        store.delete_record(&first[0].id).unwrap();
        let promoted = store.record(&w31.id).unwrap();
        assert_eq!(
            (promoted.status, promoted.seats),
            (Some(RecordStatus::Confirmed), 1)
        );
        assert_eq!(line(&store, &xmas), [("g32@x.io".into(), 1)]);
        assert_eq!(store.event(&xmas.id).unwrap().seats_taken, 30);
        drop(store);
        // A restart: the owed run is claimed once.
        let store = Store::open(&path).unwrap();
        let starts = store.claim_starts().unwrap();
        assert_eq!(starts.len(), 1, "{starts:?}");
        let (input, _) = store.list_change_submission(&starts[0].record_id).unwrap();
        assert_eq!(input["change"], "promoted");
        assert_eq!(input["record"]["id"], json!(w31.id));
        assert_eq!(input["record"]["status"], "confirmed");
        assert!(store.claim_starts().unwrap().is_empty());
        // Deleting a waitlisted record takes it out of line.
        store.delete_record(&w32.id).unwrap();
        assert!(line(&store, &xmas).is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_closed_event_says_full_and_a_raised_quota_promotes() {
        let store = Store::open_in_memory().unwrap();
        store.create_list("Wait", true).unwrap();
        let e = event(&store, "Gala", 1, Some("Wait"), false, vec![]);
        let app = form(&store, one(&e));
        sign_up(&store, &app, 1, 1);
        let waiting = sign_up(&store, &app, 2, 1);
        assert_eq!(waiting.status, Some(RecordStatus::Waitlisted));
        store.set_event_closed(&e.id, true).unwrap();
        let closed = sign_up(&store, &app, 3, 1);
        assert_eq!(
            (closed.status, closed.reason),
            (Some(RecordStatus::Full), Some(events::FullReason::Closed))
        );
        store.set_event_closed(&e.id, false).unwrap();
        assert_eq!(
            store.record(&waiting.id).unwrap().status,
            Some(RecordStatus::Waitlisted),
            "still no seat"
        );
        let mut row = row_of(&store.event(&e.id).unwrap());
        row.quota = Some(2);
        store.save_event(&row).unwrap();
        assert_eq!(
            store.record(&waiting.id).unwrap().status,
            Some(RecordStatus::Confirmed)
        );
        // A waitlist must be ordered.
        store.create_list("Loose", false).unwrap();
        row.overflow_list = Some("Loose".into());
        assert!(
            store
                .save_event(&row)
                .unwrap_err()
                .to_string()
                .contains("isn't ordered")
        );
    }

    fn row_of(e: &Event) -> EventRow {
        EventRow {
            id: Some(e.id.clone()),
            name: e.name.clone(),
            starts: e.starts.clone(),
            ends: e.ends.clone(),
            time_zone: e.time_zone.clone(),
            starts_at: e.starts_at,
            ends_at: e.ends_at,
            quota: e.quota,
            seats_by: e.seats_by.clone(),
            overflow_list: e.overflow_list.clone(),
            strict_order: e.strict_order,
            carry_over: e.carry_over.clone(),
            ..Default::default()
        }
    }

    /// A party of 3 at position 1 with one seat free is skipped for
    /// position 2's party of 1, but not with **Strict order**.
    #[test]
    fn promotion_skips_a_party_that_doesnt_fit_unless_strict() {
        for strict in [false, true] {
            let store = Store::open_in_memory().unwrap();
            store.create_list("Wait", true).unwrap();
            let e = event(&store, "Gala", 4, Some("Wait"), strict, vec![]);
            let app = form(&store, one(&e));
            let seated: Vec<_> = (1..=4).map(|n| sign_up(&store, &app, n, 1)).collect();
            let three = sign_up(&store, &app, 5, 3);
            let single = sign_up(&store, &app, 6, 1);
            store.delete_record(&seated[0].id).unwrap();
            let got = |r: &MiniAppRecord| store.record(&r.id).unwrap().status;
            if strict {
                assert_eq!(
                    (got(&three), got(&single)),
                    (
                        Some(RecordStatus::Waitlisted),
                        Some(RecordStatus::Waitlisted)
                    )
                );
                assert_eq!(
                    line(&store, &e),
                    [("g5@x.io".into(), 1), ("g6@x.io".into(), 2)]
                );
            } else {
                assert_eq!(
                    (got(&three), got(&single)),
                    (
                        Some(RecordStatus::Waitlisted),
                        Some(RecordStatus::Confirmed)
                    )
                );
                assert_eq!(line(&store, &e), [("g5@x.io".into(), 1)]);
            }
        }
    }

    /// With *Day 1* carrying over to *Day 2*, a seat freed on *Day 2* with
    /// nobody on its own waitlist goes to *Day 1*'s position 1, whose
    /// record now names *Day 2* and keeps its number.
    #[test]
    fn a_freed_seat_on_another_day_goes_to_the_carried_over_waitlist() {
        let store = Store::open_in_memory().unwrap();
        store.create_list("Day 1 waitlist", true).unwrap();
        store.create_list("Day 2 waitlist", true).unwrap();
        let day2 = event(&store, "Day 2", 1, Some("Day 2 waitlist"), false, vec![]);
        let day1 = event(
            &store,
            "Day 1",
            1,
            Some("Day 1 waitlist"),
            false,
            vec![day2.id.clone()],
        );
        let picks = EventLink {
            mode: EventMode::GuestPicks,
            event_ids: vec![day1.id.clone(), day2.id.clone()],
            ..Default::default()
        };
        let app = form(&store, picks);
        sign_up_for(&store, &app, 1, 1, Some("Day 1"));
        let d2 = sign_up_for(&store, &app, 2, 1, Some("Day 2"));
        let waiting = sign_up_for(&store, &app, 3, 1, Some("Day 1"));
        assert_eq!(waiting.status, Some(RecordStatus::Waitlisted));
        store.delete_record(&d2.id).unwrap();
        let moved = store.record(&waiting.id).unwrap();
        assert_eq!(
            (moved.status, moved.event_id.as_deref()),
            (Some(RecordStatus::Confirmed), Some(day2.id.as_str()))
        );
        assert_eq!(moved.confirmation, waiting.confirmation);
        assert_eq!(moved.values["event"], "Day 2");
        assert_eq!(store.event(&day2.id).unwrap().seats_taken, 1);
        assert!(line(&store, &day1).is_empty());
        let history = store.list_history("Day 1 waitlist", None, 5).unwrap();
        assert_eq!(
            (history[0].change, history[0].reason.as_str()),
            (lists::Change::Promoted, "moved from Day 1 to Day 2")
        );
    }

    /// Two deletes at the same moment, from two connections, promote two
    /// different people.
    #[test]
    fn two_deletes_at_once_promote_two_people() {
        let dir =
            std::env::temp_dir().join(format!("minicoder-waitlist-race-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.sqlite");
        let (a, b, waiting) = {
            let store = Store::open(&path).unwrap();
            store.create_list("Wait", true).unwrap();
            let e = event(&store, "Gala", 2, Some("Wait"), false, vec![]);
            let app = form(&store, one(&e));
            let a = sign_up(&store, &app, 1, 1);
            let b = sign_up(&store, &app, 2, 1);
            let waiting: Vec<_> = (3..=5).map(|n| sign_up(&store, &app, n, 1).id).collect();
            (a.id, b.id, waiting)
        };
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let threads: Vec<_> = [a, b]
            .into_iter()
            .map(|id| {
                let (path, barrier) = (path.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let store = Store::open(&path).unwrap();
                    barrier.wait();
                    store.delete_record(&id).unwrap();
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let store = Store::open(&path).unwrap();
        let status: Vec<_> = waiting
            .iter()
            .map(|id| store.record(id).unwrap().status)
            .collect();
        assert_eq!(
            status,
            [
                Some(RecordStatus::Confirmed),
                Some(RecordStatus::Confirmed),
                Some(RecordStatus::Waitlisted)
            ]
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn promoting_by_hand_skips_the_line_but_checks_seats() {
        let store = Store::open_in_memory().unwrap();
        store.create_list("Wait", true).unwrap();
        // Strict order: a freed seat waits for position 1's party of 2.
        let e = event(&store, "Gala", 2, Some("Wait"), true, vec![]);
        let app = form(&store, one(&e));
        sign_up(&store, &app, 1, 1);
        let second = sign_up(&store, &app, 2, 1);
        let pair = sign_up(&store, &app, 3, 2);
        let single = sign_up(&store, &app, 4, 1);
        store.delete_record(&second.id).unwrap();
        assert_eq!(
            store.record(&single.id).unwrap().status,
            Some(RecordStatus::Waitlisted)
        );
        let e2 = store.event(&e.id).unwrap();
        assert_eq!(e2.seats_left, Some(1));
        let pair_person = pair.person_id.clone().unwrap();
        assert_eq!(
            store
                .promote_member(&e.id, &pair_person)
                .unwrap_err()
                .to_string(),
            "Only 1 seat left; they need 2"
        );
        store
            .promote_member(&e.id, single.person_id.as_deref().unwrap())
            .unwrap();
        assert_eq!(
            store.record(&single.id).unwrap().status,
            Some(RecordStatus::Confirmed)
        );
        assert_eq!(line(&store, &e), [("g3@x.io".into(), 1)]);
    }
}

#[cfg(test)]
mod priority_tests {
    use super::*;
    use crate::events::{EventLink, EventMode, RecordStatus};
    use crate::lists::Who;
    use crate::mini_apps::{MiniApp, MiniAppRecord, NewRecord, RecordSource};
    use serde_json::json;

    fn check(
        fields: &Value,
        values: &Map<String, Value>,
    ) -> std::result::Result<Map<String, Value>, String> {
        Ok(fields
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| {
                let k = f["name"].as_str().unwrap().to_string();
                values.get(&k).map(|v| (k, v.clone()))
            })
            .collect())
    }

    fn setup(store: &Store, until: i64) -> (Event, MiniApp) {
        store.create_list("VIP", false).unwrap();
        store.create_list("Waitlist", true).unwrap();
        for e in ["vip1@x.io", "vip2@x.io", "vip3@x.io"] {
            store
                .add_to_list(
                    "VIP",
                    &Who::Email(e.into()),
                    lists::MemberSource::Hand,
                    &Default::default(),
                )
                .unwrap();
        }
        let now = now_ms();
        let e = store
            .save_event(&EventRow {
                name: "Christmas".into(),
                starts: "2099-12-15T19:00".into(),
                ends: "2099-12-15T23:00".into(),
                time_zone: "UTC".into(),
                starts_at: now + 3_600_000_000,
                ends_at: now + 3_600_100_000,
                quota: Some(5),
                overflow_list: Some("Waitlist".into()),
                priority_list: Some("VIP".into()),
                reserved_seats: 2,
                reserve_until: Some("soon".into()),
                reserve_until_at: Some(until),
                ..Default::default()
            })
            .unwrap();
        let app = store
            .create_mini_app(
                "Christmas registration",
                "",
                &json!([{ "label": "Name", "name": "name", "type": "text" }, { "label": "Email", "name": "email", "type": "email" }]),
                &MiniAppSettings {
                    event: EventLink { mode: EventMode::One, event_id: Some(e.id.clone()), ..Default::default() },
                    ..Default::default()
                },
            )
            .unwrap();
        (e, app)
    }

    fn sign_up(store: &Store, app: &MiniApp, email: &str) -> MiniAppRecord {
        store
            .add_record(
                NewRecord {
                    app_id: &app.id,
                    revision: app.revision,
                    values: json!({ "name": email, "email": email })
                        .as_object()
                        .unwrap(),
                    source: RecordSource::Page,
                    source_run: None,
                    source_workflow: None,
                },
                &check,
            )
            .unwrap()
    }

    /// Phase 5's release check: a VIP gets a seat when the unreserved
    /// seats are gone while a non-member is waitlisted at the same moment;
    /// at release time the unused reserved seats go to the waitlist in
    /// order, VIPs on it first.
    #[test]
    fn reserved_seats_hold_for_vips_then_go_to_the_waitlist() {
        let store = Store::open_in_memory().unwrap();
        let (e, app) = setup(&store, now_ms() + 3_600_000);
        // Three unreserved seats go to the public.
        for n in 1..=3 {
            assert_eq!(
                sign_up(&store, &app, &format!("g{n}@x.io")).status,
                Some(RecordStatus::Confirmed)
            );
        }
        let late = sign_up(&store, &app, "g4@x.io");
        assert_eq!(
            late.status,
            Some(RecordStatus::Waitlisted),
            "only reserved seats are left"
        );
        let vip = sign_up(&store, &app, "vip1@x.io");
        assert_eq!((vip.status, vip.seats), (Some(RecordStatus::Confirmed), 1));
        let event = store.event(&e.id).unwrap();
        assert_eq!(
            (event.reserved_seats, event.reserved_used, event.reserving),
            (2, 1, true)
        );
        let after = sign_up(&store, &app, "g5@x.io");
        assert_eq!(after.status, Some(RecordStatus::Waitlisted));
        // Nothing to release yet.
        assert!(store.release_due_reservations().unwrap().is_empty());
        // Release time passes: the one unused reserved seat goes to g4, first in line.
        store
            .conn
            .execute(
                "UPDATE events SET reserve_until_at = ?2 WHERE id = ?1",
                params![e.id, now_ms() - 1],
            )
            .unwrap();
        assert_eq!(
            store.release_due_reservations().unwrap(),
            std::slice::from_ref(&e.id)
        );
        assert_eq!(
            store.record(&late.id).unwrap().status,
            Some(RecordStatus::Confirmed)
        );
        assert_eq!(
            store.record(&after.id).unwrap().status,
            Some(RecordStatus::Waitlisted)
        );
        assert!(
            store.release_due_reservations().unwrap().is_empty(),
            "released once"
        );
        assert!(!store.event(&e.id).unwrap().reserving);
    }

    #[test]
    fn vips_on_the_waitlist_go_first() {
        let store = Store::open_in_memory().unwrap();
        let (e, app) = setup(&store, now_ms() + 3_600_000);
        for n in 1..=3 {
            sign_up(&store, &app, &format!("g{n}@x.io"));
        }
        sign_up(&store, &app, "vip1@x.io");
        sign_up(&store, &app, "vip2@x.io");
        // Full now: a member and a non-member both wait; the member goes ahead.
        let g4 = sign_up(&store, &app, "g4@x.io");
        let vip3 = sign_up(&store, &app, "vip3@x.io");
        assert_eq!(
            (g4.status, vip3.status),
            (
                Some(RecordStatus::Waitlisted),
                Some(RecordStatus::Waitlisted)
            )
        );
        let line: Vec<_> = store
            .event_waitlist(&e.id)
            .unwrap()
            .into_iter()
            .map(|m| m.person.email.unwrap())
            .collect();
        assert_eq!(line, ["vip3@x.io", "g4@x.io"]);
        let first = store.records(&app.id, &Default::default()).unwrap().records;
        let g1 = first
            .iter()
            .find(|r| r.values["email"] == "g1@x.io")
            .unwrap();
        store.delete_record(&g1.id).unwrap();
        assert_eq!(
            store.record(&vip3.id).unwrap().status,
            Some(RecordStatus::Confirmed)
        );
        assert_eq!(
            store.record(&g4.id).unwrap().status,
            Some(RecordStatus::Waitlisted)
        );
    }

    #[test]
    fn a_reservation_needs_a_limit_and_fits_the_quota() {
        let store = Store::open_in_memory().unwrap();
        let (e, _) = setup(&store, now_ms() + 3_600_000);
        let mut row = EventRow {
            id: Some(e.id.clone()),
            name: e.name.clone(),
            starts: e.starts.clone(),
            ends: e.ends.clone(),
            time_zone: e.time_zone.clone(),
            starts_at: e.starts_at,
            ends_at: e.ends_at,
            quota: Some(5),
            priority_list: Some("VIP".into()),
            reserved_seats: 6,
            ..Default::default()
        };
        assert!(
            store
                .save_event(&row)
                .unwrap_err()
                .to_string()
                .contains("more than the 5 seats")
        );
        row.quota = None;
        row.reserved_seats = 2;
        assert!(
            store
                .save_event(&row)
                .unwrap_err()
                .to_string()
                .contains("no limit")
        );
    }
}
