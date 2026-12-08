//! Phase 1 of docs/EMAIL-CONNECTOR-PLAN.md, end to end against a stand-in
//! Microsoft: **Connect Outlook** signs in with PKCE through a loopback
//! redirect, the folder picker lists the mailbox, a **Morning mail**
//! routine bound to one folder is published, and the runner reads that
//! folder with the editor closed, renewing the sign-in as it goes. Only
//! the selected folder shows; two messages in one conversation are one row;
//! each row links to its message. Revoking access makes the next run fail
//! with a connection failure in History and Inbox.

mod common;

use std::sync::Arc;

use chrono::Utc;
use common::microsoft::*;
use common::*;
use flow_core::run::RunStatus;
use flow_core::{ConnectionKind, Workflow};
use flow_nodes::oauth::Microsoft;
use flow_trigger::testing::PausedClock;
use serde_json::json;

const ROUTINE: &str = "morning-mail";

fn morning_mail(connection: &str, folder: &str, name: &str) -> Workflow {
    let mut wf = example("outlook-morning-mail.json");
    wf.id = ROUTINE.into();
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "mail" => {
                n.config["connection"] = json!(connection);
                n.config["folder"] = json!(folder);
                n.config["folderName"] = json!(name);
                n.config["account"] = json!(ACCOUNT);
            }
            _ => {}
        }
    }
    wf
}

#[test]
fn connect_pick_publish_and_read_one_folder_with_the_editor_closed() {
    let dir = scratch("outlook");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let ms = rt.block_on(FakeMicrosoft::start());
    // The keychain outlives every process.
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let clock = Arc::new(PausedClock::new(Utc::now()));

    // The desktop: connect, pick a folder, publish.
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        let err = app.mail.start(None, None, false, false).unwrap_err();
        assert!(err.contains("client) ID"), "{err}");
        let sign_in = app
            .mail
            .start(Some("client-1".into()), None, false, false)
            .unwrap();
        let page = browse(&sign_in.url).await;
        assert!(page.contains("Outlook is connected"), "{page}");
        let list = app.mail.wait(&sign_in.id).await.unwrap();
        assert_eq!(list.len(), 1);
        let c = &list[0];
        assert_eq!(
            (
                c.connection.name.as_str(),
                c.connection.kind,
                c.has_value,
                c.account.as_deref()
            ),
            ("outlook", ConnectionKind::Microsoft, true, Some(ACCOUNT))
        );
        assert_eq!(c.connection.host_allowlist, vec!["127.0.0.1".to_string()]);
        // The client ID is remembered for next time.
        assert_eq!(app.mail.setup().client_id, "client-1");

        let report = flow_app::templates::use_template(&app.db, &app.mail, "morning-mail")
            .await
            .unwrap();
        let template = app.db.with(|s| s.load(&report.workflow_id)).unwrap();
        let mail = template.nodes.iter().find(|n| n.id == "mail").unwrap();
        let binding = flow_nodes::nodes::outlook::binding(&mail.config).unwrap();
        assert_eq!(binding.connection, c.connection.name);
        assert_eq!(binding.account, ACCOUNT);
        assert_eq!(binding.folder, INBOX);
        assert_eq!(binding.folder_name, "Posteingang");

        // Connecting the same account again renews its connection.
        let again = app.mail.start(None, None, false, false).unwrap();
        browse(&again.url).await;
        let list = app.mail.wait(&again.id).await.unwrap();
        assert_eq!(list.len(), 1);

        // The grant never goes to an HTTP node or a template.
        let secrets = flow_app::connections::secrets(&app.db, &app.vault);
        assert!(secrets.resolve("outlook", &Default::default()).is_err());

        let folders = app.mail.folders("outlook").await.unwrap();
        assert_eq!(folders.account, ACCOUNT);
        let paths: Vec<&str> = folders.folders.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "Inbox",
                "Inbox / Billing",
                "Inbox / Customer Support",
                "Sent Items"
            ]
        );
        let support = folders
            .folders
            .iter()
            .find(|f| f.name == "Customer Support")
            .unwrap();
        assert_eq!(support.id, SUPPORT);

        let wf = morning_mail("outlook", SUPPORT, "Customer Support");
        app.db.with(|s| s.import(&wf)).unwrap();
        let published = app.routines.publish(ROUTINE).await.unwrap();
        let bindings = serde_json::to_value(&published).unwrap().to_string();
        assert!(
            bindings.contains(&format!("{ACCOUNT} · Customer Support")),
            "{bindings}"
        );
    });

    // The editor is closed; the access token has run out. The runner
    // renews the sign-in and reads the folder.
    ms.expire_access();
    let first = session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        run_once(&app, &clock, ROUTINE).await
    });
    assert_eq!(ms.state.lock().unwrap().refreshes, 1);

    // The desktop reopens: the result is in History.
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        let record = app.db.with(|s| s.load_run(&first)).unwrap();
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        let out = &record.nodes["mail"].outputs.as_ref().unwrap()["out"];
        assert_eq!(out["complete"], true);
        assert_eq!(out["folderName"], "Customer Support");
        let rows = out["conversations"].as_array().unwrap();
        // Only the selected folder; the Acme thread's two messages are one
        // row, latest activity first.
        let subjects: Vec<&str> = rows
            .iter()
            .map(|r| r["subject"].as_str().unwrap())
            .collect();
        assert_eq!(
            subjects,
            [
                "Re: Will the export fix ship before Friday?",
                "Login loop on Safari"
            ]
        );
        assert_eq!(rows[0]["count"], 2);
        assert_eq!(
            rows[0]["link"],
            "https://outlook.office365.com/owa/?ItemID=m-acme-2&exvsurl=1"
        );
        let shown = serde_json::to_string(record.nodes["show"].outputs.as_ref().unwrap()).unwrap();
        assert!(!shown.contains("Invoice 4411"), "{shown}");
        assert!(shown.contains("Login loop on Safari"), "{shown}");
        // Graph was asked for that folder's messages and nothing else.
        let paths = ms.state.lock().unwrap().graph_paths.clone();
        let reads: Vec<&String> = paths.iter().filter(|p| p.contains("/messages")).collect();
        assert_eq!(reads.len(), 1);
        assert!(reads[0].starts_with(&format!("/v1.0/me/mailFolders/{SUPPORT}/messages?")));
    });

    // The user revokes MiniCoder's access. The next run fails with a
    // connection failure that History and Inbox show.
    ms.revoke();
    let failed = session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        run_once(&app, &clock, ROUTINE).await
    });
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        let record = app.db.with(|s| s.load_run(&failed)).unwrap();
        assert_eq!(record.status, RunStatus::Failed);
        let error = record.error.clone().unwrap_or_default();
        assert!(error.contains("connect Outlook again"), "{error}");
        assert!(error.contains("AADSTS50173"), "{error}");
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.failures.len(), 1);
        assert_eq!(page.failures[0].reason, "reauthorize");
        assert_eq!(page.failures[0].connection.as_deref(), Some("outlook"));

        // Reconnecting as someone else is refused; as the same account it
        // works, and the next run closes the Inbox item.
        let c = app
            .db
            .with(|s| s.connection_by_name("outlook"))
            .unwrap()
            .unwrap();
        let sign_in = app
            .mail
            .start(None, Some(c.id.clone()), false, false)
            .unwrap();
        assert!(
            sign_in.url.contains("login_hint=sam%40contoso.com"),
            "{}",
            sign_in.url
        );
        browse(&sign_in.url).await;
        app.mail.wait(&sign_in.id).await.unwrap();
    });
    let recovered = session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        run_once(&app, &clock, ROUTINE).await
    });
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        let record = app.db.with(|s| s.load_run(&recovered)).unwrap();
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.failures.len(), 0);
    });
    drop(rt);
}

#[test]
fn publishing_needs_a_bound_folder_and_an_outlook_connection() {
    let dir = scratch("outlook-publish");
    let path = dir.join("minicoder.db");
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            Microsoft::default(),
            keys.clone(),
        );
        let mut wf = morning_mail("outlook", "{{ input.folder }}", "Anything");
        app.db.with(|s| s.import(&wf)).unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(err.contains("can't be templates"), "{err}");

        wf.nodes[1].config["folder"] = json!(SUPPORT);
        app.db.with(|s| s.import(&wf)).unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(
            err.contains("there's no connection named `outlook`"),
            "{err}"
        );

        // A token connection can't stand in for a sign-in.
        flow_app::connections::create(
            &app.db,
            &app.vault,
            flow_app::connections::NewConnection {
                name: "outlook".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["graph.microsoft.com".into()],
            },
            "token",
        )
        .unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(err.contains("isn't an Outlook connection"), "{err}");

        // And Outlook connections only come from signing in.
        let err = flow_app::connections::create(
            &app.db,
            &app.vault,
            flow_app::connections::NewConnection {
                name: "mail".into(),
                kind: ConnectionKind::Microsoft,
                header: None,
                host_allowlist: vec!["graph.microsoft.com".into()],
            },
            "{}",
        )
        .unwrap_err();
        assert!(err.contains("Connect Outlook"), "{err}");
    });
}
