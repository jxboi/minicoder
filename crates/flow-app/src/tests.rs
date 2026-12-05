use std::sync::Arc;

use flow_core::Workflow;
use flow_core::run::RunRecord;
use flow_trigger::WorkflowTriggers;
use serde_json::json;

use super::*;

struct Silent;

impl TriggerHost for Silent {
    fn run_finished(&self, _: &RunRecord) {}
    fn status_changed(&self, _: &WorkflowTriggers) {}
}

fn services(store: Store) -> AppServices {
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    AppServices::build(AppConfig {
        github_api: flow_nodes::nodes::github::GITHUB_API.into(),
        microsoft: flow_nodes::oauth::Microsoft::default(),
        google: flow_nodes::oauth::Google::default(),
        notion_api: flow_nodes::nodes::notion::NOTION_API.into(),
        store,
        ai: AiState::load(None, keys.clone()),
        vault: Vault(keys),
        data_dir: None,
        home: None,
        notifier: None,
        host: Arc::new(Silent),
        on_run_saved: None,
        plugins_dir: None,
        supervisor: crate::supervisor::Supervisor::off("tests"),
    })
}

/// A daily schedule: no port to collide on, and it never fires in a test.
fn scheduled() -> Workflow {
    serde_json::from_value(json!({
        "id": "daily",
        "name": "Daily",
        "nodes": [
            { "id": "tick", "kind": "trigger.schedule", "position": { "x": 0, "y": 0 },
              "config": { "cron": "0 9 * * *", "timezone": "UTC" } },
            { "id": "show", "kind": "output.display", "position": { "x": 0, "y": 0 }, "config": {} }
        ],
        "edges": [{ "id": "e", "source": "tick", "sourcePort": "out", "target": "show", "targetPort": "in" }]
    }))
    .unwrap()
}

/// Whoever turns triggers on (the app, `minicoder-cli serve`), the switch
/// is saved and the next start turns the same ones back on.
#[tokio::test]
async fn the_trigger_switch_is_saved_and_restored() {
    let path = std::env::temp_dir().join(format!("flow-app-triggers-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let app = services(Store::open(&path).unwrap());
        app.db.with(|s| s.import(&scheduled())).unwrap();
        let on = triggers::enable(&app.db, &app.triggers, "daily")
            .await
            .unwrap();
        assert!(on.enabled);
        assert_eq!(app.db.with(|s| s.triggers_enabled()).unwrap(), ["daily"]);
        app.triggers.disable("daily").await;
    }

    let app = services(Store::open(&path).unwrap());
    let restored = triggers::restore(&app.db, &app.triggers).await;
    assert_eq!(restored.len(), 1);
    assert!(restored[0].1.as_ref().unwrap().enabled);
    assert!(app.triggers.status("daily").enabled);

    let off = triggers::disable(&app.db, &app.triggers, "daily")
        .await
        .unwrap();
    assert!(!off.enabled);
    assert!(app.db.with(|s| s.triggers_enabled()).unwrap().is_empty());
    drop(app);
    let _ = std::fs::remove_file(&path);
}

/// Saving a workflow whose last trigger was removed turns its switch off.
#[tokio::test]
async fn saving_without_triggers_turns_the_switch_off() {
    let app = services(Store::open_in_memory().unwrap());
    let mut wf = scheduled();
    app.db.with(|s| s.import(&wf)).unwrap();
    triggers::enable(&app.db, &app.triggers, "daily")
        .await
        .unwrap();

    wf.nodes.retain(|n| n.id != "tick");
    wf.edges.clear();
    triggers::save_workflow(&app.db, &app.triggers, wf)
        .await
        .unwrap();
    assert!(!app.triggers.status("daily").enabled);
    assert!(app.db.with(|s| s.triggers_enabled()).unwrap().is_empty());
}

#[test]
fn the_data_folder_is_named_after_the_app() {
    if let Some(dir) = default_data_dir() {
        assert!(dir.ends_with(APP_ID), "{}", dir.display());
    }
}

/// Installing a plugin reaches every service at once: the catalog, the
/// copilot's validator and the runtime. Removing it takes its nodes away.
#[tokio::test(flavor = "multi_thread")]
async fn plugins_reach_the_catalog_copilot_and_runtime() {
    let s = services(Store::open_in_memory().unwrap());
    let wf: Workflow =
        serde_json::from_str(include_str!("../../../docs/examples/plugins/headline.json")).unwrap();
    let before = s.catalog().len();
    assert!(!s.copilot.validate(&wf).is_empty(), "no plugin yet");

    let wasm = include_bytes!("../../../docs/examples/plugins/text-tools.wasm");
    let info = s.plugins.install(wasm).unwrap();
    assert_eq!(info.id, "text-tools");
    assert_eq!(s.plugins.dir(), None);
    assert_eq!(s.catalog().len(), before + 2);
    assert_eq!(s.copilot.validate(&wf), vec![]);

    let started = s
        .runtime
        .start(
            flow_runtime::RunRequest::new(wf.clone(), json!({ "title": "Two words" })),
            Arc::new(|_| {}),
        )
        .unwrap();
    let record = started.wait().await.unwrap();
    assert_eq!(record.status, flow_core::run::RunStatus::Succeeded);
    let shown: Vec<_> = flow_runtime::shown(&record)
        .into_iter()
        .map(|s| s.value)
        .collect();
    assert!(shown.contains(&json!("/posts/two-words")), "{shown:?}");
    assert!(shown.contains(&json!(2)), "{shown:?}");

    s.plugins.remove("text-tools").unwrap();
    assert_eq!(s.catalog().len(), before);
    assert!(!s.copilot.validate(&wf).is_empty());
    assert!(
        s.runtime
            .start(
                flow_runtime::RunRequest::new(wf, json!({})),
                Arc::new(|_| {})
            )
            .is_err()
    );
}
