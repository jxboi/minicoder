//! A mini app's **Overview** (docs/MINI-APPS-PLAN.md, Phase 1c): how many
//! have signed up, when, how they answered, and the seats left in each
//! linked event. Also `mini_app_import`, which adds records that arrived
//! earlier (source `import`).
//!
//! The store counts ([`flow_store::summary`]); this module decides what to
//! count from the app's fields and settings, works out the chart's days in
//! the organiser's time zone (so a day the clocks change is still one bar)
//! and puts labels on the numbers.

use chrono::{DateTime, Datelike, Duration, NaiveDate};
use chrono_tz::Tz;
use flow_nodes::nodes::form;
use flow_store::mini_apps::NewRecord;
use flow_store::summary::{Answer, AnswerKind, MAX_BUCKETS, SummarySpec};
pub use flow_store::summary::{EventAppCount, SummaryBucket, SummaryTotals};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::db::AppResult;
use crate::events::{self, Event, EventMode};
use crate::mini_apps::{MiniApp, MiniAppRecord, MiniApps, RecordSource, check};

/// **Group by**'s value for the event a record is for.
pub const GROUP_EVENT: &str = "@event";

/// The field types Overview counts per answer: Choice, Multiple choice,
/// Checkbox and Date.
const COUNTED: &[&str] = &["select", "multiple", "checkbox", "date"];

/// Newest records Overview lists.
const LATEST: u32 = 10;

/// What an Overview shows. Every number is for records received in
/// `[from, to)` (all of them when both are null).
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SummaryQuery {
    #[ts(type = "number | null")]
    pub from: Option<i64>,
    #[ts(type = "number | null")]
    pub to: Option<i64>,
    /// A field's key, `@event`, `""` for no grouping, or null for the
    /// default: the event when the app links events, else the first Choice
    /// or Date field.
    pub group_by: Option<String>,
    /// Only records with this answer to `group_by` (`""`: no answer).
    pub group_value: Option<String>,
    /// The organiser's IANA time zone, for days and "today"; empty is UTC.
    pub time_zone: String,
}

/// A field, or the event, by key and label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Counted {
    pub key: String,
    pub label: String,
}

/// How many gave one answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AnswerCount {
    /// The answer as stored (`""`: none; an event's id for the event).
    pub value: String,
    /// As shown: "No answer", "Yes", an event's name.
    pub label: String,
    #[ts(type = "number")]
    pub count: i64,
}

/// One field's answers, highest count first, "No answer" last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Breakdown {
    pub key: String,
    pub label: String,
    /// The field's type, or `event`.
    #[serde(rename = "type")]
    #[ts(rename = "type")]
    pub ty: String,
    /// A Multiple choice: a record counts once per ticked option, so the
    /// counts can add up to more than the records.
    pub multiple: bool,
    pub values: Vec<AnswerCount>,
}

/// One value of the **Group by** answer, with its own numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupRow {
    pub value: String,
    pub label: String,
    #[ts(type = "number")]
    pub records: i64,
    pub count_sum: Option<f64>,
    #[ts(type = "number")]
    pub confirmed: i64,
    #[ts(type = "number")]
    pub full: i64,
}

/// A linked event: its seats (across every mini app) and this app's
/// records for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EventSeats {
    pub event: Event,
    #[ts(type = "number")]
    pub records: i64,
    #[ts(type = "number")]
    pub confirmed: i64,
    /// Arrived when it was full: the people the workflow told so.
    #[ts(type = "number")]
    pub no_seats: i64,
    /// Arrived when registration was closed.
    #[ts(type = "number")]
    pub closed: i64,
    pub count_sum: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChartUnit {
    Day,
    Week,
}

/// A mini app's Overview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MiniAppOverview {
    pub totals: SummaryTotals,
    /// The **Count** field summed in `totals.countSum`, if any.
    pub count_by: Option<Counted>,
    /// Records per day (per week past 90 days), by source; the last 30
    /// days when no range is set.
    pub series: Vec<SummaryBucket>,
    pub unit: ChartUnit,
    pub breakdowns: Vec<Breakdown>,
    /// What **Group by** can pick, and what it picked.
    pub group_options: Vec<Counted>,
    pub group_by: Option<Counted>,
    pub group_value: Option<String>,
    /// Per value of `group_by`, ignoring `group_value`.
    pub groups: Vec<GroupRow>,
    pub events: Vec<EventSeats>,
    /// The 10 newest records.
    pub latest: Vec<MiniAppRecord>,
}

/// One record to import: its answers and when it arrived (now if null).
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ImportRow {
    pub values: Map<String, Value>,
    #[ts(type = "number | null")]
    pub received_at: Option<i64>,
}

/// What an import added, and each row it refused with why.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RecordImport {
    pub added: Vec<MiniAppRecord>,
    /// `Row 3: Email: Enter an email address`.
    pub problems: Vec<String>,
}

/// The chart's bars for `[from, to)` in `tz`: each a local day (a week,
/// from Monday, past 90 days), the last 30 days when neither is set.
pub fn chart_buckets(
    tz: Tz,
    from: Option<i64>,
    to: Option<i64>,
    now: i64,
) -> (ChartUnit, Vec<i64>) {
    let day_of = |ms: i64| {
        DateTime::from_timestamp_millis(ms)
            .unwrap_or_default()
            .with_timezone(&tz)
            .date_naive()
    };
    let last = to.map_or_else(|| day_of(now), |t| day_of(t - 1));
    let mut first = from
        .map_or_else(|| last - Duration::days(29), day_of)
        .min(last);
    let (unit, step) = if (last - first).num_days() + 1 > 90 {
        first -= Duration::days(first.weekday().num_days_from_monday().into());
        (ChartUnit::Week, 7)
    } else {
        (ChartUnit::Day, 1)
    };
    let span = (last - first).num_days() / step + 1;
    if span > MAX_BUCKETS as i64 {
        first += Duration::days((span - MAX_BUCKETS as i64) * step);
    }
    let mut days: Vec<NaiveDate> = Vec::new();
    let mut d = first;
    while d <= last {
        days.push(d);
        d += Duration::days(step);
    }
    days.push(d);
    (
        unit,
        days.into_iter()
            .map(|d| events::day_start_ms(tz, d))
            .collect(),
    )
}

fn answer_for(key: &str, fields: &[form::FormField]) -> Option<(Answer, Counted, String)> {
    if key == GROUP_EVENT {
        return Some((
            Answer::Event,
            Counted {
                key: GROUP_EVENT.into(),
                label: "Event".into(),
            },
            "event".into(),
        ));
    }
    let f = fields
        .iter()
        .find(|f| f.name == key && COUNTED.contains(&f.ty.as_str()))?;
    let kind = match f.ty.as_str() {
        "multiple" => AnswerKind::Multiple,
        "checkbox" => AnswerKind::Checkbox,
        _ => AnswerKind::Single,
    };
    Some((
        Answer::Field {
            key: f.name.clone(),
            kind,
        },
        Counted {
            key: f.name.clone(),
            label: f.label.clone(),
        },
        f.ty.clone(),
    ))
}

/// The ids of the events an app's settings link.
fn linked_events(app: &MiniApp) -> Vec<String> {
    let link = &app.settings.event;
    match link.mode {
        EventMode::None => Vec::new(),
        EventMode::One => link.event_id.iter().cloned().collect(),
        EventMode::GuestPicks => link.event_ids.clone(),
    }
}

impl MiniApps {
    /// The Overview of app `id`: counted by the store, labelled here.
    pub async fn summary(&self, id: &str, query: SummaryQuery) -> AppResult<MiniAppOverview> {
        let tz = events::time_zone(&query.time_zone)?;
        let id = id.to_string();
        self.db
            .call(move |s| {
                let app = s.mini_app(&id)?;
                let fields = form::fields(&serde_json::json!({ "fields": app.fields }));
                let linked = linked_events(&app);
                let all_events = s.events()?;

                let mut options: Vec<(Answer, Counted, String)> = Vec::new();
                if !linked.is_empty() {
                    options.extend(answer_for(GROUP_EVENT, &fields));
                }
                for f in &fields {
                    options.extend(answer_for(&f.name, &fields));
                }
                let group = match query.group_by.as_deref() {
                    Some("") => None,
                    Some(key) => options.iter().find(|o| o.1.key == key).cloned(),
                    None => options
                        .iter()
                        .find(|o| o.2 == "event" || o.2 == "select" || o.2 == "date")
                        .cloned(),
                };
                let group_value = group.as_ref().and(query.group_value.clone());

                // The Count field: as set, else the linked events' seats.
                let number = |key: &str| {
                    fields
                        .iter()
                        .find(|f| f.name == key && f.ty == "number")
                        .map(|f| Counted {
                            key: f.name.clone(),
                            label: f.label.clone(),
                        })
                };
                let count_by = match app.settings.count_by.as_deref() {
                    Some(key) => number(key),
                    None => all_events
                        .iter()
                        .filter(|e| linked.contains(&e.id))
                        .find_map(|e| e.seats_by.as_deref().and_then(number)),
                };

                let now = chrono::Utc::now().timestamp_millis();
                let (unit, buckets) = chart_buckets(tz, query.from, query.to, now);
                let today = DateTime::from_timestamp_millis(now)
                    .unwrap_or_default()
                    .with_timezone(&tz)
                    .date_naive();
                let spec = SummarySpec {
                    from: query.from,
                    to: query.to,
                    only: group
                        .as_ref()
                        .zip(group_value.clone())
                        .map(|(g, v)| (g.0.clone(), v)),
                    group_by: group.as_ref().map(|g| g.0.clone()),
                    breakdowns: options.iter().map(|o| o.0.clone()).collect(),
                    count_by: count_by.as_ref().map(|c| c.key.clone()),
                    buckets,
                    today: events::day_start_ms(tz, today),
                    week: events::day_start_ms(tz, today - Duration::days(6)),
                    latest: LATEST,
                };
                let counted = s.record_summary(&id, &spec)?;

                let event_name = |id: &str| {
                    all_events
                        .iter()
                        .find(|e| e.id == id)
                        .map_or_else(|| "Deleted event".to_string(), |e| e.name.clone())
                };
                let label = |answer: &Answer, value: &str| match (answer, value) {
                    (_, "") => "No answer".to_string(),
                    (Answer::Event, id) => event_name(id),
                    (_, v) => v.to_string(),
                };
                let breakdowns = options
                    .iter()
                    .zip(counted.breakdowns)
                    .map(|((answer, field, ty), values)| Breakdown {
                        key: field.key.clone(),
                        label: field.label.clone(),
                        ty: ty.clone(),
                        multiple: ty == "multiple",
                        values: values
                            .into_iter()
                            .map(|v| AnswerCount {
                                label: label(answer, &v.value),
                                value: v.value,
                                count: v.count,
                            })
                            .collect(),
                    })
                    .collect();
                let groups = match &group {
                    None => Vec::new(),
                    Some((answer, ..)) => counted
                        .groups
                        .into_iter()
                        .map(|g| GroupRow {
                            label: label(answer, &g.value),
                            value: g.value,
                            records: g.records,
                            count_sum: g.count_sum,
                            confirmed: g.confirmed,
                            full: g.full,
                        })
                        .collect(),
                };

                // Every linked event, then any other its records name.
                let mut ids = linked.clone();
                for c in &counted.events {
                    if !ids.contains(&c.event_id) {
                        ids.push(c.event_id.clone());
                    }
                }
                let picked_event = matches!(group, Some((Answer::Event, ..)))
                    .then(|| group_value.clone())
                    .flatten();
                let events = ids
                    .iter()
                    .filter(|id| picked_event.as_ref().is_none_or(|p| p == *id))
                    .filter_map(|id| all_events.iter().find(|e| &e.id == id))
                    .map(|e| {
                        let c = counted.events.iter().find(|c| c.event_id == e.id);
                        EventSeats {
                            event: e.clone(),
                            records: c.map_or(0, |c| c.records),
                            confirmed: c.map_or(0, |c| c.confirmed),
                            no_seats: c.map_or(0, |c| c.no_seats),
                            closed: c.map_or(0, |c| c.closed),
                            count_sum: c.and_then(|c| c.count_sum),
                        }
                    })
                    .collect();

                Ok(MiniAppOverview {
                    totals: counted.totals,
                    count_by,
                    series: counted.series,
                    unit,
                    breakdowns,
                    group_options: options.iter().map(|o| o.1.clone()).collect(),
                    group_by: group.map(|g| g.1),
                    group_value,
                    groups,
                    events,
                    latest: counted.latest,
                })
            })
            .await
    }

    /// Adds records that arrived earlier, such as rows of a spreadsheet,
    /// with source `import`: each checked, seated and numbered like any
    /// other, as of when it arrived. Rows that fail are skipped and listed.
    pub async fn import(&self, id: &str, rows: Vec<ImportRow>) -> AppResult<RecordImport> {
        let id = id.to_string();
        self.db
            .call(move |s| {
                let revision = s.mini_app_revision(&id, None)?.revision;
                let mut report = RecordImport::default();
                let mut rows = rows;
                // Oldest first, so In order numbers follow arrival.
                rows.sort_by_key(|r| r.received_at.unwrap_or(i64::MAX));
                for (i, row) in rows.iter().enumerate() {
                    let record = NewRecord {
                        app_id: &id,
                        revision,
                        values: &row.values,
                        source: RecordSource::Import,
                        source_run: None,
                        source_workflow: None,
                    };
                    let at = row
                        .received_at
                        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                    match s.import_record(record, &check, at) {
                        Ok(r) => report.added.push(r),
                        Err(flow_store::StoreError::Invalid(e)) => {
                            report.problems.push(format!("Row {}: {e}", i + 1))
                        }
                        Err(e) => return Err(e),
                    }
                }
                Ok(report)
            })
            .await
    }

    /// An event's records per mini app, for its page in **Events**.
    pub async fn event_apps(&self, event_id: &str) -> AppResult<Vec<EventAppCount>> {
        let event_id = event_id.to_string();
        self.db.call(move |s| s.event_apps(&event_id)).await
    }
}

/// Finds `wanted` among `(id, name)` pairs: by id, else by name with case
/// ignored. Unknown or ambiguous is refused in words.
fn pick<'a>(what: &str, wanted: &str, all: &'a [(String, String)]) -> Result<&'a str, String> {
    if let Some((id, _)) = all.iter().find(|(id, _)| id == wanted) {
        return Ok(id);
    }
    let named: Vec<_> = all
        .iter()
        .filter(|(_, n)| n.trim().eq_ignore_ascii_case(wanted))
        .collect();
    match named.as_slice() {
        [(id, _)] => Ok(id),
        [] => Err(format!("No {what} called “{wanted}”")),
        _ => Err(format!(
            "{} {what}s are called “{wanted}”; use its id",
            named.len()
        )),
    }
}

fn seats_text(e: &Event) -> String {
    match e.quota {
        Some(q) => format!("{} of {q} seats", e.seats_taken),
        None => format!("{} seats taken", e.seats_taken),
    }
}

fn event_json(e: &Event) -> Value {
    let mut v = events::template_values(e);
    v["quota"] = serde_json::json!(e.quota);
    v["seats_taken"] = serde_json::json!(e.seats_taken);
    v["open"] = serde_json::json!(e.open);
    v
}

impl MiniApps {
    /// **Mini app summary**'s answer; [`flow_nodes::MiniAppData::summary`]
    /// (implemented in `mini_apps.rs`) calls it.
    pub(crate) async fn node_summary(&self, app: &str, event: &str) -> Result<Value, String> {
        use serde_json::json;
        let all = self.list().await.map_err(|e| e.to_string())?;
        let apps: Vec<(String, String)> =
            all.iter().map(|a| (a.id.clone(), a.name.clone())).collect();
        if !event.is_empty() {
            let list = self
                .db
                .call(|s| s.events())
                .await
                .map_err(|e| e.to_string())?;
            let pairs: Vec<(String, String)> = list
                .iter()
                .map(|e| (e.id.clone(), e.name.clone()))
                .collect();
            let id = pick("event", event, &pairs)?.to_string();
            let e = list
                .iter()
                .find(|x| x.id == id)
                .cloned()
                .ok_or("event not found")?;
            let tz = events::time_zone(&e.time_zone).unwrap_or(Tz::UTC);
            let per_app = self.event_apps(&id).await.map_err(|e| e.to_string())?;
            let (mut records, mut today, mut week) = (0, 0, 0);
            let (mut confirmed, mut no_seats, mut closed) = (0, 0, 0);
            for a in &per_app {
                let o = self
                    .summary(
                        &a.app_id,
                        SummaryQuery {
                            group_by: Some(GROUP_EVENT.into()),
                            group_value: Some(id.clone()),
                            time_zone: tz.name().into(),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                // An app that no longer links the event can't group by it:
                // fall back to its per-app counts.
                if o.group_value.is_some() {
                    records += o.totals.records;
                    today += o.totals.today;
                    week += o.totals.week;
                } else {
                    records += a.records;
                }
                confirmed += a.confirmed;
                no_seats += a.no_seats;
                closed += a.closed;
            }
            let text = format!(
                "{}: {today} new today, {records} in all, {}{}",
                e.name,
                seats_text(&e),
                if no_seats + closed > 0 {
                    format!(", {} arrived full or closed", no_seats + closed)
                } else {
                    String::new()
                }
            );
            return Ok(json!({
                "event": event_json(&e),
                "records": records,
                "today": today,
                "week": week,
                "confirmed": confirmed,
                "noSeats": no_seats,
                "closed": closed,
                "apps": per_app.iter().map(|a| json!({ "id": a.app_id, "name": a.app_name, "records": a.records })).collect::<Vec<_>>(),
                "text": text,
            }));
        }
        let id = pick("mini app", app, &apps)?.to_string();
        let name = apps
            .iter()
            .find(|a| a.0 == id)
            .map(|a| a.1.clone())
            .unwrap_or_default();
        // Days in the first linked event's time zone, else UTC.
        let linked = linked_events(&self.get(&id).await.map_err(|e| e.to_string())?);
        let tz_name = match linked.first() {
            Some(e) => self
                .db
                .call({
                    let e = e.clone();
                    move |s| s.event(&e)
                })
                .await
                .map(|e| e.time_zone)
                .unwrap_or_default(),
            None => String::new(),
        };
        let o = self
            .summary(
                &id,
                SummaryQuery {
                    group_by: Some(String::new()),
                    time_zone: tz_name,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        let t = &o.totals;
        let count = o
            .count_by
            .as_ref()
            .zip(t.count_sum)
            .map(|(c, sum)| json!({ "key": c.key, "label": c.label, "sum": sum }));
        let mut text = format!(
            "{name}: {} new today, {} in the last 7 days, {} in all",
            t.today, t.week, t.records
        );
        if let Some((c, sum)) = o.count_by.as_ref().zip(t.count_sum) {
            text.push_str(&format!(" ({sum} {})", c.label.to_lowercase()));
        }
        for e in &o.events {
            text.push_str(&format!(". {}: {}", e.event.name, seats_text(&e.event)));
        }
        Ok(json!({
            "app": { "id": id, "name": name },
            "records": t.records,
            "today": t.today,
            "week": t.week,
            "latestAt": t.latest_at,
            "count": count,
            "confirmed": t.confirmed,
            "full": t.full,
            "events": o.events.iter().map(|e| {
                let mut v = event_json(&e.event);
                v["records"] = json!(e.records);
                v["no_seats"] = json!(e.no_seats);
                v["closed_records"] = json!(e.closed);
                v
            }).collect::<Vec<_>>(),
            "text": text,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(tz: Tz, text: &str) -> i64 {
        events::local_ms(
            tz,
            chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M").unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn days_follow_the_clocks_across_a_change() {
        let ny = events::time_zone("America/New_York").unwrap();
        // 6–9 Mar 2026: the clocks go forward on the 8th.
        let from = ms(ny, "2026-03-06T00:00");
        let to = ms(ny, "2026-03-10T00:00");
        let (unit, b) = chart_buckets(ny, Some(from), Some(to), to);
        assert_eq!(unit, ChartUnit::Day);
        let hours: Vec<i64> = b.windows(2).map(|w| (w[1] - w[0]) / 3_600_000).collect();
        assert_eq!(hours, [24, 24, 23, 24], "the 8th is 23 hours");
        assert_eq!(b[2], ms(ny, "2026-03-08T00:00"));
        assert_eq!(*b.last().unwrap(), to);

        // And 25 hours when they go back on 1 Nov.
        let (_, b) = chart_buckets(
            ny,
            Some(ms(ny, "2026-11-01T00:00")),
            Some(ms(ny, "2026-11-02T00:00")),
            0,
        );
        assert_eq!(b[1] - b[0], 25 * 3_600_000);
    }

    #[test]
    fn the_last_30_days_by_default_and_weeks_past_90() {
        let utc = Tz::UTC;
        let now = ms(utc, "2026-12-07T15:00");
        let (unit, b) = chart_buckets(utc, None, None, now);
        assert_eq!((unit, b.len()), (ChartUnit::Day, 31));
        assert_eq!(b[29], ms(utc, "2026-12-07T00:00"), "today is the last bar");

        let (unit, b) = chart_buckets(utc, Some(ms(utc, "2026-01-01T00:00")), None, now);
        assert_eq!(unit, ChartUnit::Week);
        assert_eq!(b[0], ms(utc, "2025-12-29T00:00"), "weeks start on Monday");
        assert!(b.windows(2).all(|w| w[1] - w[0] == 7 * 86_400_000));
        assert!(*b.last().unwrap() > now);
    }
}
