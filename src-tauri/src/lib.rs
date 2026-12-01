use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use flow_core::{NodeDescriptor, Workflow};
use flow_engine::{Engine, RunEvent};
use flow_store::{Store, WorkflowSummary};
use serde_json::Value;
use tauri::ipc::Channel;
use tauri::{Manager, State};
use tokio_util::sync::CancellationToken;

/// Errors cross IPC as plain messages; the UI shows them in a toast.
type CmdResult<T> = Result<T, String>;

struct Db(Mutex<Store>);

impl Db {
    fn with<T>(&self, f: impl FnOnce(&Store) -> flow_store::Result<T>) -> CmdResult<T> {
        let store = self.0.lock().map_err(|e| e.to_string())?;
        f(&store).map_err(|e| e.to_string())
    }
}

/// Node types the palette can offer.
#[tauri::command]
fn node_catalog() -> Vec<NodeDescriptor> {
    flow_nodes::catalog()
}

#[tauri::command]
fn workflow_list(db: State<Db>) -> CmdResult<Vec<WorkflowSummary>> {
    db.with(|s| s.list())
}

#[tauri::command]
fn workflow_create(db: State<Db>, name: String) -> CmdResult<Workflow> {
    db.with(|s| s.create(&name))
}

#[tauri::command]
fn workflow_load(db: State<Db>, id: String) -> CmdResult<Workflow> {
    db.with(|s| s.load(&id))
}

#[tauri::command]
fn workflow_save(db: State<Db>, workflow: Workflow) -> CmdResult<()> {
    db.with(|s| s.save(&workflow))
}

#[tauri::command]
fn workflow_rename(db: State<Db>, id: String, name: String) -> CmdResult<()> {
    db.with(|s| s.rename(&id, &name))
}

#[tauri::command]
fn workflow_delete(db: State<Db>, id: String) -> CmdResult<()> {
    db.with(|s| s.delete(&id))
}

/// The engine and the runs in progress, by run id.
struct Runs {
    engine: Engine,
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl Runs {
    fn new() -> Self {
        Self {
            engine: Engine::builtin(),
            active: Arc::default(),
        }
    }
}

/// Validates and starts a run; returns its id. Events stream over
/// `on_event` until `runFinished`. Validation problems come back as the
/// error, one per line.
#[tauri::command]
async fn run_workflow(
    runs: State<'_, Runs>,
    workflow: Workflow,
    input: Option<Value>,
    on_event: Channel<RunEvent>,
) -> CmdResult<String> {
    let sink = Arc::new(move |event: RunEvent| {
        // The window may be gone; the run carries on regardless.
        let _ = on_event.send(event);
    });
    let handle = runs
        .engine
        .start(&workflow, input.unwrap_or(Value::Null), sink)
        .map_err(|e| e.0.join("\n"))?;
    let run_id = handle.run_id.clone();
    let active = runs.active.clone();
    active
        .lock()
        .map_err(|e| e.to_string())?
        .insert(run_id.clone(), handle.canceller());
    let id = run_id.clone();
    tauri::async_runtime::spawn(async move {
        handle.wait().await;
        if let Ok(mut active) = active.lock() {
            active.remove(&id);
        }
    });
    Ok(run_id)
}

/// Cancels a run. Returns false if it already ended.
#[tauri::command]
fn cancel_run(runs: State<Runs>, run_id: String) -> CmdResult<bool> {
    let active = runs.active.lock().map_err(|e| e.to_string())?;
    Ok(match active.get(&run_id) {
        Some(token) => {
            token.cancel();
            true
        }
        None => false,
    })
}

/// Registers the IPC commands. The caller supplies the store (on disk in
/// the app, in memory in tests).
fn with_commands<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        node_catalog,
        workflow_list,
        workflow_create,
        workflow_load,
        workflow_save,
        workflow_rename,
        workflow_delete,
        run_workflow,
        cancel_run,
    ])
}

pub fn run() {
    with_commands(tauri::Builder::default())
        .manage(Runs::new())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let store = Store::open(dir.join("minicoder.db"))?;
            app.manage(Db(Mutex::new(store)));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Minicoder");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use tauri::test::{INVOKE_KEY, get_ipc_response, mock_builder, mock_context, noop_assets};
    use tauri::webview::InvokeRequest;

    fn call(
        webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
        cmd: &str,
        args: Value,
    ) -> Result<Value, Value> {
        get_ipc_response(
            webview,
            InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "tauri://localhost".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(args),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_string(),
            },
        )
        .map(|b| b.deserialize::<Value>().unwrap())
    }

    /// The UI's whole persistence round trip, through real IPC
    /// deserialization (camelCase args, the Workflow wire shape).
    #[test]
    fn workflow_commands_round_trip_over_ipc() {
        let app = with_commands(mock_builder())
            .manage(Db(Mutex::new(Store::open_in_memory().unwrap())))
            .manage(Runs::new())
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();

        let catalog = call(&webview, "node_catalog", json!({})).unwrap();
        assert!(catalog[0]["configSchema"]["properties"].is_object());

        let wf = call(&webview, "workflow_create", json!({ "name": "Digest" })).unwrap();
        let id = wf["id"].as_str().unwrap().to_string();
        let saved = json!({
            "id": id,
            "name": "Digest",
            "nodes": [
                { "id": "a", "kind": "trigger.manual", "position": { "x": 0.0, "y": 0.0 }, "config": {} },
                { "id": "b", "kind": "output.display", "label": "Show", "position": { "x": 300.0, "y": 20.5 }, "config": { "title": "Hi" } }
            ],
            "edges": [{ "id": "e", "source": "a", "sourcePort": "out", "target": "b", "targetPort": "in" }]
        });
        call(&webview, "workflow_save", json!({ "workflow": saved })).unwrap();
        call(
            &webview,
            "workflow_rename",
            json!({ "id": id, "name": "Daily digest" }),
        )
        .unwrap();

        let loaded = call(&webview, "workflow_load", json!({ "id": id })).unwrap();
        assert_eq!(loaded["name"], "Daily digest");
        assert_eq!(loaded["nodes"], saved["nodes"]);
        assert_eq!(loaded["edges"], saved["edges"]);

        let list = call(&webview, "workflow_list", json!({})).unwrap();
        assert_eq!(list[0]["nodeCount"], 2);

        call(&webview, "workflow_delete", json!({ "id": id })).unwrap();
        let err = call(&webview, "workflow_load", json!({ "id": id })).unwrap_err();
        assert!(err.as_str().unwrap().contains("not found"), "{err}");

        let ended = call(&webview, "cancel_run", json!({ "runId": "nope" })).unwrap();
        assert_eq!(ended, json!(false));
    }
}
