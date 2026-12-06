//! Phase 1 of docs/NOTION-CONNECTOR-PLAN.md, end to end against a
//! stand-in Notion: **Connect Notion** checks a token and names the
//! workspace, the picker lists only the databases shared with the
//! integration, a **Feedback review** routine bound to one of them is
//! published, and the runner reads it with the editor closed, following
//! the cursor. A page with an empty title still shows, and each row links
//! to its page. Unsharing the database makes the next run fail with a
//! connection failure in History and Inbox; sharing it again closes the
//! item after the next good run.

mod common;

use std::sync::Arc;

use chrono::Utc;
use common::microsoft::run_once;
use common::notion::*;
use common::*;
use flow_core::run::RunStatus;
use flow_core::{ConnectionKind, Workflow};
use flow_trigger::testing::PausedClock;
use serde_json::json;

const ROUTINE: &str = "feedback-review";

fn feedback_review(connection: &str, source: &str) -> Workflow {
    let mut wf = example("notion-feedback-review.json");
    wf.id = ROUTINE.into();
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "notion" => {
                n.config["connection"] = json!(connection);
                n.config["dataSource"] = json!(source);
                n.config["workspace"] = json!(WORKSPACE);
            }
            _ => {}
        }
    }
    wf
}

#[test]
fn connect_pick_publish_and_read_one_database_with_the_editor_closed() {
    let dir = scratch("notion");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let notion = rt.block_on(FakeNotion::start());
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let clock = Arc::new(PausedClock::new(Utc::now()));
    let app = || services_with_notion(&path, Arc::new(Host::default()), &notion.api, keys.clone());

    // The desktop: connect, pick a database, publish.
    session(async || {
        let app = app();
        let err = app.notion.connect("ntn_wrong", None).await.unwrap_err();
        assert!(err.contains("Notion refused this token"), "{err}");
        assert!(app.db.with(|s| s.list_connections()).unwrap().is_empty());

        let list = app
            .notion
            .connect(&format!("  {TOKEN}\n"), None)
            .await
            .unwrap();
        assert_eq!(list.len(), 1);
        let c = &list[0];
        assert_eq!(
            (
                c.connection.name.as_str(),
                c.connection.kind,
                c.has_value,
                c.account.as_deref()
            ),
            (
                "notion",
                ConnectionKind::Notion,
                true,
                Some("Acme · MiniCoder")
            )
        );
        assert_eq!(c.connection.host_allowlist, vec!["127.0.0.1".to_string()]);
        // The same integration again updates its connection.
        assert_eq!(app.notion.connect(TOKEN, None).await.unwrap().len(), 1);

        // The token never goes to an HTTP node, a template, an MCP server
        // or a plugin.
        let secrets = flow_app::connections::secrets(&app.db, &app.vault);
        let err = secrets
            .resolve("notion", &Default::default())
            .err()
            .unwrap();
        assert!(err.0.contains("only Notion steps"), "{err}");

        // Only the shared database is offered.
        let sources = app.notion.data_sources("notion").await.unwrap();
        assert_eq!(sources.workspace, WORKSPACE);
        assert_eq!(sources.workspace_name, "Acme");
        let names: Vec<&str> = sources
            .data_sources
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(names, ["Customer Feedback"]);
        assert_eq!(sources.data_sources[0].id, FEEDBACK);

        app.db
            .with(|s| s.import(&feedback_review("notion", FEEDBACK)))
            .unwrap();
        let published = app.routines.publish(ROUTINE).await.unwrap();
        let bindings = serde_json::to_value(&published).unwrap();
        let text = bindings.to_string();
        assert!(text.contains("Acme · Customer Feedback"), "{text}");
        assert!(text.contains("\"service\":\"Notion\""), "{text}");
        assert!(text.contains("\"permission\":\"read\""), "{text}");
    });

    // The editor is closed: the runner reads the database.
    let runner_app = || {
        let empty = Arc::new(flow_ai::MemoryKeys::default());
        let config = flow_app::AppConfig {
            store: flow_store::Store::open(&path).unwrap(),
            ai: flow_app::AiState::load(None, empty.clone()),
            vault: flow_app::Vault(empty),
            data_dir: None,
            home: None,
            notifier: None,
            host: Arc::new(Host::default()),
            on_run_saved: None,
            plugins_dir: None,
            supervisor: flow_app::supervisor::Supervisor::off("test"),
            github_api: flow_nodes::nodes::github::GITHUB_API.into(),
            microsoft: Default::default(),
            google: Default::default(),
            notion_api: notion.api.clone(),
        };
        let keys = keys.clone();
        let read = Arc::new(move |id: &str| flow_ai::SecretStore::get_secret(&*keys, id));
        let app = flow_app::AppServices::build_with_notion_reader(config, Some(read));
        let connections = flow_app::connections::statuses(&app.db, &app.vault).unwrap();
        assert!(!connections[0].has_value, "general vault must stay empty");
        app
    };
    let first = session(async || run_once(&runner_app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        let record = app.db.with(|s| s.load_run(&first)).unwrap();
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        let out = &record.nodes["notion"].outputs.as_ref().unwrap()["out"];
        assert_eq!(out["complete"], true);
        assert_eq!(out["pages"], 2);
        let rows = out["rows"].as_array().unwrap();
        let titles: Vec<&str> = rows.iter().map(|r| r["title"].as_str().unwrap()).collect();
        // Latest first; the empty title is still a row; the old page is
        // outside the window.
        assert_eq!(titles, ["Checkout fails on Safari", "", "Export to CSV"]);
        assert_eq!(
            rows[0]["url"],
            "https://www.notion.so/a1111111000040008000000000000001"
        );
        assert_eq!(rows[0]["properties"]["Status"], "Urgent");
        assert_eq!(rows[0]["properties"]["Votes"], 3);
        let shown = serde_json::to_string(record.nodes["show"].outputs.as_ref().unwrap()).unwrap();
        assert!(shown.contains("(untitled)"), "{shown}");
        assert!(shown.contains("Checkout fails on Safari"), "{shown}");
        // Only the bound data source was queried, never the other one.
        let paths = notion.state.lock().unwrap().paths.clone();
        let queries: Vec<&String> = paths.iter().filter(|p| p.ends_with("/query")).collect();
        assert_eq!(queries.len(), 2);
        assert!(
            queries
                .iter()
                .all(|p| *p == &format!("POST /v1/data_sources/{FEEDBACK}/query"))
        );
        assert!(!paths.iter().any(|p| p.contains(ROADMAP)));
        // No token in History.
        let saved = serde_json::to_string(&record).unwrap();
        assert!(!saved.contains(TOKEN));
    });

    // The user unshares the database. The next run fails with a
    // connection failure that History and Inbox show.
    notion.unshare(FEEDBACK);
    let failed = session(async || run_once(&runner_app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        let record = app.db.with(|s| s.load_run(&failed)).unwrap();
        assert_eq!(record.status, RunStatus::Failed);
        let error = record.error.clone().unwrap_or_default();
        assert!(
            error.contains("no longer shares Customer Feedback"),
            "{error}"
        );
        assert!(error.contains("404"), "{error}");
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.failures.len(), 1);
        assert_eq!(page.failures[0].reason, "reauthorize");
        assert_eq!(page.failures[0].connection.as_deref(), Some("notion"));
    });

    // Shared again: the next good run closes the item.
    notion.share(FEEDBACK);
    let recovered = session(async || run_once(&runner_app(), &clock, ROUTINE).await);
    session(async || {
        let app = app();
        let record = app.db.with(|s| s.load_run(&recovered)).unwrap();
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.failures.len(), 0);
    });
    drop(rt);
}

#[test]
fn publishing_needs_a_bound_database_and_a_notion_connection() {
    let dir = scratch("notion-publish");
    let path = dir.join("minicoder.db");
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    session(async || {
        let app = services_with_notion(
            &path,
            Arc::new(Host::default()),
            flow_nodes::nodes::notion::NOTION_API,
            keys.clone(),
        );
        let mut wf = feedback_review("notion", "{{ input.database }}");
        app.db.with(|s| s.import(&wf)).unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(err.contains("can't be templates"), "{err}");

        wf.nodes[1].config["dataSource"] = json!(FEEDBACK);
        app.db.with(|s| s.import(&wf)).unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(
            err.contains("there's no connection named `notion`"),
            "{err}"
        );

        // A plain token connection can't stand in for Connect Notion.
        flow_app::connections::create(
            &app.db,
            &app.vault,
            flow_app::connections::NewConnection {
                name: "notion".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["api.notion.com".into()],
            },
            "token",
        )
        .unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(err.contains("isn't a Notion connection"), "{err}");

        // And Notion connections only come from Connect Notion.
        let err = flow_app::connections::create(
            &app.db,
            &app.vault,
            flow_app::connections::NewConnection {
                name: "notion2".into(),
                kind: ConnectionKind::Notion,
                header: None,
                host_allowlist: vec!["api.notion.com".into()],
            },
            "ntn_x",
        )
        .unwrap_err();
        assert!(err.contains("Connect Notion"), "{err}");
    });
}
