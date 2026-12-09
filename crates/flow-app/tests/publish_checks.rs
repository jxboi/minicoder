//! Phase 7 of docs/PUBLISHED-ROUTINES-PLAN.md: Publish runs a workflow's
//! saved tests against its draft and publishes only the snapshot that
//! passed, while the draft and tests are still the ones checked.
//!
//! Shipment Intake is published, its 19.5 kg and 20 kg deliveries run on
//! the runner and are saved as tests. A 21 kg draft then fails to publish
//! and the active revision still routes 20 kg to Manual handling; the
//! fixed threshold publishes and new deliveries use it. A draft edit or a
//! test edit saved between the check and the commit (the `before_commit`
//! hook) blocks the publish until a fresh check passes.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use flow_app::AppServices;
use flow_app::cases::NewCase;
use flow_app::routines::{
    self, BeforeCommit, CheckOutcome, Publication, RoutineSettings, Runner, RunnerOptions,
};
use flow_core::Workflow;
use flow_core::run::NodeStatus;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const SHIPMENTS: &str = "cli-shipment-intake";
const SECRET: &str = "phase-7-test-secret";

fn settings() -> RoutineSettings {
    RoutineSettings {
        published_webhooks: true,
        webhook_port: 0,
        queue_capacity: 8,
        ..RoutineSettings::default()
    }
}

fn shipments() -> Workflow {
    let mut wf = example("shipment-intake.json");
    let hook = wf.nodes.iter_mut().find(|n| n.id == "hook").unwrap();
    hook.config["secret"] = json!(SECRET);
    hook.config["respond"] = json!("after run");
    wf
}

/// Sends a shipment to the runner; answers the HTTP status.
async fn ship(port: u16, id: &str, weight: f64) -> u16 {
    let body = json!({ "id": id, "weightKg": weight }).to_string();
    let request = format!(
        "POST /hooks/shipments HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\nx-webhook-secret: {SECRET}\r\nx-delivery-id: del-{id}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    String::from_utf8(raw).unwrap()[9..12].parse().unwrap()
}

/// The History run whose shipment had this id: its revision number and
/// the Display node that showed it.
async fn routed(app: &AppServices, id: &str) -> (i64, &'static str) {
    let run = app
        .routines
        .history(SHIPMENTS)
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.run.input["body"]["id"] == id)
        .unwrap_or_else(|| panic!("no run for {id}"));
    let run_id = run.run.id.clone();
    let record = app.db.with(|s| s.load_run(&run_id)).unwrap();
    let ran = |node: &str| record.nodes.get(node).map(|t| t.status) == Some(NodeStatus::Done);
    let shown = match (ran("review"), ran("standard")) {
        (true, false) => "Manual handling",
        (false, true) => "Standard handling",
        other => panic!("{id} showed {other:?}"),
    };
    (run.revision, shown)
}

async fn save_test(app: &AppServices, id: &str, name: &str) {
    let run_id = app
        .routines
        .history(SHIPMENTS)
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.run.input["body"]["id"] == id)
        .unwrap()
        .run
        .id;
    let draft = app.routines.capture_test(&run_id).await.unwrap();
    app.routines
        .save_test(NewCase {
            id: None,
            recorded: None,
            workflow_id: draft.workflow_id,
            name: name.into(),
            trigger_node: draft.trigger_node,
            input: draft.input,
            redact: vec!["/headers/x-delivery-id".into()],
            expectations: draft.expectations,
            source_run_id: Some(run_id),
        })
        .await
        .unwrap();
}

fn set_threshold(app: &AppServices, condition: &str) -> Workflow {
    let mut draft = app.db.with(|s| s.load(SHIPMENTS)).unwrap();
    let node = draft
        .nodes
        .iter_mut()
        .find(|n| n.id == "threshold")
        .unwrap();
    node.config["condition"] = json!(condition);
    app.db.with(|s| s.save(&draft)).unwrap();
    draft
}

fn active(app: &AppServices) -> i64 {
    app.db
        .with(|s| s.published(SHIPMENTS))
        .unwrap()
        .unwrap()
        .number
}

fn runs(app: &AppServices) -> usize {
    app.db.with(|s| s.list_runs(SHIPMENTS)).unwrap().len()
}

/// A hook that runs `edit` against the database between the check and
/// the commit: an edit saved while the tests ran.
fn hook(app: &AppServices, edit: fn(&flow_store::Store)) -> BeforeCommit {
    let db = app.db.clone();
    Arc::new(move || {
        let db = db.clone();
        Box::pin(async move {
            db.call(move |s| {
                edit(s);
                Ok(())
            })
            .await
            .unwrap()
        })
    })
}

#[test]
fn publish_requires_passing_tests_on_the_draft_that_is_published() {
    let dir = scratch("publish-checks");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        app.db.with(|s| s.import(&shipments())).unwrap();
        // No saved tests yet: it publishes as before, with no check.
        let first = app.routines.publish(SHIPMENTS).await.unwrap();
        assert!(first.published);
        assert_eq!(first.check, None);
        assert_eq!(first.status.revision.as_ref().unwrap().number, 1);

        let runner = Runner::new(
            app.db.clone(),
            app.runtime.clone(),
            Arc::new(routines::Silent),
            RunnerOptions {
                name: "test".into(),
                poll: Duration::from_millis(50),
                settings: Arc::new(settings),
                ..RunnerOptions::default()
            },
        );
        let cancel = CancellationToken::new();
        tokio::spawn({
            let (runner, cancel) = (runner.clone(), cancel.clone());
            async move { runner.run(cancel).await }
        });
        runner.serve_webhooks().await;
        let port = runner.webhook_port().await.unwrap();
        assert_eq!(ship(port, "SH-41", 19.5).await, 200);
        assert_eq!(ship(port, "SH-42", 20.0).await, 200);
        save_test(&app, "SH-41", "19.5 kg goes to standard handling").await;
        save_test(&app, "SH-42", "20 kg goes to manual handling").await;

        // The 21 kg draft: the 20 kg test fails, nothing is published, and
        // the active revision still routes 20 kg to Manual handling.
        set_threshold(&app, "{{ input.weightKg >= 21 }}");
        let before = runs(&app);
        let blocked = app.routines.publish(SHIPMENTS).await.unwrap();
        assert!(!blocked.published);
        let check = blocked.check.unwrap();
        assert_eq!(check.outcome, CheckOutcome::Failed);
        assert_eq!((check.report.passed, check.report.failed), (1, 1));
        let failed = check.report.cases.iter().find(|c| !c.passed).unwrap();
        assert_eq!(failed.name, "20 kg goes to manual handling");
        assert_eq!(
            check.message,
            "1 of 2 saved tests failed, so nothing was published, and revision 1 stays active.\n\
             “20 kg goes to manual handling”: “20 kg or heavier?” took “false”, expected “true”\n\
             Fix the draft (or the test, if the new behavior is right) and publish again."
        );
        assert_eq!(blocked.status.revision.as_ref().unwrap().number, 1);
        assert!(blocked.status.unpublished_edits);
        assert_eq!(active(&app), 1);
        assert_eq!(app.db.with(|s| s.revisions(SHIPMENTS)).unwrap().len(), 1);
        assert_eq!(runs(&app), before, "the check saves nothing to History");
        assert_eq!(ship(port, "SH-44", 20.0).await, 200);
        assert_eq!(routed(&app, "SH-44").await, (1, "Manual handling"));

        // The threshold fixed: the checked draft becomes revision 2, and
        // new deliveries run it.
        let fixed = set_threshold(&app, "{{ input.weightKg >= 20 }}");
        let published = app.routines.publish(SHIPMENTS).await.unwrap();
        assert!(published.published, "{:?}", published.check);
        let check = published.check.unwrap();
        assert_eq!(check.outcome, CheckOutcome::Passed);
        assert_eq!(check.message, "2 saved tests passed");
        assert_eq!(active(&app), 2);
        let revision = app
            .db
            .with(|s| s.revision(&s.published(SHIPMENTS)?.unwrap().revision_id))
            .unwrap();
        assert_eq!(revision.workflow, fixed, "the checked snapshot is active");
        assert!(!published.status.unpublished_edits);
        assert_eq!(ship(port, "SH-45", 20.0).await, 200);
        assert_eq!(routed(&app, "SH-45").await, (2, "Manual handling"));
        assert_eq!(ship(port, "SH-46", 19.5).await, 200);
        assert_eq!(routed(&app, "SH-46").await, (2, "Standard handling"));

        // A draft edit saved while the tests ran: nothing is published,
        // revision 2 stays, and a fresh check publishes the edit.
        let edit_draft: fn(&flow_store::Store) = |s| {
            let mut draft = s.load(SHIPMENTS).unwrap();
            let node = draft.nodes.iter_mut().find(|n| n.id == "review").unwrap();
            node.label = Some("Manual handling (dock 2)".into());
            s.save(&draft).unwrap();
        };
        let raced = app
            .routines
            .publish_hooked(SHIPMENTS, Some(hook(&app, edit_draft)))
            .await
            .unwrap();
        assert!(!raced.published);
        let check = raced.check.unwrap();
        assert_eq!(check.outcome, CheckOutcome::Changed);
        assert!(check.draft_changed && !check.tests_changed);
        assert!(check.report.ok(), "the tests passed on what was checked");
        assert_eq!(
            check.message,
            "The draft changed while its tests ran, so nothing was published, \
             and revision 2 stays active. Publish again to check what's there now."
        );
        assert_eq!(active(&app), 2);
        assert!(raced.status.unpublished_edits);
        let again = app.routines.publish(SHIPMENTS).await.unwrap();
        assert!(again.published);
        assert_eq!(active(&app), 3);
        let revision = app
            .db
            .with(|s| s.revision(&s.published(SHIPMENTS)?.unwrap().revision_id))
            .unwrap();
        let review = revision.workflow.nodes.iter().find(|n| n.id == "review");
        assert_eq!(
            review.unwrap().label.as_deref(),
            Some("Manual handling (dock 2)")
        );

        // A test edited while they ran: the same.
        let edit_test: fn(&flow_store::Store) = |s| {
            let mut case = s.cases(SHIPMENTS).unwrap().remove(0);
            case.name = "19.5 kg stays standard".into();
            case.updated_at += 1;
            s.save_case(&case).unwrap();
        };
        set_threshold(&app, "{{ input.weightKg >= 20.0 }}");
        let raced = app
            .routines
            .publish_hooked(SHIPMENTS, Some(hook(&app, edit_test)))
            .await
            .unwrap();
        assert!(!raced.published);
        let check = raced.check.unwrap();
        assert_eq!(check.outcome, CheckOutcome::Changed);
        assert!(!check.draft_changed && check.tests_changed);
        assert!(
            check
                .message
                .starts_with("The saved tests changed while they ran")
        );
        assert_eq!(active(&app), 3);
        assert!(app.routines.publish(SHIPMENTS).await.unwrap().published);
        assert_eq!(active(&app), 4);

        // A test deleted while they ran counts too, and the plain entry
        // point says why as an error.
        let delete_test: fn(&flow_store::Store) = |s| {
            let case = s.cases(SHIPMENTS).unwrap().remove(0);
            s.delete_case(&case.id).unwrap();
        };
        set_threshold(&app, "{{ input.weightKg >= 20 }}");
        let engine = app.runtime.engine().clone();
        let outcome = routines::publish_checked(
            &app.db,
            &engine,
            SHIPMENTS,
            &settings(),
            Some(hook(&app, delete_test)),
        )
        .await
        .unwrap();
        let Publication::Blocked(check) = outcome else {
            panic!("published past a deleted test: {outcome:?}")
        };
        assert!(check.tests_changed);
        assert_eq!(active(&app), 4);
        cancel.cancel();
    });
    let _ = std::fs::remove_dir_all(&dir);
}
