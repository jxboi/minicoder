//! Events and quotas (docs/MINI-APPS-PLAN.md, Phase 1b): the **Events**
//! section's list and editor, for every adapter.
//!
//! The organiser types times as wall-clock times in the event's time zone.
//! This module turns them into UTC with the time-zone database, so an event
//! at 19:00 in Singapore and one at 01:30 on the night New York's clocks go
//! back both land on the right instant, and formats them back the same way
//! for `{{event.starts}}`. Seats themselves are counted by the store, in the
//! record's insert transaction.

use chrono::{DateTime, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use flow_store::events::EventRow;
pub use flow_store::events::{
    Event, EventLink, EventMode, FullReason, RecordStatus, WhenFull, match_event,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ts_rs::TS;

use crate::db::{AppResult, Db};

/// An event as the editor sends it: times as typed, in `time_zone`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct EventDraft {
    /// None for a new event.
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub location: String,
    /// `2027-01-12T19:00`, or `2027-01-12` when `all_day`.
    pub starts: String,
    /// For an all-day event, its last day.
    pub ends: String,
    /// An IANA name, such as `Asia/Singapore`; empty for UTC.
    pub time_zone: String,
    pub all_day: bool,
    /// Seats in all; null for **No limit**.
    #[ts(type = "number | null")]
    pub quota: Option<i64>,
    /// A number field's key: its answer is the seats a record takes.
    pub seats_by: Option<String>,
    /// When registration opens (empty: now) and closes (empty: when the
    /// event starts), as `2027-01-05T09:00` in `time_zone`.
    pub opens: Option<String>,
    pub closes: Option<String>,
    /// Closed by hand.
    pub closed: bool,
    /// **When full, add to**: an ordered list (id or name) that sign-ups
    /// past the quota wait on (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4).
    pub overflow_list: Option<String>,
    /// Promotion stops at the first member who doesn't fit.
    pub strict_order: bool,
    /// **Also offer seats on**: event ids, in order.
    pub carry_over: Vec<String>,
    /// **Reserve seats for** (Phase 5): a list (id or name), how many
    /// seats, and until when (`2027-01-10T18:00` in `time_zone`; empty:
    /// when registration closes).
    pub priority_list: Option<String>,
    #[ts(type = "number")]
    pub reserved_seats: i64,
    pub reserve_until: Option<String>,
}

impl EventDraft {
    /// The draft of a saved event, to edit it.
    pub fn of(e: &Event) -> Self {
        Self {
            id: Some(e.id.clone()),
            name: e.name.clone(),
            description: e.description.clone(),
            location: e.location.clone(),
            starts: e.starts.clone(),
            ends: e.ends.clone(),
            time_zone: e.time_zone.clone(),
            all_day: e.all_day,
            quota: e.quota,
            seats_by: e.seats_by.clone(),
            opens: e.opens.clone(),
            closes: e.closes.clone(),
            closed: e.closed,
            overflow_list: e.overflow_list.clone(),
            strict_order: e.strict_order,
            carry_over: e.carry_over.clone(),
            priority_list: e.priority_list.clone(),
            reserved_seats: e.reserved_seats,
            reserve_until: e.reserve_until.clone(),
        }
    }
}

/// The time zone called `name` (empty is UTC).
pub fn time_zone(name: &str) -> Result<Tz, String> {
    match name.trim() {
        "" => Ok(Tz::UTC),
        n => n
            .parse::<Tz>()
            .map_err(|_| format!("Unknown time zone “{n}”")),
    }
}

fn parse_local(text: &str) -> Option<NaiveDateTime> {
    let t = text.trim();
    ["%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(t, f).ok())
}

fn parse_day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()
}

/// A wall-clock time in `tz` as UTC milliseconds. A time the clocks skip
/// (02:30 when they go forward) is refused; one they pass twice (01:30
/// when they go back) is the first of the two.
pub fn local_ms(tz: Tz, local: NaiveDateTime) -> Result<i64, String> {
    match tz.from_local_datetime(&local) {
        LocalResult::Single(t) => Ok(t.timestamp_millis()),
        LocalResult::Ambiguous(first, _) => Ok(first.timestamp_millis()),
        LocalResult::None => Err(format!(
            "{} doesn't exist in {tz}: the clocks go forward then",
            local.format("%-d %b %Y %H:%M")
        )),
    }
}

/// Midnight starting `day` in `tz`, or the first moment of the day where
/// the clocks skip midnight itself.
pub fn day_start_ms(tz: Tz, day: NaiveDate) -> i64 {
    (0..=3)
        .find_map(|h| local_ms(tz, day.and_time(NaiveTime::from_hms_opt(h, 0, 0)?)).ok())
        .unwrap_or_else(|| day.and_time(NaiveTime::MIN).and_utc().timestamp_millis())
}

/// A typed time as UTC ms, or what's wrong with it in the editor's words.
fn when(tz: Tz, what: &str, text: &str) -> Result<i64, String> {
    let local = parse_local(text).ok_or_else(|| format!("{what}: enter a date and time"))?;
    local_ms(tz, local).map_err(|e| format!("{what}: {e}"))
}

fn optional_when(
    tz: Tz,
    what: &str,
    text: &Option<String>,
) -> Result<(Option<String>, Option<i64>), String> {
    match text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        None => Ok((None, None)),
        Some(t) => Ok((Some(t.to_string()), Some(when(tz, what, t)?))),
    }
}

/// Checks a draft and works out its times in UTC.
pub fn to_row(draft: &EventDraft) -> Result<EventRow, String> {
    let tz = time_zone(&draft.time_zone)?;
    let (starts_at, ends_at) = if draft.all_day {
        let first = parse_day(&draft.starts).ok_or("Starts: enter a date")?;
        let last = parse_day(&draft.ends).unwrap_or(first);
        if last < first {
            return Err("Ends must be after Starts".into());
        }
        let after = last.succ_opt().ok_or("Ends: that date is too far away")?;
        (day_start_ms(tz, first), day_start_ms(tz, after))
    } else {
        (
            when(tz, "Starts", &draft.starts)?,
            when(tz, "Ends", &draft.ends)?,
        )
    };
    if ends_at <= starts_at {
        return Err("Ends must be after Starts".into());
    }
    let (opens, opens_at) = optional_when(tz, "Registration opens", &draft.opens)?;
    let (closes, closes_at) = optional_when(tz, "Registration closes", &draft.closes)?;
    let (reserve_until, reserve_until_at) =
        optional_when(tz, "Reserved until", &draft.reserve_until)?;
    Ok(EventRow {
        id: draft.id.clone().filter(|i| !i.is_empty()),
        name: draft.name.clone(),
        description: draft.description.clone(),
        location: draft.location.clone(),
        starts: draft.starts.trim().to_string(),
        ends: if draft.all_day && draft.ends.trim().is_empty() {
            draft.starts.trim().to_string()
        } else {
            draft.ends.trim().to_string()
        },
        time_zone: tz.name().to_string(),
        all_day: draft.all_day,
        starts_at,
        ends_at,
        quota: draft.quota,
        seats_by: draft.seats_by.clone(),
        opens,
        closes,
        opens_at,
        closes_at,
        closed: draft.closed,
        overflow_list: draft.overflow_list.clone().filter(|l| !l.trim().is_empty()),
        strict_order: draft.strict_order,
        carry_over: draft.carry_over.clone(),
        priority_list: draft.priority_list.clone().filter(|l| !l.trim().is_empty()),
        reserved_seats: draft.reserved_seats,
        reserve_until,
        reserve_until_at,
    })
}

/// A UTC instant as the guest reads it, in the event's time zone:
/// `Tue 12 Jan 2027, 19:00 +08`, or the day alone for an all-day event.
pub fn format_ms(ms: i64, tz: Tz, all_day: bool) -> String {
    let Some(t) = DateTime::<Utc>::from_timestamp_millis(ms) else {
        return String::new();
    };
    let local = t.with_timezone(&tz);
    if all_day {
        local.format("%a %-d %b %Y").to_string()
    } else {
        local.format("%a %-d %b %Y, %H:%M %Z").to_string()
    }
}

/// `{{event.*}}` for templates: name, starts, ends, location and
/// seats_left, times in the event's own time zone.
pub fn template_values(e: &Event) -> Value {
    let tz = time_zone(&e.time_zone).unwrap_or(Tz::UTC);
    // An all-day event's `ends_at` is the midnight after its last day.
    let ends = if e.all_day {
        format_ms(e.ends_at - 1, tz, true)
    } else {
        format_ms(e.ends_at, tz, false)
    };
    json!({
        "id": e.id,
        "name": e.name,
        "starts": format_ms(e.starts_at, tz, e.all_day),
        "ends": ends,
        "location": e.location,
        "seats_left": match e.seats_left {
            Some(n) => json!(n),
            None => json!("No limit"),
        },
    })
}

/// The events service.
#[derive(Clone)]
pub struct Events {
    db: Db,
    /// Starts the List changed runs promotions owe (Phase 4).
    apps: Option<crate::mini_apps::MiniApps>,
}

impl Events {
    pub fn new(db: Db) -> Self {
        Self { db, apps: None }
    }

    pub fn with_apps(mut self, apps: crate::mini_apps::MiniApps) -> Self {
        self.apps = Some(apps);
        self
    }

    async fn started(&self) {
        if let Some(apps) = &self.apps {
            apps.start_owed().await;
        }
    }

    /// Every event, soonest first. Reserved seats whose time has come are
    /// released first (Phase 5), so what it shows is current.
    pub async fn list(&self) -> AppResult<Vec<Event>> {
        let released = self.db.call(|s| s.release_due_reservations()).await?;
        if !released.is_empty() {
            self.started().await;
        }
        self.db.call(|s| s.events()).await
    }

    pub async fn get(&self, id: &str) -> AppResult<Event> {
        let id = id.to_string();
        self.db.call(move |s| s.event(&id)).await
    }

    /// Creates (no id) or saves an event, closing or opening it by hand.
    pub async fn save(&self, draft: EventDraft) -> AppResult<Event> {
        let row = to_row(&draft)?;
        let saved = self.db.call(move |s| s.save_event(&row)).await?;
        self.started().await;
        Ok(saved)
    }

    /// Sets the manual registration override without writing the event draft.
    pub async fn set_closed(&self, id: &str, closed: bool) -> AppResult<Event> {
        let id = id.to_string();
        let saved = self
            .db
            .call(move |s| s.set_event_closed(&id, closed))
            .await?;
        self.started().await;
        Ok(saved)
    }

    /// Who's waiting on the event's waitlist, in order (Phase 4).
    pub async fn waitlist(&self, id: &str) -> AppResult<Vec<flow_store::lists::Member>> {
        let id = id.to_string();
        self.db.call(move |s| s.event_waitlist(&id)).await
    }

    /// **Promote** by hand: confirms one waiting person, out of order, if
    /// their seats fit.
    pub async fn promote(&self, id: &str, person: &str) -> AppResult<Event> {
        let (id, person) = (id.to_string(), person.to_string());
        let id_copy = id.clone();
        self.db
            .call(move |s| {
                s.promote_member(&id, &person)?;
                s.event(&id)
            })
            .await?;
        let event = self.get(&id_copy).await?;
        self.started().await;
        Ok(event)
    }

    /// Deletes an event with no records that no mini app links.
    pub async fn delete(&self, id: &str) -> AppResult<()> {
        let id = id.to_string();
        self.db.call(move |s| s.delete_event(&id)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> NaiveDateTime {
        parse_local(text).unwrap()
    }

    #[test]
    fn wall_clock_times_follow_daylight_saving_changes() {
        let ny = time_zone("America/New_York").unwrap();
        // 8 Mar 2026: 02:00 jumps to 03:00 (EST, UTC-5, to EDT, UTC-4).
        let before = local_ms(ny, at("2026-03-08T01:30")).unwrap();
        let after = local_ms(ny, at("2026-03-08T03:30")).unwrap();
        assert_eq!(after - before, 3_600_000, "one real hour apart");
        let gap = local_ms(ny, at("2026-03-08T02:30")).unwrap_err();
        assert_eq!(
            gap,
            "8 Mar 2026 02:30 doesn't exist in America/New_York: the clocks go forward then"
        );
        // 1 Nov 2026: 01:30 happens twice; the first (EDT) is taken.
        let twice = local_ms(ny, at("2026-11-01T01:30")).unwrap();
        assert_eq!(
            DateTime::from_timestamp_millis(twice).unwrap().to_rfc3339(),
            "2026-11-01T05:30:00+00:00"
        );
        assert_eq!(format_ms(before, ny, false), "Sun 8 Mar 2026, 01:30 EST");
        assert_eq!(format_ms(after, ny, false), "Sun 8 Mar 2026, 03:30 EDT");
    }

    #[test]
    fn an_evening_across_the_change_is_its_real_length() {
        // 19:00 Saturday to 03:00 Sunday when the clocks go back: 9 hours.
        let draft = EventDraft {
            name: "Gala Night".into(),
            starts: "2026-10-31T19:00".into(),
            ends: "2026-11-01T03:00".into(),
            time_zone: "America/New_York".into(),
            ..Default::default()
        };
        let row = to_row(&draft).unwrap();
        assert_eq!(row.ends_at - row.starts_at, 9 * 3_600_000);
        assert_eq!(row.time_zone, "America/New_York");

        // An all-day event on the day the clocks go forward is 23 hours.
        let day = EventDraft {
            starts: "2026-03-08".into(),
            ends: "".into(),
            all_day: true,
            ..draft.clone()
        };
        let row = to_row(&day).unwrap();
        assert_eq!(row.ends_at - row.starts_at, 23 * 3_600_000);
        assert_eq!(row.ends, "2026-03-08");

        let bad = |d: EventDraft| to_row(&d).unwrap_err();
        assert_eq!(
            bad(EventDraft {
                ends: "2026-10-31T18:00".into(),
                ..draft.clone()
            }),
            "Ends must be after Starts"
        );
        assert_eq!(
            bad(EventDraft {
                time_zone: "Mars/Olympus".into(),
                ..draft.clone()
            }),
            "Unknown time zone “Mars/Olympus”"
        );
        assert_eq!(
            bad(EventDraft {
                starts: "soon".into(),
                ..draft.clone()
            }),
            "Starts: enter a date and time"
        );
        assert_eq!(
            bad(EventDraft {
                closes: Some("2026-03-08T02:15".into()),
                ..draft.clone()
            }),
            "Registration closes: 8 Mar 2026 02:15 doesn't exist in America/New_York: the clocks go forward then"
        );
    }
}
