//! MINI-APPS-PLAN Phase 1c: the Overview, through the services every
//! adapter uses. The release check: 60 sample records over 45 days for
//! two events with a quota of 150, 10 of them from a workflow, with a
//! Guests field. Totals, today and 7-day counts, guests per event and the
//! split by source all match a count made here by hand; grouping by event
//! changes every number; a full event shows 150 of 150 with the RSVPs
//! after it counted as full; and last week's numbers match the CSV.

mod common;

use std::sync::Arc;

use chrono::{Duration, Utc};
use common::*;
use flow_app::events::{EventDraft, EventLink, EventMode};
use flow_app::mini_apps::{MiniAppDraft, MiniAppSettings, RecordQuery, RecordSource};
use flow_app::overview::{ChartUnit, GROUP_EVENT, ImportRow, SummaryQuery};
use flow_nodes::MiniAppData;
use serde_json::{Map, Value, json};

const DAY: i64 = 86_400_000;

fn values(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn event(name: &str) -> EventDraft {
    let at = Utc::now() + Duration::days(60);
    EventDraft {
        name: name.into(),
        starts: format!("{}T19:00", at.format("%Y-%m-%d")),
        ends: format!("{}T23:00", at.format("%Y-%m-%d")),
        time_zone: "UTC".into(),
        quota: Some(150),
        seats_by: Some("guests".into()),
        ..Default::default()
    }
}

fn fields() -> Value {
    json!([
        { "label": "Name", "name": "name", "type": "text", "required": true },
        { "label": "Guests", "name": "guests", "type": "number", "required": true },
        { "label": "Meal", "name": "meal", "type": "select", "options": "Fish\nVeg" },
        { "label": "Dietary needs", "name": "diet", "type": "multiple", "options": "Nuts\nGluten\nDairy" },
        { "label": "Event", "name": "event", "type": "event", "required": true }
    ])
}

/// One sample record: who, how many, which event, and how long ago.
struct Sample {
    ago: i64,
    guests: i64,
    gala: bool,
    workflow: bool,
}

#[test]
fn overview_release_check() {
    let dir = scratch("overview");
    let host = Arc::new(Host::default());
    session(async || {
        let app = services(&dir.join("minicoder.db"), host.clone());
        let gala = app.events.save(event("Gala Night")).await.unwrap();
        let workshop = app.events.save(event("Workshop")).await.unwrap();
        let rsvp = app
            .mini_apps
            .save(MiniAppDraft {
                name: "Gala RSVP".into(),
                fields: fields(),
                settings: MiniAppSettings {
                    event: EventLink {
                        mode: EventMode::GuestPicks,
                        event_ids: vec![gala.id.clone(), workshop.id.clone()],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        let apps = &app.mini_apps;
        let now = Utc::now().timestamp_millis();
        let midnight = now - now.rem_euclid(DAY);
        // Anchor imported samples to UTC noon today so their day buckets don't
        // shift across UTC midnight or late-evening CI runs.
        let import_base = midnight + 12 * 3_600_000;

        // 50 imported over 45 days, and 10 from a workflow today.
        let mut samples: Vec<Sample> = (0..50)
            .map(|i| Sample {
                ago: 45 * DAY - i * (45 * DAY / 50) - 3_600_000,
                guests: 1 + i % 4,
                gala: i % 2 == 0,
                workflow: false,
            })
            .collect();
        samples.extend((0..10).map(|i| Sample {
            ago: 0,
            guests: 2,
            gala: i % 2 == 0,
            workflow: true,
        }));
        let received_at = |s: &Sample| if s.workflow { now } else { import_base - s.ago };
        let name = |s: &Sample| if s.gala { "Gala Night" } else { "Workshop" };
        let report = apps
            .import(
                &rsvp.id,
                samples
                    .iter()
                    .filter(|s| !s.workflow)
                    .enumerate()
                    .map(|(i, s)| ImportRow {
                        values: values(json!({
                            "name": format!("Guest {i}"),
                            "guests": s.guests,
                            "meal": if i % 3 == 0 { json!(null) } else if i % 3 == 1 { json!("Fish") } else { json!("Veg") },
                            "diet": if i % 5 == 0 { json!(["Nuts", "Dairy"]) } else { json!([]) },
                            "event": name(s),
                        })),
                        received_at: Some(received_at(s)),
                    })
                    .collect(),
            )
            .await
            .unwrap();
        assert_eq!((report.added.len(), report.problems.len()), (50, 0));
        for (i, s) in samples.iter().filter(|s| s.workflow).enumerate() {
            apps.add(
                &rsvp.id,
                None,
                values(
                    json!({ "name": format!("Emailer {i}"), "guests": s.guests, "event": name(s) }),
                ),
                RecordSource::Workflow,
                Some(format!("run-{i}")),
            )
            .await
            .unwrap();
        }

        // The hand count.
        let today = samples
            .iter()
            .filter(|s| received_at(s) >= midnight)
            .count() as i64;
        let week = samples
            .iter()
            .filter(|s| received_at(s) >= midnight - 6 * DAY)
            .count() as i64;
        let guests = |gala: bool| {
            samples
                .iter()
                .filter(|s| s.gala == gala)
                .map(|s| s.guests)
                .sum::<i64>() as f64
        };
        let utc = SummaryQuery {
            time_zone: "UTC".into(),
            ..Default::default()
        };

        let o = apps.summary(&rsvp.id, utc.clone()).await.unwrap();
        assert_eq!(
            (o.totals.records, o.totals.today, o.totals.week),
            (60, today, week)
        );
        assert_eq!((today, week), (10, 17), "the sample's own shape");
        assert_eq!(o.totals.count_sum, Some(guests(true) + guests(false)));
        assert_eq!(
            o.count_by.as_ref().unwrap().label,
            "Guests",
            "the events' seats field"
        );
        assert_eq!(
            o.group_by.as_ref().unwrap().key,
            GROUP_EVENT,
            "grouped by event by default"
        );
        let group = |id: &str| o.groups.iter().find(|g| g.value == id).unwrap();
        assert_eq!(
            group(&gala.id).count_sum,
            Some(guests(true)),
            "guests summed per event"
        );
        assert_eq!(group(&workshop.id).count_sum, Some(guests(false)));
        assert_eq!(group(&gala.id).label, "Gala Night");
        // The chart: the last 30 days, by source.
        assert_eq!((o.unit, o.series.len()), (ChartUnit::Day, 30));
        let workflow: i64 = o.series.iter().map(|b| b.workflow).sum();
        let import: i64 = o.series.iter().map(|b| b.import).sum();
        let in_30 = samples
            .iter()
            .filter(|s| !s.workflow && received_at(s) >= midnight - 29 * DAY)
            .count() as i64;
        assert_eq!((workflow, import), (10, in_30));
        assert_eq!(o.series.last().unwrap().workflow, 10, "today's bar");
        assert_eq!(o.latest.len(), 10);
        let meal = o.breakdowns.iter().find(|b| b.key == "meal").unwrap();
        assert_eq!(meal.values.last().unwrap().label, "No answer");
        assert_eq!(meal.values.iter().map(|v| v.count).sum::<i64>(), 60);
        let diet = o.breakdowns.iter().find(|b| b.key == "diet").unwrap();
        assert!(diet.multiple);
        assert_eq!(
            diet.values
                .iter()
                .map(|v| (v.label.as_str(), v.count))
                .collect::<Vec<_>>(),
            [("Dairy", 10), ("Nuts", 10), ("No answer", 50)]
        );

        // Grouping by event changes every number.
        let g = apps
            .summary(
                &rsvp.id,
                SummaryQuery {
                    group_value: Some(gala.id.clone()),
                    ..utc.clone()
                },
            )
            .await
            .unwrap();
        let galas = samples.iter().filter(|s| s.gala).count() as i64;
        assert_eq!(
            (g.totals.records, g.totals.count_sum),
            (galas, Some(guests(true)))
        );
        assert_eq!(g.totals.today, 5);
        assert_eq!(g.series.iter().map(|b| b.workflow).sum::<i64>(), 5);
        assert_eq!(g.events.len(), 1);
        assert_eq!(g.latest.len(), 10);
        assert!(
            g.latest
                .iter()
                .all(|r| r.event_id.as_deref() == Some(gala.id.as_str()))
        );

        // Fill the Gala: 150 of 150, and the RSVP after it is full.
        let left = 150 - guests(true) as i64;
        apps.add(
            &rsvp.id,
            None,
            values(json!({ "name": "Big table", "guests": left, "event": "Gala Night" })),
            RecordSource::Workflow,
            None,
        )
        .await
        .unwrap();
        let late = apps
            .add(
                &rsvp.id,
                None,
                values(json!({ "name": "Too late", "guests": 1, "event": "Gala Night" })),
                RecordSource::Workflow,
                None,
            )
            .await
            .unwrap();
        assert_eq!(late.status.map(|s| s.as_str()), Some("full"));
        let o = apps.summary(&rsvp.id, utc.clone()).await.unwrap();
        let seats = o.events.iter().find(|e| e.event.id == gala.id).unwrap();
        assert_eq!(
            (
                seats.event.seats_taken,
                seats.event.quota,
                seats.event.seats_left
            ),
            (150, Some(150), Some(0))
        );
        assert_eq!((seats.no_seats, seats.closed), (1, 0));
        assert_eq!(o.totals.full, 1);

        // Last week, against a count of the CSV.
        let from = midnight - 6 * DAY;
        let to = midnight + DAY;
        let week = apps
            .summary(
                &rsvp.id,
                SummaryQuery {
                    from: Some(from),
                    to: Some(to),
                    group_by: Some(String::new()),
                    ..utc.clone()
                },
            )
            .await
            .unwrap();
        let csv = apps
            .records_csv(
                &rsvp.id,
                RecordQuery {
                    from: Some(from),
                    to: Some(to),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            week.totals.records,
            csv.trim_end().split("\r\n").count() as i64 - 1
        );
        assert_eq!(week.series.len(), 7);
        assert!(week.groups.is_empty(), "Group by: nothing");

        // The event's own page: every mini app linked to it.
        let intake = apps
            .save(MiniAppDraft {
                name: "Email intake".into(),
                fields: fields(),
                settings: rsvp.settings.clone(),
                ..Default::default()
            })
            .await
            .unwrap();
        apps.add(
            &intake.id,
            None,
            values(json!({ "name": "Wren", "guests": 1, "event": "Workshop" })),
            RecordSource::Workflow,
            None,
        )
        .await
        .unwrap();
        let per_app = apps.event_apps(&workshop.id).await.unwrap();
        assert_eq!(
            per_app
                .iter()
                .map(|a| a.app_name.as_str())
                .collect::<Vec<_>>(),
            ["Gala RSVP", "Email intake"]
        );

        // Mini app summary, for a workflow.
        let node: &dyn MiniAppData = apps;
        let s = node.summary("gala rsvp", "").await.unwrap();
        assert_eq!(
            (s["records"].clone(), s["today"].clone()),
            (json!(62), json!(12))
        );
        assert_eq!(s["count"]["label"], "Guests");
        assert!(
            s["text"]
                .as_str()
                .unwrap()
                .contains("Gala Night: 150 of 150 seats"),
            "{}",
            s["text"]
        );
        let e = node.summary("", "workshop").await.unwrap();
        assert_eq!(
            e["records"],
            json!(31),
            "25 imports, 5 from the workflow and Wren, across both apps"
        );
        assert_eq!(e["apps"].as_array().unwrap().len(), 2);
        assert_eq!(
            node.summary("Nope", "").await.unwrap_err(),
            "No mini app called “Nope”"
        );

        // An import from the future is refused, row by row.
        let r = apps
            .import(
                &rsvp.id,
                vec![ImportRow {
                    values: values(json!({ "name": "Soon", "guests": 1, "event": "Workshop" })),
                    received_at: Some(now + DAY),
                }],
            )
            .await
            .unwrap();
        assert_eq!(r.problems, ["Row 1: A record can't arrive in the future"]);
    });
}
