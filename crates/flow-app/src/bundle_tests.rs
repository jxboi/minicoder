use std::sync::Arc;

use flow_core::run::RunStatus;
use flow_core::{ConnectionKind, McpServer, McpTransport, Workflow};
use flow_runtime::RunRequest;
use flow_store::Store;
use serde_json::{Value, json};

use super::*;
use crate::connections::{self, NewConnection};
use crate::{AiState, AppConfig, AppServices, Vault};

struct Silent;

impl flow_trigger::TriggerHost for Silent {
    fn run_finished(&self, _: &flow_core::RunRecord) {}
    fn status_changed(&self, _: &flow_trigger::WorkflowTriggers) {}
}

fn services() -> AppServices {
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    AppServices::build(AppConfig {
        github_api: flow_nodes::nodes::github::GITHUB_API.into(),
        microsoft: flow_nodes::oauth::Microsoft::default(),
        google: flow_nodes::oauth::Google::default(),
        notion_api: flow_nodes::nodes::notion::NOTION_API.into(),
        store: Store::open_in_memory().unwrap(),
        ai: AiState::load(None, keys.clone()),
        vault: Vault(keys),
        data_dir: None,
        plugins_dir: None,
        supervisor: crate::supervisor::Supervisor::off("tests"),
        home: None,
        notifier: None,
        host: Arc::new(Silent),
        on_run_saved: None,
    })
}

fn example(path: &str) -> Workflow {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/examples/");
    serde_json::from_slice(&std::fs::read(format!("{file}{path}")).unwrap()).unwrap()
}

fn saved(app: &AppServices, wf: &Workflow) {
    app.db.with(|s| s.import(wf)).unwrap();
}

fn names(app: &AppServices) -> Vec<String> {
    let mut names: Vec<String> = app
        .db
        .with(|s| s.list())
        .unwrap()
        .into_iter()
        .map(|w| w.name)
        .collect();
    names.sort();
    names
}

/// A workflow's nodes with the Call workflow targets blanked, which are
/// the only config values allowed to differ after an import.
fn without_ids(wf: &Workflow) -> Value {
    let mut wf = wf.clone();
    wf.id = String::new();
    for n in &mut wf.nodes {
        if n.kind == flow_nodes::kinds::CALL_WORKFLOW {
            n.config["workflow"] = json!("");
        }
    }
    serde_json::to_value(wf).unwrap()
}

/// Greet calls Shout by name. Exporting Greet brings Shout along; importing
/// the bundle on another machine saves both under new ids, Greet calls the
/// new Shout, the graphs are the same up to ids, and it runs.
#[tokio::test]
async fn export_then_import_gives_the_same_graphs_and_runs() {
    let here = services();
    let (greet, shout) = (example("cli/greet.json"), example("cli/shout.json"));
    saved(&here, &greet);
    saved(&here, &shout);

    let bundle = export(&here.db, "Greet", "Says hello, loudly")
        .await
        .unwrap();
    assert_eq!(bundle.format, "minicoder-bundle");
    assert_eq!(bundle.version, flow_core::bundle::WORKFLOW_BUNDLE_VERSION);
    assert_eq!(bundle.name, "Greet");
    assert_eq!(bundle.description, "Says hello, loudly");
    assert_eq!(bundle.workflows.len(), 1);
    assert_eq!(bundle.workflows[0].name, "Shout");
    // In the bundle, calls name their target by its id.
    let call = bundle
        .workflow
        .nodes
        .iter()
        .find(|n| n.id == "shout")
        .unwrap();
    assert_eq!(call.config["workflow"], json!("cli-shout"));
    assert!(bundle.requires.connections.is_empty());
    assert!(
        bundle
            .requires
            .node_kinds
            .contains(&"logic.call_workflow".into())
    );

    // Through the file format and into an empty app.
    let bytes = to_bytes(&bundle).unwrap();
    let there = services();
    let report = import(&there.db, parse(&bytes).unwrap()).await.unwrap();
    assert_eq!(report.name, "Greet");
    assert_eq!(report.imported.len(), 2);
    assert!(report.missing_connections.is_empty());
    assert!(report.unknown_kinds.is_empty());
    assert!(report.issues.is_empty(), "{:?}", report.issues);

    let new_greet = there.db.with(|s| s.load(&report.workflow_id)).unwrap();
    let new_shout_id = &report.imported[1].id;
    assert_ne!(new_greet.id, greet.id);
    assert_ne!(new_shout_id, &shout.id);
    let new_shout = there.db.with(|s| s.load(new_shout_id)).unwrap();
    assert_eq!(without_ids(&new_greet), without_ids(&greet));
    assert_eq!(without_ids(&new_shout), without_ids(&shout));
    let call = new_greet.nodes.iter().find(|n| n.id == "shout").unwrap();
    assert_eq!(call.config["workflow"], json!(new_shout_id));

    let record = there
        .runtime
        .start(
            RunRequest::new(new_greet, json!({ "name": "bundle" })),
            Arc::new(|_| {}),
        )
        .unwrap()
        .wait()
        .await
        .unwrap();
    assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
    assert_eq!(
        flow_runtime::shown(&record)[0].value,
        json!("HELLO, BUNDLE!")
    );

    // Importing again keeps both copies apart.
    let again = import(&there.db, parse(&bytes).unwrap()).await.unwrap();
    assert_eq!(again.name, "Greet (2)");
    assert_eq!(again.imported[1].name, "Shout (2)");
    assert_eq!(names(&there), ["Greet", "Greet (2)", "Shout", "Shout (2)"]);
}

/// A workflow that uses a connection as auth and in a template exports
/// the connection's name and kind, and not a byte of its value.
#[tokio::test]
async fn a_bundle_never_holds_a_secret() {
    let app = services();
    let secret = "ghp_s3cr3t-value-that-must-not-leak";
    connections::create(
        &app.db,
        &app.vault,
        NewConnection {
            name: "github".into(),
            kind: ConnectionKind::Bearer,
            header: None,
            host_allowlist: vec!["api.github.com".into()],
        },
        secret,
    )
    .unwrap();
    let wf: Workflow = serde_json::from_value(json!({
        "id": "w", "name": "Issues",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "position": { "x": 0, "y": 0 }, "config": {} },
            { "id": "fetch", "kind": "data.http", "position": { "x": 0, "y": 0 },
              "config": { "url": "https://api.github.com/issues", "auth": "github",
                          "headers": [{ "key": "X-Also", "value": "{{ secrets.github }}" }] } }
        ],
        "edges": [{ "id": "e", "source": "start", "sourcePort": "out", "target": "fetch", "targetPort": "in" }]
    }))
    .unwrap();
    saved(&app, &wf);

    let bundle = export(&app.db, "w", "").await.unwrap();
    assert_eq!(
        bundle.requires.connections,
        [NeededConnection {
            name: "github".into(),
            kind: Some(ConnectionKind::Bearer)
        }]
    );
    let bytes = to_bytes(&bundle).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains(secret));
    assert!(!text.contains("s3cr3t"));
    // Nor the connection's id, which is its keychain entry.
    let id = app.db.with(|s| s.list_connections()).unwrap()[0].id.clone();
    assert!(!text.contains(&id));
}

/// An import whose connection, MCP server and node kind don't exist here
/// still saves the workflow, and says what's missing.
#[tokio::test]
async fn an_import_reports_what_is_missing() {
    let app = services();
    connections::create(
        &app.db,
        &app.vault,
        NewConnection {
            name: "present".into(),
            kind: ConnectionKind::Bearer,
            header: None,
            host_allowlist: vec!["x.io".into()],
        },
        "v",
    )
    .unwrap();
    app.db
        .with(|s| {
            s.save_mcp_server(
                &McpServer {
                    name: "here".into(),
                    transport: McpTransport::Http {
                        url: "http://localhost:1".into(),
                        connection: None,
                    },
                },
                None,
            )
        })
        .unwrap();
    let bundle = json!({
        "format": "minicoder-bundle", "version": 1, "appVersion": "9.9.9",
        "name": "Needs things",
        "workflow": {
            "id": "w", "name": "Needs things",
            "nodes": [
                { "id": "start", "kind": "trigger.manual", "position": { "x": 0, "y": 0 }, "config": {} },
                { "id": "a", "kind": "data.http", "position": { "x": 0, "y": 0 },
                  "config": { "url": "https://api.github.com/{{ secrets.present }}", "auth": "github" } },
                { "id": "b", "kind": "data.mcp_call", "position": { "x": 0, "y": 0 },
                  "config": { "server": "atlas", "tool": "capital_of" } },
                { "id": "c", "kind": "data.mcp_call", "position": { "x": 0, "y": 0 },
                  "config": { "server": "here", "tool": "t" } },
                { "id": "d", "kind": "plugin.ghost", "position": { "x": 0, "y": 0 }, "config": {} }
            ],
            "edges": [
                { "id": "e1", "source": "start", "sourcePort": "out", "target": "a", "targetPort": "in" },
                { "id": "e2", "source": "a", "sourcePort": "out", "target": "b", "targetPort": "in" },
                { "id": "e3", "source": "b", "sourcePort": "out", "target": "d", "targetPort": "in" }
            ]
        },
        "requires": {
            "connections": [{ "name": "github", "kind": "header" }],
            "mcpServers": [{ "name": "atlas", "transport": "stdio" }]
        }
    });
    let report = import(&app.db, from_value(bundle).unwrap()).await.unwrap();
    assert_eq!(
        report.missing_connections,
        [NeededConnection {
            name: "github".into(),
            kind: Some(ConnectionKind::Header)
        }]
    );
    assert_eq!(
        report.missing_mcp_servers,
        [NeededMcpServer {
            name: "atlas".into(),
            transport: Some("stdio".into())
        }]
    );
    assert_eq!(report.unknown_kinds, ["plugin.ghost"]);
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.message.contains("plugin.ghost")),
        "{:?}",
        report.issues
    );
    // Saved anyway, ready to fix.
    let wf = app.db.with(|s| s.load(&report.workflow_id)).unwrap();
    assert_eq!(wf.nodes.len(), 5);
}

#[tokio::test]
async fn refuses_what_it_cannot_read() {
    let err = parse(b"{\"id\":\"w\"}").unwrap_err();
    assert!(err.contains("isn't a Minicoder bundle"), "{err}");
    let err = parse(b"not json").unwrap_err();
    assert!(err.contains("not JSON"), "{err}");
    let newer = json!({ "format": "minicoder-bundle", "version": BUNDLE_VERSION + 1, "appVersion": "9.0.0" });
    let err = from_value(newer).unwrap_err();
    assert!(err.contains("newer Minicoder (9.0.0)"), "{err}");

    // A graph that's broken in itself isn't saved.
    let app = services();
    let cyclic = json!({
        "format": "minicoder-bundle", "version": 1, "appVersion": "0", "name": "Loop",
        "workflow": { "id": "w", "name": "Loop",
            "nodes": [
                { "id": "a", "kind": "data.transform", "position": { "x": 0, "y": 0 } },
                { "id": "b", "kind": "data.transform", "position": { "x": 0, "y": 0 } }
            ],
            "edges": [
                { "id": "e1", "source": "a", "sourcePort": "out", "target": "b", "targetPort": "in" },
                { "id": "e2", "source": "b", "sourcePort": "out", "target": "a", "targetPort": "in" }
            ] }
    });
    let err = import(&app.db, from_value(cyclic).unwrap())
        .await
        .unwrap_err();
    assert!(err.contains("cycle"), "{err}");
    assert!(names(&app).is_empty());
}

#[tokio::test]
async fn exporting_a_call_to_a_missing_workflow_fails() {
    let app = services();
    saved(&app, &example("cli/greet.json"));
    let err = export(&app.db, "cli-greet", "").await.unwrap_err();
    assert!(err.contains("“Shout”, which isn't saved"), "{err}");
    let err = export(&app.db, "Nope", "").await.unwrap_err();
    assert!(err.contains("no saved workflow “Nope”"), "{err}");
}

/// Every template imports cleanly into an empty app.
#[tokio::test]
async fn every_template_imports_without_issues() {
    let app = services();
    let mut names = std::collections::HashSet::new();
    for t in crate::templates::list() {
        assert!(
            names.insert(t.name.clone()),
            "duplicate template: {}",
            t.name
        );
        if t.name.starts_with("GitHub issues digest") {
            assert!(!t.description.contains("docs/"), "{}", t.description);
        }
        let report = crate::templates::use_template(&app.db, &app.mail, &t.id)
            .await
            .unwrap();
        assert!(report.issues.is_empty(), "{}: {:?}", t.id, report.issues);
        assert!(report.unknown_kinds.is_empty(), "{}", t.id);
        assert_eq!(report.imported.len(), 1 + t.sub_workflows.len());
    }
    let digest = crate::templates::list()
        .into_iter()
        .find(|t| t.id == "github-issues-digest")
        .unwrap();
    assert_eq!(digest.requires.connections[0].name, "github");
    let trip = crate::templates::list()
        .into_iter()
        .find(|t| t.id == "capital-day-trip")
        .unwrap();
    assert_eq!(trip.sub_workflows, ["City weather"]);
    assert_eq!(trip.requires.mcp_servers[0].name, "atlas");
}

#[tokio::test]
async fn morning_mail_template_requires_outlook_sign_in() {
    let app = services();
    let report = crate::templates::use_template(&app.db, &app.mail, "morning-mail")
        .await
        .unwrap();
    assert_eq!(
        report.missing_connections,
        [NeededConnection {
            name: "outlook".into(),
            kind: Some(ConnectionKind::Microsoft),
        }]
    );
}

#[test]
fn finds_secret_names_in_templates() {
    let mut out = std::collections::BTreeSet::new();
    secret_names(
        &json!(["{{ secrets.a }} {{secrets.b_2}}", { "x": "mysecrets.c x.secrets.d" }, "secrets.9"]),
        &mut out,
    );
    assert_eq!(out.into_iter().collect::<Vec<_>>(), ["a", "b_2"]);
}
