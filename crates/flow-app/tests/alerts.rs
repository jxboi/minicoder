//! Phase 3 of docs/ROUTINE-INBOX-PLAN.md: the desktop alerts once when an
//! Inbox item first opens, only for kinds the person turned on; repeated
//! failures, settled items, items that piled up while it was closed and a
//! restart stay quiet. Opening an alert goes to its Inbox row, or to its
//! run once it's settled.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use common::tokens::*;
use common::*;
use flow_ai::testing::Scripted;
use flow_app::AppServices;
use flow_app::alerts::{AlertTarget, Alerts, FAILURE, InboxAlert, Sweep};
use flow_app::connections::{self, NewConnection};
use flow_app::routines::RoutineSettings;
use flow_core::{ConnectionKind, Workflow};
use flow_trigger::testing::PausedClock;
use serde_json::json;

const APP: &str = "octo-org/octo-app";
const DOCS: &str = "octo-org/octo-docs";
const LABELS: &str = "alerting-labels-digest";
const DOCS_DIGEST: &str = "alerting-docs-digest";

/// The labels example without its summary step, for `repo`, due every
/// minute.
fn labels_digest() -> Workflow {
    let mut wf = example("github-digest-labels.json");
    wf.id = LABELS.into();
    wf.name = "App issues".into();
    wf.nodes.retain(|n| n.id != "summary");
    for e in &mut wf.edges {
        if e.target == "summary" {
            e.target = "labels".into();
        }
    }
    wf.edges.retain(|e| e.source != "summary");
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "issues" | "labels" => n.config["repository"] = json!(APP),
            _ => {}
        }
    }
    wf
}

/// The schedule and GitHub step alone, reading the docs repository with
/// the `github_docs` connection.
fn docs_digest() -> Workflow {
    let mut wf = example("github-digest-labels.json");
    wf.id = DOCS_DIGEST.into();
    wf.name = "Docs issues".into();
    wf.nodes.retain(|n| n.id == "morning" || n.id == "issues");
    wf.edges
        .retain(|e| e.source == "morning" && e.target == "issues");
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "issues" => {
                n.config["repository"] = json!(DOCS);
                n.config["connection"] = json!("github_docs");
            }
            _ => {}
        }
    }
    wf
}

fn settings(labels: bool, failures: bool) -> RoutineSettings {
    RoutineSettings {
        alert_labels: labels,
        alert_failures: failures,
        ..RoutineSettings::default()
    }
}

/// One desktop sweep; the alerts it would show are reported shown.
async fn sweep(app: &AppServices, kind: Sweep, settings: &RoutineSettings) -> Vec<InboxAlert> {
    let alerts = Alerts::new(app.db.clone());
    let shown = alerts
        .sweep(kind, settings, flow_nodes::now_ms())
        .await
        .unwrap();
    for a in &shown {
        alerts.delivered(a, true).await.unwrap();
    }
    shown
}

#[test]
fn desktop_alerts_once_per_new_item_and_only_when_asked() {
    let dir = scratch("alerts");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let github = rt.block_on(TokenGitHub::start());
    github.accept("ghp_app");
    let keychain = Mutex::new(BTreeMap::from([
        ("github".to_string(), "ghp_app".to_string()),
        ("github_docs".to_string(), "ghp_expired".to_string()),
    ]));
    let answer = json!({ "proposals": [
        { "number": 1, "label": "bug", "reason": "It stopped working." },
    ]})
    .to_string();
    let mut model = Scripted::new();
    for _ in 0..12 {
        model = model.text(&answer);
    }
    let ai = Arc::new(flow_ai::Ai::with_provider(Arc::new(model)));
    let clock = Arc::new(PausedClock::new(Utc::now()));

    let docs_group = session(async || {
        let app = services_with_ai(&path, Arc::new(Host::default()), &github.base, ai.clone());
        for name in ["github", "github_docs"] {
            let value = keychain.lock().unwrap()[name].clone();
            connections::create(
                &app.db,
                &app.vault,
                NewConnection {
                    name: name.into(),
                    kind: ConnectionKind::Bearer,
                    header: None,
                    host_allowlist: vec!["127.0.0.1".into()],
                },
                &value,
            )
            .unwrap();
        }
        assert!(
            sweep(&app, Sweep::Launch, &settings(false, false))
                .await
                .is_empty()
        );

        // Alerts off: a suggestion shows in Inbox and nowhere else.
        let wf = labels_digest();
        app.db.with(|s| s.import(&wf)).unwrap();
        app.routines.publish(&wf.id).await.unwrap();
        run_due(&app, &clock, &[LABELS]).await;
        assert!(
            sweep(&app, Sweep::Watch, &settings(false, false))
                .await
                .is_empty()
        );
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!((page.items.len(), page.failures.len()), (1, 0));
        // Turning label alerts on later doesn't alert for what's there.
        assert!(
            sweep(&app, Sweep::Watch, &settings(true, false))
                .await
                .is_empty()
        );

        // Failure alerts on; the same failure twice: one alert.
        let on = settings(false, true);
        let wf = docs_digest();
        app.db.with(|s| s.import(&wf)).unwrap();
        app.routines.publish(&wf.id).await.unwrap();
        run_due(&app, &clock, &[LABELS, DOCS_DIGEST]).await;
        let first = sweep(&app, Sweep::Watch, &on).await;
        assert_eq!(first.len(), 1, "{first:?}");
        let alert = &first[0];
        assert_eq!(
            (alert.kind.as_str(), alert.title.as_str()),
            (FAILURE, "Docs issues is failing")
        );
        assert!(alert.body.contains("github_docs"), "{}", alert.body);
        run_due(&app, &clock, &[LABELS, DOCS_DIGEST]).await;
        assert!(sweep(&app, Sweep::Watch, &on).await.is_empty());
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.failures.len(), 1);
        assert_eq!(page.failures[0].occurrences, 2);
        let group = alert.items[0].clone();

        // Opening it goes to its Inbox row while it's open.
        let alerts = Alerts::new(app.db.clone());
        let now = flow_nodes::now_ms();
        assert_eq!(
            alerts.target(FAILURE, &group, now).await.unwrap(),
            AlertTarget::Inbox {
                kind: FAILURE.into(),
                id: group.clone()
            }
        );

        // Resolved with a new token: the next run closes it, quietly, and
        // opening the alert now goes to the last failed run.
        let docs = app
            .db
            .with(|s| s.connection_by_name("github_docs"))
            .unwrap()
            .unwrap();
        connections::update(&app.db, &app.vault, docs, Some("ghp_docs".into())).unwrap();
        keychain
            .lock()
            .unwrap()
            .insert("github_docs".into(), "ghp_docs".into());
        github.accept("ghp_docs");
        let latest = page.failures[0].latest_run.clone();
        run_due(&app, &clock, &[LABELS, DOCS_DIGEST]).await;
        assert!(sweep(&app, Sweep::Watch, &on).await.is_empty());
        assert_eq!(
            app.routines.inbox(None, None).await.unwrap().failures.len(),
            0
        );
        assert_eq!(
            alerts.target(FAILURE, &group, now).await.unwrap(),
            AlertTarget::Run { run_id: latest }
        );
        group
    });

    // The desktop is closed: the runner makes new suggestions.
    session(async || {
        let app = services_with_ai(&path, Arc::new(Host::default()), &github.base, ai.clone());
        restore_keychain(&app, &keychain);
        run_due(&app, &clock, &[LABELS, DOCS_DIGEST]).await;
    });

    // MiniCoder starts again with every alert on: what piled up is in
    // Inbox without a burst, and the resolved failure stays resolved.
    session(async || {
        let app = services_with_ai(&path, Arc::new(Host::default()), &github.base, ai.clone());
        restore_keychain(&app, &keychain);
        let all = settings(true, true);
        assert!(sweep(&app, Sweep::Launch, &all).await.is_empty());
        assert!(sweep(&app, Sweep::Watch, &all).await.is_empty());
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!((page.items.len(), page.failures.len()), (1, 0));
        assert_eq!(
            app.db
                .with(|s| s.alert_outcome(FAILURE, &docs_group))
                .unwrap()
                .as_deref(),
            Some("sent")
        );

        // A new suggestion while it's open alerts, once.
        run_due(&app, &clock, &[LABELS, DOCS_DIGEST]).await;
        let fresh = sweep(&app, Sweep::Watch, &all).await;
        assert_eq!(fresh.len(), 1, "{fresh:?}");
        assert_eq!(fresh[0].title, "App issues suggests labels");
        assert!(sweep(&app, Sweep::Watch, &all).await.is_empty());
    });
    drop(rt);
}
