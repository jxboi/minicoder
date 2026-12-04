//! Phase 2 of docs/ROUTINE-INBOX-PLAN.md: a published routine's runs that
//! fail because GitHub refuses its connection show in **Inbox** as one item
//! per routine and connection, counted once per run across restarts, and
//! the item closes when a later run uses the connection successfully.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use common::tokens::*;
use common::*;
use flow_app::connections::{self, NewConnection};
use flow_core::run::RunStatus;
use flow_core::{ConnectionKind, Workflow};
use flow_trigger::testing::PausedClock;
use serde_json::json;

const APP: &str = "octo-org/octo-app";
const DOCS: &str = "octo-org/octo-docs";
const APP_DIGEST: &str = "failing-app-digest";
const DOCS_DIGEST: &str = "failing-docs-digest";

/// The labels example cut down to its schedule and GitHub step, reading
/// `repo` with `connection`, due every minute.
fn digest_for(id: &str, name: &str, repo: &str, connection: &str) -> Workflow {
    let mut wf = example("github-digest-labels.json");
    wf.id = id.into();
    wf.name = name.into();
    wf.nodes.retain(|n| n.id == "morning" || n.id == "issues");
    wf.edges
        .retain(|e| e.source == "morning" && e.target == "issues");
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "issues" => {
                n.config["repository"] = json!(repo);
                n.config["connection"] = json!(connection);
            }
            _ => {}
        }
    }
    wf
}

#[test]
fn refused_connections_group_in_inbox_and_close_when_repaired() {
    let dir = scratch("failures");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let github = rt.block_on(TokenGitHub::start());
    // Both tokens have expired: GitHub accepts neither.
    let keychain = Mutex::new(BTreeMap::from([
        ("github".to_string(), "ghp_expired_app".to_string()),
        ("github_docs".to_string(), "ghp_expired_docs".to_string()),
    ]));
    let clock = Arc::new(PausedClock::new(Utc::now()));

    // The desktop is closed: the runner runs both digests twice.
    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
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
        for wf in [
            digest_for(APP_DIGEST, "App issues", APP, "github"),
            digest_for(DOCS_DIGEST, "Docs issues", DOCS, "github_docs"),
        ] {
            app.db.with(|s| s.import(&wf)).unwrap();
            app.routines.publish(&wf.id).await.unwrap();
        }
        run_due(&app, &clock, &[APP_DIGEST, DOCS_DIGEST]).await;
        run_due(&app, &clock, &[APP_DIGEST, DOCS_DIGEST]).await;
    });

    // The runner restarts and runs them a third time.
    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        restore_keychain(&app, &keychain);
        run_due(&app, &clock, &[APP_DIGEST, DOCS_DIGEST]).await;
    });

    // The desktop opens: one item per routine and connection.
    let app_connection = session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        restore_keychain(&app, &keychain);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(
            (page.failures.len(), page.items.len(), page.total),
            (2, 0, 2)
        );
        let app_group = page
            .failures
            .iter()
            .find(|g| g.workflow_id == APP_DIGEST)
            .unwrap();
        assert_eq!(
            (
                app_group.routine.as_str(),
                app_group.reason.as_str(),
                app_group.connection.as_deref(),
                app_group.occurrences,
            ),
            ("App issues", "reauthorize", Some("github"), 3)
        );
        assert!(app_group.first_at < app_group.latest_at);

        // The three failed runs are in History, the latest one linked.
        let history = app.routines.history(APP_DIGEST).await.unwrap();
        assert_eq!(history.len(), 3);
        assert!(history.iter().all(|r| r.run.status == RunStatus::Failed));
        assert_eq!(history[0].run.id, app_group.latest_run);
        let error = history[0].run.error.clone().unwrap_or_default();
        assert!(error.contains("Settings → Connections"), "{error}");

        // Its author sets a new token in Settings → Connections.
        let connection = app
            .db
            .with(|s| s.connection_by_name("github"))
            .unwrap()
            .unwrap();
        connections::update(
            &app.db,
            &app.vault,
            connection.clone(),
            Some("ghp_fresh_app".into()),
        )
        .unwrap();
        keychain
            .lock()
            .unwrap()
            .insert("github".into(), "ghp_fresh_app".into());
        github.accept("ghp_fresh_app");
        connection.id
    });

    // The runner's next runs: the app digest works again, the docs one
    // still fails.
    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        restore_keychain(&app, &keychain);
        run_due(&app, &clock, &[APP_DIGEST, DOCS_DIGEST]).await;
    });

    session(async || {
        let app = services_with_github(&path, Arc::new(Host::default()), &github.base);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!((page.failures.len(), page.total), (1, 1));
        let docs = &page.failures[0];
        assert_eq!(
            (docs.workflow_id.as_str(), docs.occurrences),
            (DOCS_DIGEST, 4)
        );

        let closed = app.db.with(|s| s.failure_groups(APP_DIGEST)).unwrap();
        assert_eq!(closed.len(), 1);
        assert_eq!(
            (
                closed[0].closed_by.as_deref(),
                closed[0].connection_id.as_str()
            ),
            (Some("recovered"), app_connection.as_str())
        );
        let history = app.routines.history(APP_DIGEST).await.unwrap();
        let statuses: Vec<RunStatus> = history.iter().map(|r| r.run.status).collect();
        assert_eq!(
            statuses,
            [
                RunStatus::Succeeded,
                RunStatus::Failed,
                RunStatus::Failed,
                RunStatus::Failed
            ]
        );

        // Unpublishing the docs digest retires its item.
        app.routines.unpublish(DOCS_DIGEST).await.unwrap();
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!((page.failures.len(), page.total), (0, 0));
    });
    drop(rt);
}
