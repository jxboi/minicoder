//! MINI-APPS-PLAN Phase 1: the mini app commands, through the services
//! every adapter uses. The release check: *Gala RSVP* with name, email and
//! phone; a bad email refused in the Form trigger's words; renaming a field
//! keeps old records' values; the CSV keeps commas and line breaks; and
//! the records outlive a restart.

mod common;

use std::sync::Arc;

use common::*;
use flow_app::mini_apps::{MiniAppDraft, MiniAppSettings, RecordQuery, RecordSource};
use flow_nodes::nodes::form;
use serde_json::{Map, Value, json};

fn values(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn gala_fields() -> Value {
    json!([
        { "label": "Name", "name": "name", "type": "text", "required": true },
        { "label": "Email", "name": "email", "type": "email", "required": true },
        { "label": "Phone", "name": "phone", "type": "text" }
    ])
}

#[test]
fn gala_rsvp_release_check() {
    let dir = scratch("mini-apps");
    let path = dir.join("minicoder.db");
    let host = Arc::new(Host::default());

    let id = session(async || {
        let app = services(&path, host.clone());
        let apps = &app.mini_apps;
        let gala = apps
            .save(MiniAppDraft {
                name: "Gala RSVP".into(),
                fields: gala_fields(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!((gala.slug.as_str(), gala.revision), ("gala-rsvp", 1));
        assert_eq!(gala.settings, MiniAppSettings::default());

        // Three entries through Try it; the bad email is refused with the
        // Form trigger's own message, and adds nothing.
        let ada = apps
            .submit(&gala.id, values(json!({ "name": "Ada Lovelace", "email": "ada@example.com", "phone": "+44 20 7946 0000" })))
            .await
            .unwrap()
            .record;
        let bad = apps
            .submit(
                &gala.id,
                values(json!({ "name": "Bob", "email": "bob-at-example" })),
            )
            .await
            .unwrap_err();
        let fields = form::fields(&json!({ "fields": gala_fields() }));
        let trigger_says = form::check(&fields[1], Some(&json!("bob-at-example"))).unwrap_err();
        assert_eq!(bad, format!("Email: {trigger_says}"));
        let cy = apps
            .submit(&gala.id, values(json!({ "name": "Cy, \"the\" Organiser", "email": "cy@example.com", "phone": "line one\nline two" })))
            .await
            .unwrap()
            .record;
        assert_eq!((ada.source, ada.revision), (RecordSource::Page, 1));
        assert_ne!(ada.confirmation, cy.confirmation);
        let page = apps
            .records(&gala.id, RecordQuery::default())
            .await
            .unwrap();
        assert_eq!(page.total, 2);

        // Rename Phone to Contact number: a new revision, same key.
        let mut renamed = gala_fields();
        renamed[2]["label"] = json!("Contact number");
        let gala2 = apps
            .save(MiniAppDraft {
                id: Some(gala.id.clone()),
                name: gala.name.clone(),
                slug: gala.slug.clone(),
                fields: renamed,
                settings: gala.settings.clone(),
            })
            .await
            .unwrap();
        assert_eq!(gala2.revision, 2);
        let dee = apps
            .submit(
                &gala.id,
                values(json!({ "name": "Dee", "email": "dee@example.com", "phone": "555 0101" })),
            )
            .await
            .unwrap()
            .record;
        assert_eq!(dee.revision, 2);
        let page = apps
            .records(&gala.id, RecordQuery::default())
            .await
            .unwrap();
        let phones: Vec<&Value> = page.records.iter().map(|r| &r.values["phone"]).collect();
        assert_eq!(
            phones,
            [
                &json!("555 0101"),
                &json!("line one\nline two"),
                &json!("+44 20 7946 0000")
            ]
        );

        // The CSV: labels of the current revision as headers, and a comma,
        // quotes and a line break inside one answer kept whole.
        let csv = apps
            .records_csv(&gala.id, RecordQuery::default())
            .await
            .unwrap();
        let mut lines = csv.split("\r\n");
        assert_eq!(
            lines.next().unwrap(),
            "Confirmation,Name,Email,Contact number,Source,Received (UTC)"
        );
        assert!(
            csv.contains(
                "\"Cy, \"\"the\"\" Organiser\",cy@example.com,\"line one\nline two\",page,"
            )
        );
        assert_eq!(csv.matches("\r\n").count(), 4, "a header and three rows");

        // A search finds a record by an answer or its number.
        let found = apps
            .records(
                &gala.id,
                RecordQuery {
                    search: Some(cy.confirmation.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(found.records[0].id, cy.id);
        gala.id
    });

    // Restart: the records are still there, and the app lists them.
    session(async || {
        let app = services(&path, host.clone());
        let apps = &app.mini_apps;
        let list = apps.list().await.unwrap();
        assert_eq!((list.len(), list[0].records, list[0].revision), (1, 3, 2));
        let page = apps
            .records(
                &id,
                RecordQuery {
                    limit: Some(2),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!((page.records.len(), page.total), (2, 3));
        let rest = apps
            .records(
                &id,
                RecordQuery {
                    after: page.next.clone(),
                    limit: Some(2),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!((rest.records.len(), rest.next), (1, None));
        assert_eq!(rest.records[0].values["name"], "Ada Lovelace");

        // Deleting a record, then the app with what's left.
        apps.delete_record(&rest.records[0].id).await.unwrap();
        assert!(apps.delete_record(&rest.records[0].id).await.is_err());
        assert_eq!(apps.get(&id).await.unwrap().records, 2);
        assert_eq!(apps.delete(&id).await.unwrap().records, 2);
        assert!(apps.get(&id).await.is_err());
        assert!(apps.list().await.unwrap().is_empty());
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saving_refuses_a_taken_slug_and_a_missing_name() {
    let dir = scratch("mini-apps-slugs");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let apps = &app.mini_apps;
        let draft = |name: &str| MiniAppDraft {
            name: name.into(),
            ..Default::default()
        };
        let a = apps.save(draft("Feedback")).await.unwrap();
        assert_eq!(a.fields, json!([]));
        let b = apps.save(draft("Feedback")).await.unwrap();
        assert_eq!(b.slug, "feedback-2");
        let taken = apps
            .save(MiniAppDraft {
                id: Some(b.id.clone()),
                slug: "feedback".into(),
                ..draft("Feedback")
            })
            .await
            .unwrap_err();
        assert!(taken.contains("is taken by"), "{taken}");
        assert_eq!(
            apps.save(draft("  ")).await.unwrap_err(),
            "Give the mini app a name"
        );
        // Typed answers, as the Form trigger types them.
        let survey = apps
            .save(MiniAppDraft {
                name: "Survey".into(),
                fields: json!([
                    { "label": "Guests", "type": "number" },
                    { "label": "Days", "type": "multiple", "options": "Mon\nTue" },
                    { "label": "Agree", "type": "checkbox", "required": true }
                ]),
                ..Default::default()
            })
            .await
            .unwrap();
        let r = apps
            .submit(
                &survey.id,
                values(json!({ "guests": "3", "days": ["Tue"], "agree": "on" })),
            )
            .await
            .unwrap()
            .record;
        assert_eq!(
            r.values,
            json!({ "guests": 3, "days": ["Tue"], "agree": true })
        );
        let csv = apps
            .records_csv(&survey.id, RecordQuery::default())
            .await
            .unwrap();
        assert!(csv.contains(",3,Tue,Yes,page,"), "{csv}");
    });
    let _ = std::fs::remove_dir_all(dir);
}
