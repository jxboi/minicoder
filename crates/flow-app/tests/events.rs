//! MINI-APPS-PLAN Phase 1b: events and quotas, through the services every
//! adapter uses. The release check: *Gala Night* with 3 seats counted by
//! Guests and *Workshop* with no limit, both picked from *Gala RSVP*; the
//! last seat raced for by the app and the runner at once; a Workshop closed
//! by hand; registration that closed an hour ago; and events matched by
//! exact name, never guessed.

mod common;

use std::sync::Arc;

use chrono::{Duration, Utc};
use common::*;
use flow_app::events::{
    EventDraft, EventLink, EventMode, FullReason, RecordStatus, WhenFull, template_values,
};
use flow_app::mini_apps::{MiniApp, MiniAppDraft, MiniAppSettings, RecordSource, fill_thanks};
use serde_json::{Map, Value, json};

fn values(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

/// `days` from now, as a wall-clock time in UTC.
fn in_days(days: i64, hour: u32) -> String {
    let t = Utc::now() + Duration::days(days);
    format!("{}T{hour:02}:00", t.format("%Y-%m-%d"))
}

fn hours_ago(h: i64) -> String {
    (Utc::now() - Duration::hours(h))
        .format("%Y-%m-%dT%H:%M")
        .to_string()
}

fn event(name: &str, quota: Option<i64>, seats_by: Option<&str>) -> EventDraft {
    EventDraft {
        name: name.into(),
        location: "Raffles Hotel".into(),
        starts: in_days(30, 19),
        ends: in_days(30, 23),
        time_zone: "UTC".into(),
        quota,
        seats_by: seats_by.map(str::to_string),
        ..Default::default()
    }
}

fn rsvp_fields() -> Value {
    json!([
        { "label": "Name", "name": "name", "type": "text", "required": true },
        { "label": "Email", "name": "email", "type": "email", "required": true },
        { "label": "Guests", "name": "guests", "type": "number", "required": true },
        { "label": "Event", "name": "event", "type": "event", "required": true }
    ])
}

fn rsvp(name: &str, guests: i64, event: &str) -> Map<String, Value> {
    values(json!({
        "name": name,
        "email": format!("{}@example.com", name.to_lowercase()),
        "guests": guests,
        "event": event,
    }))
}

#[test]
fn events_and_quotas_release_check() {
    let dir = scratch("events");
    let path = dir.join("minicoder.db");
    let host = Arc::new(Host::default());

    session(async || {
        let app = services(&path, host.clone());
        let (apps, events) = (&app.mini_apps, &app.events);
        let gala = events
            .save(event("Gala Night", Some(3), Some("guests")))
            .await
            .unwrap();
        let workshop = events.save(event("Workshop", None, None)).await.unwrap();
        assert_eq!((gala.seats_left, gala.open), (Some(3), true));
        assert_eq!(workshop.seats_left, None);

        let form = apps
            .save(MiniAppDraft {
                name: "Gala RSVP".into(),
                fields: rsvp_fields(),
                settings: MiniAppSettings {
                    thanks: "You're {{status}} for {{event.name}} on {{event.starts}}, {{confirmation}}."
                        .into(),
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

        // RSVPs for 2 guests and then 1 fill the Gala.
        let ada = apps
            .submit(&form.id, rsvp("Ada", 2, "Gala Night"))
            .await
            .unwrap();
        assert_eq!(ada.record.status, Some(RecordStatus::Confirmed));
        assert_eq!(
            ada.message,
            format!(
                "You're confirmed for Gala Night on {}, {}.",
                template_values(ada.event.as_ref().unwrap())["starts"]
                    .as_str()
                    .unwrap(),
                ada.record.confirmation
            )
        );
        assert_eq!(ada.event.as_ref().unwrap().seats_left, Some(1));
        let bo = apps
            .submit(&form.id, rsvp("Bo", 1, &gala.id))
            .await
            .unwrap();
        assert_eq!(bo.record.seats, 1);
        assert!(events.get(&gala.id).await.unwrap().full());

        // The next is saved as full, and its page says so.
        let cy = apps
            .submit(&form.id, rsvp("Cy", 1, "Gala Night"))
            .await
            .unwrap();
        assert_eq!(
            (cy.record.status, cy.record.reason),
            (Some(RecordStatus::Full), Some(FullReason::NoSeats))
        );
        assert_eq!(cy.message, "Sorry, Gala Night is full");
        assert_eq!(apps.get(&form.id).await.unwrap().records, 3);

        // Free the last seat by deleting Bo, then two 1-guest RSVPs arrive
        // at the same moment from two writers on one database file: the
        // app, and the runner in its own process.
        apps.delete_record(&bo.record.id).await.unwrap();
        assert_eq!(events.get(&gala.id).await.unwrap().seats_left, Some(1));
        let runner = services(&path, host.clone());
        let (a, b) = tokio::join!(
            apps.submit(&form.id, rsvp("Dee", 1, "Gala Night")),
            runner.mini_apps.add(
                &form.id,
                None,
                rsvp("Eve", 1, "gala night"),
                RecordSource::Workflow,
                None
            )
        );
        let mut got = vec![
            a.unwrap().record.status.unwrap(),
            b.unwrap().status.unwrap(),
        ];
        got.sort_by_key(|s| s.as_str());
        assert_eq!(got, [RecordStatus::Confirmed, RecordStatus::Full]);
        let g = events.get(&gala.id).await.unwrap();
        assert_eq!((g.seats_taken, g.seats_left, g.records), (3, Some(0), 4));

        // Close the Workshop by hand: the next RSVP is full, reason closed.
        let mut closed = EventDraft::of(&workshop);
        closed.closed = true;
        assert!(!events.save(closed).await.unwrap().open);
        let fay = apps
            .submit(&form.id, rsvp("Fay", 1, "Workshop"))
            .await
            .unwrap();
        assert_eq!(
            (fay.record.status, fay.record.reason),
            (Some(RecordStatus::Full), Some(FullReason::Closed))
        );
        assert_eq!(fay.message, "Sorry, registration for Workshop is closed");

        // The Gala's registration closed an hour ago: it's no longer open,
        // so the page stops offering it.
        let mut early = EventDraft::of(&g);
        early.opens = Some(hours_ago(5));
        early.closes = Some(hours_ago(1));
        let g = events.save(early).await.unwrap();
        assert!(!g.open);
        let offered: Vec<String> = events
            .list()
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.open && form.settings.event.event_ids.contains(&e.id))
            .map(|e| e.name)
            .collect();
        assert!(offered.is_empty(), "{offered:?}");

        // The CSV says who got a seat.
        let csv = apps
            .records_csv(&form.id, Default::default())
            .await
            .unwrap();
        assert!(
            csv.starts_with(
                "Confirmation,Name,Email,Guests,Event,Status,Source,Received (UTC)\r\n"
            ),
            "{csv}"
        );
        assert!(
            csv.contains(",Cy,cy@example.com,1,Gala Night,full (no seats),practice,"),
            "{csv}"
        );
        assert!(
            csv.contains(",Fay,fay@example.com,1,Workshop,full (closed),practice,"),
            "{csv}"
        );

        // An event with records can't be deleted, only closed.
        let err = events.delete(&gala.id).await.unwrap_err();
        assert!(err.contains("can't be deleted. Close it instead."), "{err}");
    });

    // Restart: the seats are as they were.
    session(async || {
        let app = services(&path, host.clone());
        let list = app.events.list().await.unwrap();
        let gala = list.iter().find(|e| e.name == "Gala Night").unwrap();
        assert_eq!((gala.seats_taken, gala.records), (3, 4));
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// Emails name events by name: an exact match, case ignored, is taken; a
/// name two events start with, or a name none has, is a field error.
#[test]
fn emails_match_events_by_exact_name() {
    let dir = scratch("events-matching");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let (apps, events) = (&app.mini_apps, &app.events);
        let night = events.save(event("Gala Night", None, None)).await.unwrap();
        let lunch = events.save(event("Gala Lunch", None, None)).await.unwrap();
        let form = apps
            .save(MiniAppDraft {
                name: "Gala RSVP".into(),
                fields: rsvp_fields(),
                settings: MiniAppSettings {
                    event: EventLink {
                        mode: EventMode::GuestPicks,
                        event_ids: vec![night.id.clone(), lunch.id.clone()],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        let add = |event: &str| {
            apps.add(
                &form.id,
                None,
                rsvp("Ada", 1, event),
                RecordSource::Workflow,
                None,
            )
        };
        let r = add("gala night").await.unwrap();
        assert_eq!(r.event_id.as_deref(), Some(night.id.as_str()));
        assert_eq!(r.values["event"], "Gala Night");
        assert_eq!(
            add("Gala").await.unwrap_err(),
            "Event: No open event called “Gala”"
        );
        assert_eq!(add("").await.unwrap_err(), "Event: Required");
        assert_eq!(apps.get(&form.id).await.unwrap().records, 1);
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// **One event** with **Full: refuse before submitting**: the page is
/// refused once the event is full and saves nothing, while a workflow's
/// record is still kept as full so it can tell the patron.
#[test]
fn one_event_refuses_the_page_when_full() {
    let dir = scratch("events-refuse");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let (apps, events) = (&app.mini_apps, &app.events);
        let gala = events
            .save(event("Gala Night", Some(1), None))
            .await
            .unwrap();
        let fields = json!([
            { "label": "Name", "name": "name", "type": "text", "required": true },
            { "label": "Email", "name": "email", "type": "email", "required": true }
        ]);
        let form: MiniApp = apps
            .save(MiniAppDraft {
                name: "Gala RSVP".into(),
                fields,
                settings: MiniAppSettings {
                    event: EventLink {
                        mode: EventMode::One,
                        event_id: Some(gala.id.clone()),
                        when_full: WhenFull::Refuse,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        let guest = || values(json!({ "name": "Ada", "email": "ada@example.com" }));
        let first = apps.submit(&form.id, guest()).await.unwrap();
        assert_eq!(first.record.event_id.as_deref(), Some(gala.id.as_str()));
        assert_eq!(
            apps.submit(&form.id, guest()).await.unwrap_err(),
            "Sorry, Gala Night is full"
        );
        let wf = apps
            .add(&form.id, None, guest(), RecordSource::Workflow, None)
            .await
            .unwrap();
        assert_eq!(wf.status, Some(RecordStatus::Full));
        assert_eq!(apps.get(&form.id).await.unwrap().records, 2);
        // A linked event can't be deleted out from under the form.
        let err = app.events.delete(&gala.id).await.unwrap_err();
        assert!(err.contains("can't be deleted"), "{err}");
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// `{{event.starts}}` is formatted in the event's own time zone, so a
/// guest in New York sees the clock time the organiser typed, on either
/// side of a daylight-saving change.
#[test]
fn event_times_read_in_the_event_time_zone_across_a_change() {
    let dir = scratch("events-tz");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let draft = |starts: &str, ends: &str| EventDraft {
            name: "Gala Night".into(),
            starts: starts.into(),
            ends: ends.into(),
            time_zone: "America/New_York".into(),
            ..Default::default()
        };
        let before = app
            .events
            .save(draft("2026-10-31T19:00", "2026-11-01T03:00"))
            .await
            .unwrap();
        // 9 real hours: the clocks go back at 02:00.
        assert_eq!(before.ends_at - before.starts_at, 9 * 3_600_000);
        let v = template_values(&before);
        assert_eq!(v["starts"], "Sat 31 Oct 2026, 19:00 EDT");
        assert_eq!(v["ends"], "Sun 1 Nov 2026, 03:00 EST");
        assert_eq!(v["seats_left"], "No limit");
        let gap = app
            .events
            .save(draft("2026-03-08T02:30", "2026-03-08T05:00"))
            .await
            .unwrap_err();
        assert!(gap.contains("doesn't exist in America/New_York"), "{gap}");

        // An all-day event reads as its day, in its own zone.
        let day = app
            .events
            .save(EventDraft {
                all_day: true,
                ..draft("2026-03-08", "2026-03-09")
            })
            .await
            .unwrap();
        let v = template_values(&day);
        assert_eq!(
            (v["starts"].as_str(), v["ends"].as_str()),
            (Some("Sun 8 Mar 2026"), Some("Mon 9 Mar 2026"))
        );

        // The thank-you message fills the event's fields; without an event
        // they're empty.
        let record = flow_app::mini_apps::MiniAppRecord {
            id: "r".into(),
            app_id: "a".into(),
            revision: 1,
            values: json!({}),
            source: RecordSource::Page,
            source_run: None,
            confirmation: "GALA-7K3QX".into(),
            event_id: Some(before.id.clone()),
            status: Some(RecordStatus::Confirmed),
            reason: None,
            seats: 1,
            created_at: 0,
            person_id: None,
        };
        assert_eq!(
            fill_thanks(
                "{{event.name}} · {{event.starts}} · {{status}} · {{confirmation}}",
                &record,
                Some(&before)
            ),
            "Gala Night · Sat 31 Oct 2026, 19:00 EDT · confirmed · GALA-7K3QX"
        );
        assert_eq!(fill_thanks("[{{event.name}}]", &record, None), "[]");
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn manual_registration_override_preserves_persisted_event_fields() {
    let dir = scratch("event-registration-override");
    let path = dir.join("minicoder.db");
    let host = Arc::new(Host::default());
    let saved = session(async || {
        let app = services(&path, host.clone());
        let saved = app
            .events
            .save(event("QA Community Workshop", Some(17), None))
            .await
            .unwrap();
        let closed = app.events.set_closed(&saved.id, true).await.unwrap();
        assert!(closed.closed);
        assert_eq!(closed.name, saved.name);
        assert_eq!(closed.quota, saved.quota);
        assert_eq!(closed.location, saved.location);
        saved
    });
    session(async || {
        let app = services(&path, host.clone());
        assert!(app.events.get(&saved.id).await.unwrap().closed);
        app.events.set_closed(&saved.id, false).await.unwrap();
    });
    session(async || {
        let app = services(&path, host);
        let reopened = app.events.get(&saved.id).await.unwrap();
        assert!(!reopened.closed);
        assert_eq!(reopened.name, saved.name);
        assert_eq!(reopened.quota, saved.quota);
        assert_eq!(reopened.location, saved.location);
        assert_eq!(reopened.starts_at, saved.starts_at);
    });
}
