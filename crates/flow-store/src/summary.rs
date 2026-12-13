//! A mini app's Overview (docs/MINI-APPS-PLAN.md, Phase 1c): totals, records
//! over time, counts per answer and seats per event, worked out with SQL
//! aggregates so no caller has to page through every record.
//!
//! The store knows nothing about field types or time zones. The caller
//! (`flow-app`) says which answers to count and how ([`Answer`]), and passes
//! the chart's bucket boundaries already worked out in the organiser's time
//! zone, so a day that's 23 or 25 hours long is still one bar.

use rusqlite::params_from_iter;
use rusqlite::types::Value as Sql;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::mini_apps::MiniAppRecord;
use crate::{Result, Store, StoreError};

/// How an answer is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerKind {
    /// One value, or none: a Choice or a Date, counted as its text.
    Single,
    /// A Multiple choice: each ticked option counts once.
    Multiple,
    /// A tick: `Yes` or `No`.
    Checkbox,
}

/// Something records are counted by: a field's answer, or the event the
/// record took a seat in (or was turned away from).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Field { key: String, kind: AnswerKind },
    Event,
}

/// What an Overview counts. Empty answers count as `""` ("No answer").
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SummarySpec {
    /// Received in `[from, to)`, milliseconds since the epoch.
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Only records whose `answer` is this value (`""`: no answer).
    pub only: Option<(Answer, String)>,
    /// The answer to give per-value rows for (the **Group by** picker).
    pub group_by: Option<Answer>,
    /// The answers to count per value, in this order.
    pub breakdowns: Vec<Answer>,
    /// A number field to sum (the **Count** field, such as `guests`).
    pub count_by: Option<String>,
    /// The chart's bucket boundaries, ascending: bucket `i` is
    /// `[buckets[i], buckets[i + 1])`.
    pub buckets: Vec<i64>,
    /// When "today" and "the last 7 days" start.
    pub today: i64,
    pub week: i64,
    /// How many of the newest records to return.
    pub latest: u32,
}

/// The totals at the top of an Overview.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SummaryTotals {
    #[ts(type = "number")]
    pub records: i64,
    #[ts(type = "number")]
    pub today: i64,
    #[ts(type = "number")]
    pub week: i64,
    #[ts(type = "number | null")]
    pub latest_at: Option<i64>,
    /// The **Count** field's sum; null with none set.
    pub count_sum: Option<f64>,
    /// Records that took a seat, and ones that arrived full or closed.
    #[ts(type = "number")]
    pub confirmed: i64,
    #[ts(type = "number")]
    pub full: i64,
    /// Records waiting on a waitlist (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4).
    #[ts(type = "number")]
    pub waitlisted: i64,
}

/// One bar of the chart: records received in `[start, end)`, by source.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SummaryBucket {
    #[ts(type = "number")]
    pub start: i64,
    #[ts(type = "number")]
    pub end: i64,
    #[ts(type = "number")]
    pub page: i64,
    #[ts(type = "number")]
    pub practice: i64,
    #[ts(type = "number")]
    pub workflow: i64,
    #[ts(type = "number")]
    pub import: i64,
}

/// How many records gave one answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ValueCount {
    /// The answer as text; `""` for no answer. For an event, its id.
    pub value: String,
    #[ts(type = "number")]
    pub count: i64,
}

/// One value of the **Group by** answer, with its own numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupCount {
    pub value: String,
    #[ts(type = "number")]
    pub records: i64,
    pub count_sum: Option<f64>,
    #[ts(type = "number")]
    pub confirmed: i64,
    #[ts(type = "number")]
    pub full: i64,
}

/// A linked event's records in this app: seats themselves are the event's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EventCount {
    pub event_id: String,
    #[ts(type = "number")]
    pub records: i64,
    #[ts(type = "number")]
    pub confirmed: i64,
    /// Arrived with no seats left.
    #[ts(type = "number")]
    pub no_seats: i64,
    /// Arrived when registration was closed.
    #[ts(type = "number")]
    pub closed: i64,
    /// Waiting on the event's waitlist.
    #[ts(type = "number")]
    pub waitlisted: i64,
    pub count_sum: Option<f64>,
}

/// What [`Store::record_summary`] counted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecordSummary {
    pub totals: SummaryTotals,
    pub series: Vec<SummaryBucket>,
    /// One list per [`SummarySpec::breakdowns`], highest count first, no
    /// answer last.
    pub breakdowns: Vec<Vec<ValueCount>>,
    /// Per value of the group-by answer, in the date range but not limited
    /// by [`SummarySpec::only`], so each value keeps its own numbers.
    pub groups: Vec<GroupCount>,
    pub events: Vec<EventCount>,
    pub latest: Vec<MiniAppRecord>,
}

/// One mini app's records for an event, for the event's own page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EventAppCount {
    pub app_id: String,
    pub app_name: String,
    #[ts(type = "number")]
    pub records: i64,
    #[ts(type = "number")]
    pub confirmed: i64,
    #[ts(type = "number")]
    pub no_seats: i64,
    #[ts(type = "number")]
    pub closed: i64,
    #[ts(type = "number")]
    pub waitlisted: i64,
    /// Seats its `confirmed` records hold.
    #[ts(type = "number")]
    pub seats: i64,
}

/// The chart takes at most this many bars.
pub const MAX_BUCKETS: usize = 400;

/// `$."key"`: a JSON path to a top-level key. Keys holding `"` or `\`
/// can't be quoted in SQLite's paths, so they aren't counted.
fn path(key: &str) -> Result<String> {
    if key.contains(['"', '\\']) {
        return Err(StoreError::Invalid(format!(
            "can't count by the key `{key}`"
        )));
    }
    Ok(format!("$.\"{key}\""))
}

/// A SQL fragment and the values for its `?`s, in order.
#[derive(Default)]
struct Frag {
    sql: String,
    args: Vec<Sql>,
}

impl Frag {
    fn new(sql: impl Into<String>, args: Vec<Sql>) -> Self {
        Self {
            sql: sql.into(),
            args,
        }
    }
}

/// An answer of record `r` as text, for `Single`, `Checkbox` and `Event`.
fn answer_text(answer: &Answer) -> Result<Frag> {
    Ok(match answer {
        Answer::Event => Frag::new("COALESCE(r.event_id, '')", vec![]),
        Answer::Field { key, kind } => {
            let p = Sql::Text(path(key)?);
            match kind {
                AnswerKind::Checkbox => Frag::new(
                    "(CASE json_type(r.\"values\", ?) WHEN 'true' THEN 'Yes' WHEN 'false' THEN 'No' ELSE '' END)",
                    vec![p],
                ),
                _ => Frag::new(
                    "COALESCE(CAST(json_extract(r.\"values\", ?) AS TEXT), '')",
                    vec![p],
                ),
            }
        }
    })
}

/// Records whose `answer` is `value`.
fn answer_is(answer: &Answer, value: &str) -> Result<Frag> {
    if let Answer::Field {
        key,
        kind: AnswerKind::Multiple,
    } = answer
    {
        let p = Sql::Text(path(key)?);
        return Ok(if value.is_empty() {
            Frag::new(
                "NOT EXISTS (SELECT 1 FROM json_each(r.\"values\", ?))",
                vec![p],
            )
        } else {
            Frag::new(
                "EXISTS (SELECT 1 FROM json_each(r.\"values\", ?) WHERE value = ?)",
                vec![p, Sql::Text(value.into())],
            )
        });
    }
    let mut f = answer_text(answer)?;
    f.sql = format!("{} = ?", f.sql);
    f.args.push(Sql::Text(value.into()));
    Ok(f)
}

/// The rows an aggregate counts, one per answer value: `v` and the record
/// `r`. A Multiple choice gives a row per ticked option, and one `""` row
/// for a record with none.
fn per_value(answer: &Answer, filter: &Frag) -> Result<Frag> {
    let mut args = Vec::new();
    let sql = if let Answer::Field {
        key,
        kind: AnswerKind::Multiple,
    } = answer
    {
        let p = path(key)?;
        args.push(Sql::Text(p.clone()));
        args.extend(filter.args.clone());
        args.extend(filter.args.clone());
        args.push(Sql::Text(p));
        format!(
            "SELECT CAST(j.value AS TEXT) AS v, r.* FROM mini_app_records r, json_each(r.\"values\", ?) j
               WHERE {w}
             UNION ALL
             SELECT '' AS v, r.* FROM mini_app_records r
               WHERE {w} AND NOT EXISTS (SELECT 1 FROM json_each(r.\"values\", ?))",
            w = filter.sql
        )
    } else {
        let text = answer_text(answer)?;
        args.extend(text.args);
        args.extend(filter.args.clone());
        format!(
            "SELECT {} AS v, r.* FROM mini_app_records r WHERE {}",
            text.sql, filter.sql
        )
    };
    Ok(Frag::new(sql, args))
}

/// `SUM` of the count field over rows `r`, or `NULL` with none.
fn count_sum(count_by: Option<&str>) -> Result<Frag> {
    Ok(match count_by {
        None => Frag::new("NULL", vec![]),
        Some(key) => {
            let p = path(key)?;
            Frag::new(
                "TOTAL(CASE WHEN json_type(r.\"values\", ?) IN ('integer', 'real')
                            THEN json_extract(r.\"values\", ?) END)",
                vec![Sql::Text(p.clone()), Sql::Text(p)],
            )
        }
    })
}

impl Store {
    /// A mini app's Overview, as `spec` asks: every number with the date
    /// range and the picked group value applied, from SQL aggregates.
    pub fn record_summary(&self, app_id: &str, spec: &SummarySpec) -> Result<RecordSummary> {
        if spec.buckets.len() > MAX_BUCKETS + 1 {
            return Err(StoreError::Invalid("too many bars for one chart".into()));
        }
        // Records in the date range.
        let mut range = Frag::new("r.app_id = ?", vec![Sql::Text(app_id.into())]);
        if let Some(from) = spec.from {
            range.sql.push_str(" AND r.created_at >= ?");
            range.args.push(Sql::Integer(from));
        }
        if let Some(to) = spec.to {
            range.sql.push_str(" AND r.created_at < ?");
            range.args.push(Sql::Integer(to));
        }
        // …and with the picked value.
        let filter = match &spec.only {
            None => Frag::new(range.sql.clone(), range.args.clone()),
            Some((answer, value)) => {
                let is = answer_is(answer, value)?;
                let mut args = range.args.clone();
                args.extend(is.args);
                Frag::new(format!("{} AND {}", range.sql, is.sql), args)
            }
        };
        let sum = count_sum(spec.count_by.as_deref())?;
        let tx = self.conn.unchecked_transaction()?;

        let totals = {
            let mut args = vec![Sql::Integer(spec.today), Sql::Integer(spec.week)];
            args.extend(sum.args.clone());
            args.extend(filter.args.clone());
            tx.query_row(
                &format!(
                    "SELECT COUNT(*), TOTAL(r.created_at >= ?), TOTAL(r.created_at >= ?),
                            MAX(r.created_at), {}, TOTAL(r.status = 'confirmed'),
                            TOTAL(r.status = 'full'), TOTAL(r.status = 'waitlisted')
                     FROM mini_app_records r WHERE {}",
                    sum.sql, filter.sql
                ),
                params_from_iter(args),
                |row| {
                    Ok(SummaryTotals {
                        records: row.get(0)?,
                        today: row.get::<_, f64>(1)? as i64,
                        week: row.get::<_, f64>(2)? as i64,
                        latest_at: row.get(3)?,
                        count_sum: row.get(4)?,
                        confirmed: row.get::<_, f64>(5)? as i64,
                        full: row.get::<_, f64>(6)? as i64,
                        waitlisted: row.get::<_, f64>(7)? as i64,
                    })
                },
            )?
        };

        let mut series: Vec<SummaryBucket> = spec
            .buckets
            .windows(2)
            .map(|w| SummaryBucket {
                start: w[0],
                end: w[1],
                ..Default::default()
            })
            .collect();
        if !series.is_empty() {
            let mut args = vec![Sql::Text(serde_json::to_string(&spec.buckets)?)];
            args.extend(filter.args.clone());
            let mut stmt = tx.prepare(&format!(
                "WITH b AS (SELECT key AS i, value AS lo, lead(value) OVER (ORDER BY key) AS hi
                            FROM json_each(?))
                 SELECT b.i, r.source, COUNT(*)
                 FROM b JOIN mini_app_records r ON r.created_at >= b.lo AND r.created_at < b.hi
                 WHERE b.hi IS NOT NULL AND {}
                 GROUP BY b.i, r.source",
                filter.sql
            ))?;
            let rows = stmt.query_map(params_from_iter(args), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (i, source, n) = row?;
                let Some(bar) = usize::try_from(i).ok().and_then(|i| series.get_mut(i)) else {
                    continue;
                };
                match source.as_str() {
                    "practice" => bar.practice += n,
                    "workflow" => bar.workflow += n,
                    "import" => bar.import += n,
                    _ => bar.page += n,
                }
            }
        }

        let mut breakdowns = Vec::new();
        for answer in &spec.breakdowns {
            let rows = per_value(answer, &filter)?;
            let mut stmt = tx.prepare(&format!(
                "SELECT v, COUNT(*) FROM ({}) GROUP BY v ORDER BY v = '', COUNT(*) DESC, v",
                rows.sql
            ))?;
            let counts = stmt
                .query_map(params_from_iter(rows.args), |row| {
                    Ok(ValueCount {
                        value: row.get(0)?,
                        count: row.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            breakdowns.push(counts);
        }

        let mut groups = Vec::new();
        if let Some(answer) = &spec.group_by {
            let rows = per_value(answer, &range)?;
            let mut args = sum.args.clone();
            args.extend(rows.args);
            let mut stmt = tx.prepare(&format!(
                "SELECT v, COUNT(*), {}, TOTAL(r.status = 'confirmed'), TOTAL(r.status = 'full')
                 FROM ({}) r GROUP BY v ORDER BY v = '', COUNT(*) DESC, v",
                sum.sql, rows.sql
            ))?;
            groups = stmt
                .query_map(params_from_iter(args), |row| {
                    Ok(GroupCount {
                        value: row.get(0)?,
                        records: row.get(1)?,
                        count_sum: row.get(2)?,
                        confirmed: row.get::<_, f64>(3)? as i64,
                        full: row.get::<_, f64>(4)? as i64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
        }

        let events = {
            let mut args = sum.args.clone();
            args.extend(filter.args.clone());
            let mut stmt = tx.prepare(&format!(
                "SELECT r.event_id, COUNT(*), TOTAL(r.status = 'confirmed'),
                        TOTAL(r.status = 'full' AND r.reason = 'no_seats'),
                        TOTAL(r.status = 'full' AND r.reason = 'closed'), {},
                        TOTAL(r.status = 'waitlisted')
                 FROM mini_app_records r
                 WHERE r.event_id IS NOT NULL AND {}
                 GROUP BY r.event_id ORDER BY COUNT(*) DESC, r.event_id",
                sum.sql, filter.sql
            ))?;
            stmt.query_map(params_from_iter(args), |row| {
                Ok(EventCount {
                    event_id: row.get(0)?,
                    records: row.get(1)?,
                    confirmed: row.get::<_, f64>(2)? as i64,
                    no_seats: row.get::<_, f64>(3)? as i64,
                    closed: row.get::<_, f64>(4)? as i64,
                    count_sum: row.get(5)?,
                    waitlisted: row.get::<_, f64>(6)? as i64,
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        };

        let latest = {
            let mut args = filter.args.clone();
            args.push(Sql::Integer(spec.latest.into()));
            let mut stmt = tx.prepare(&format!(
                "SELECT r.id, r.app_id, r.revision, r.\"values\", r.source, r.source_run,
                        r.confirmation, r.event_id, r.status, r.reason, r.seats, r.created_at, r.person_id
                 FROM mini_app_records r WHERE {}
                 ORDER BY r.created_at DESC, r.rowid DESC LIMIT ?",
                filter.sql
            ))?;
            stmt.query_map(params_from_iter(args), crate::mini_apps::record_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .collect::<Result<Vec<_>>>()?
        };

        Ok(RecordSummary {
            totals,
            series,
            breakdowns,
            groups,
            events,
            latest,
        })
    }

    /// An event's records per mini app, most first: its own page's view of
    /// every form that fills its seats.
    pub fn event_apps(&self, event_id: &str) -> Result<Vec<EventAppCount>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT r.app_id, COALESCE(a.name, ''), COUNT(*), TOTAL(r.status = 'confirmed'),
                    TOTAL(r.status = 'full' AND r.reason = 'no_seats'),
                    TOTAL(r.status = 'full' AND r.reason = 'closed'), TOTAL(r.seats),
                    TOTAL(r.status = 'waitlisted')
             FROM mini_app_records r LEFT JOIN mini_apps a ON a.id = r.app_id
             WHERE r.event_id = ?1
             GROUP BY r.app_id ORDER BY COUNT(*) DESC, a.name",
        )?;
        let rows = stmt.query_map([event_id], |row| {
            Ok(EventAppCount {
                app_id: row.get(0)?,
                app_name: row.get(1)?,
                records: row.get(2)?,
                confirmed: row.get::<_, f64>(3)? as i64,
                no_seats: row.get::<_, f64>(4)? as i64,
                closed: row.get::<_, f64>(5)? as i64,
                seats: row.get::<_, f64>(6)? as i64,
                waitlisted: row.get::<_, f64>(7)? as i64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventLink, EventMode, EventRow};
    use crate::mini_apps::{MiniApp, MiniAppSettings, NewRecord, RecordSource};
    use crate::now_ms;
    use serde_json::{Map, Value, json};

    const DAY: i64 = 86_400_000;

    fn fields() -> Value {
        json!([
            { "label": "Name", "name": "name", "type": "text", "required": true },
            { "label": "Guests", "name": "guests", "type": "number" },
            { "label": "Meal", "name": "meal", "type": "select", "options": "Fish\nVeg" },
            { "label": "Days", "name": "days", "type": "multiple", "options": "Fri\nSat" },
            { "label": "Parking", "name": "parking", "type": "checkbox" },
            { "label": "Event", "name": "event", "type": "event", "required": true }
        ])
    }

    /// Keeps the revision's keys and nothing else; no checks.
    fn check(
        fields: &Value,
        values: &Map<String, Value>,
    ) -> std::result::Result<Map<String, Value>, String> {
        let mut out = Map::new();
        for f in fields.as_array().unwrap() {
            let key = f["name"].as_str().unwrap();
            out.insert(key.into(), values.get(key).cloned().unwrap_or(Value::Null));
        }
        Ok(out)
    }

    fn event(store: &Store, name: &str, quota: Option<i64>) -> crate::events::Event {
        let now = now_ms();
        store
            .save_event(&EventRow {
                name: name.into(),
                starts: "2099-01-12T19:00".into(),
                ends: "2099-01-12T23:00".into(),
                time_zone: "UTC".into(),
                starts_at: now + 1_000 * DAY,
                ends_at: now + 1_001 * DAY,
                quota,
                seats_by: Some("guests".into()),
                ..Default::default()
            })
            .unwrap()
    }

    fn app(store: &Store, ids: &[&str]) -> MiniApp {
        store
            .create_mini_app(
                "Gala RSVP",
                "",
                &fields(),
                &MiniAppSettings {
                    event: EventLink {
                        mode: EventMode::GuestPicks,
                        event_ids: ids.iter().map(|s| s.to_string()).collect(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
            .unwrap()
    }

    fn add(store: &Store, app: &MiniApp, at: i64, source: RecordSource, values: Value) {
        store
            .import_record(
                NewRecord {
                    app_id: &app.id,
                    revision: app.revision,
                    values: values.as_object().unwrap(),
                    source,
                    source_run: None,
                    source_workflow: None,
                },
                &check,
                at,
            )
            .unwrap();
    }

    fn field(key: &str, kind: AnswerKind) -> Answer {
        Answer::Field {
            key: key.into(),
            kind,
        }
    }

    /// Six records, hand-counted below:
    ///
    /// | # | day | source   | guests | meal | days    | parking | event    |
    /// |---|-----|----------|--------|------|---------|---------|----------|
    /// | 1 | -40 | page     | 2      | Fish | Fri,Sat | yes     | Gala     |
    /// | 2 | -10 | workflow | 1      | Veg  | Fri     | no      | Gala     |
    /// | 3 | -5  | page     | 3      |      |         | no      | Workshop |
    /// | 4 | -2  | workflow |        | Fish | Sat     | yes     | Workshop |
    /// | 5 | -1  | page     | 4      | Fish |         | no      | Gala     | (full: quota 4)
    /// | 6 | 0   | page     | 1      | Veg  | Sat     | no      | Workshop |
    fn fixture() -> (Store, MiniApp, String, String, i64) {
        let store = Store::open_in_memory().unwrap();
        let gala = event(&store, "Gala Night", Some(4));
        let workshop = event(&store, "Workshop", None);
        let app = app(&store, &[&gala.id, &workshop.id]);
        let today = now_ms() - 60_000;
        let rows = [
            (
                -40,
                RecordSource::Page,
                json!(2),
                json!("Fish"),
                json!(["Fri", "Sat"]),
                true,
                "Gala Night",
            ),
            (
                -10,
                RecordSource::Workflow,
                json!(1),
                json!("Veg"),
                json!(["Fri"]),
                false,
                "Gala Night",
            ),
            (
                -5,
                RecordSource::Page,
                json!(3),
                Value::Null,
                json!([]),
                false,
                "Workshop",
            ),
            (
                -2,
                RecordSource::Workflow,
                Value::Null,
                json!("Fish"),
                json!(["Sat"]),
                true,
                "Workshop",
            ),
            (
                -1,
                RecordSource::Page,
                json!(4),
                json!("Fish"),
                json!([]),
                false,
                "Gala Night",
            ),
            (
                0,
                RecordSource::Page,
                json!(1),
                json!("Veg"),
                json!(["Sat"]),
                false,
                "Workshop",
            ),
        ];
        for (day, source, guests, meal, days, parking, ev) in rows {
            add(
                &store,
                &app,
                today + day * DAY,
                source,
                json!({ "name": "Ada", "guests": guests, "meal": meal, "days": days,
                        "parking": parking, "event": ev }),
            );
        }
        (store, app, gala.id, workshop.id, today)
    }

    fn spec(today: i64) -> SummarySpec {
        SummarySpec {
            today: today - 1_000,
            week: today - 6 * DAY - 1_000,
            count_by: Some("guests".into()),
            breakdowns: vec![
                field("meal", AnswerKind::Single),
                field("days", AnswerKind::Multiple),
                field("parking", AnswerKind::Checkbox),
                Answer::Event,
            ],
            group_by: Some(Answer::Event),
            latest: 10,
            ..Default::default()
        }
    }

    fn counts(list: &[ValueCount]) -> Vec<(&str, i64)> {
        list.iter().map(|v| (v.value.as_str(), v.count)).collect()
    }

    #[test]
    fn totals_and_breakdowns_match_a_hand_count() {
        let (store, app, gala, workshop, today) = fixture();
        let s = store.record_summary(&app.id, &spec(today)).unwrap();
        let t = &s.totals;
        assert_eq!((t.records, t.today, t.week), (6, 1, 4));
        assert_eq!(
            t.count_sum,
            Some(11.0),
            "2+1+3+4+1; an empty Guests adds nothing"
        );
        assert_eq!(
            (t.confirmed, t.full),
            (5, 1),
            "the 4-guest Gala RSVP found 1 seat left"
        );
        assert_eq!(t.latest_at, Some(today));

        assert_eq!(counts(&s.breakdowns[0]), [("Fish", 3), ("Veg", 2), ("", 1)]);
        // Multiple choice counts each tick; two records ticked nothing.
        assert_eq!(counts(&s.breakdowns[1]), [("Sat", 3), ("Fri", 2), ("", 2)]);
        assert_eq!(counts(&s.breakdowns[2]), [("No", 4), ("Yes", 2)]);
        let mut by_event = counts(&s.breakdowns[3]);
        by_event.sort();
        let mut want = vec![(gala.as_str(), 3), (workshop.as_str(), 3)];
        want.sort();
        assert_eq!(by_event, want);

        let g = s.groups.iter().find(|g| g.value == gala).unwrap();
        assert_eq!(
            (g.records, g.count_sum, g.confirmed, g.full),
            (3, Some(7.0), 2, 1)
        );
        let ev = s.events.iter().find(|e| e.event_id == gala).unwrap();
        assert_eq!(
            (ev.records, ev.confirmed, ev.no_seats, ev.closed),
            (3, 2, 1, 0)
        );
        assert_eq!(s.latest.len(), 6);
        assert_eq!(s.latest[0].created_at, today, "newest first");
    }

    #[test]
    fn picking_a_group_value_changes_every_number_but_the_groups() {
        let (store, app, _gala, workshop, today) = fixture();
        let s = store
            .record_summary(
                &app.id,
                &SummarySpec {
                    only: Some((Answer::Event, workshop.clone())),
                    ..spec(today)
                },
            )
            .unwrap();
        assert_eq!((s.totals.records, s.totals.today, s.totals.week), (3, 1, 3));
        assert_eq!(s.totals.count_sum, Some(4.0));
        assert_eq!(counts(&s.breakdowns[0]), [("Fish", 1), ("Veg", 1), ("", 1)]);
        assert_eq!(s.groups.len(), 2, "the picker still lists every event");
        assert_eq!(s.latest.len(), 3);

        // A Multiple choice option, and "No answer" of one.
        let sat = store
            .record_summary(
                &app.id,
                &SummarySpec {
                    only: Some((field("days", AnswerKind::Multiple), "Sat".into())),
                    ..spec(today)
                },
            )
            .unwrap();
        assert_eq!(sat.totals.records, 3);
        let none = store
            .record_summary(
                &app.id,
                &SummarySpec {
                    only: Some((field("meal", AnswerKind::Single), String::new())),
                    ..spec(today)
                },
            )
            .unwrap();
        assert_eq!(none.totals.records, 1);
    }

    #[test]
    fn the_date_range_and_the_chart_split_by_source() {
        let (store, app, _, _, today) = fixture();
        // Last week only: the records from day -5 on.
        let from = today - 6 * DAY;
        let buckets: Vec<i64> = (0..=7).map(|i| from + i * DAY).collect();
        let s = store
            .record_summary(
                &app.id,
                &SummarySpec {
                    from: Some(from),
                    to: Some(from + 7 * DAY),
                    buckets: buckets.clone(),
                    ..spec(today)
                },
            )
            .unwrap();
        assert_eq!(s.totals.records, 4);
        assert_eq!(s.series.len(), 7);
        let total: i64 = s
            .series
            .iter()
            .map(|b| b.page + b.workflow + b.import)
            .sum();
        assert_eq!(total, 4, "every record in range lands in one bar");
        assert_eq!(s.series.iter().map(|b| b.workflow).sum::<i64>(), 1);
        assert_eq!(s.series[6].page, 1, "today's record is in the last bar");
        assert_eq!(
            (s.series[0].start, s.series[6].end),
            (buckets[0], buckets[7])
        );
    }

    #[test]
    fn an_events_page_counts_every_mini_app_linked_to_it() {
        let (store, app, gala, _, today) = fixture();
        let other = store
            .create_mini_app("Email intake", "", &fields(), &app.settings)
            .unwrap();
        add(
            &store,
            &other,
            today,
            RecordSource::Workflow,
            json!({ "name": "Bo", "guests": 2, "event": "Gala Night" }),
        );
        let apps = store.event_apps(&gala).unwrap();
        assert_eq!(apps.len(), 2);
        assert_eq!(
            (
                apps[0].app_name.as_str(),
                apps[0].records,
                apps[0].confirmed,
                apps[0].no_seats,
                apps[0].seats
            ),
            ("Gala RSVP", 3, 2, 1, 3)
        );
        assert_eq!(
            (apps[1].records, apps[1].no_seats),
            (1, 1),
            "one seat was left, not two"
        );
    }

    #[test]
    fn imports_cant_arrive_in_the_future() {
        let (store, app, ..) = fixture();
        let err = store
            .import_record(
                NewRecord {
                    app_id: &app.id,
                    revision: app.revision,
                    values: json!({ "name": "Ada", "event": "Workshop" })
                        .as_object()
                        .unwrap(),
                    source: RecordSource::Import,
                    source_run: None,
                    source_workflow: None,
                },
                &check,
                now_ms() + DAY,
            )
            .unwrap_err();
        assert!(err.to_string().contains("future"), "{err}");
    }
}
