use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use flow_ai::{Ai, AiSettings, Keychain, ProviderKind, ProviderStatus};
use flow_copilot::{Copilot, CopilotError, Draft, InputSet, Issue, Progress, Proposal, Suggestion};
use flow_core::{NodeDescriptor, Workflow};
use flow_engine::{Engine, Recorder, RunEvent, RunOptions, RunRecord, RunSummary};
use flow_nodes::Registry;
use flow_store::{Store, WorkflowSummary};
use serde_json::Value;
use tauri::ipc::Channel;
use tauri::{Manager, State};
use tokio_util::sync::CancellationToken;

/// Errors cross IPC as plain messages; the UI shows them in a toast.
type CmdResult<T> = Result<T, String>;

#[derive(Clone)]
struct Db(Arc<Mutex<Store>>);

impl Db {
    fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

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

/// A workflow's past runs, newest first.
#[tauri::command]
fn run_list(db: State<Db>, workflow_id: String) -> CmdResult<Vec<RunSummary>> {
    db.with(|s| s.list_runs(&workflow_id))
}

/// One past run with its per-node traces.
#[tauri::command]
fn run_load(db: State<Db>, id: String) -> CmdResult<RunRecord> {
    db.with(|s| s.load_run(&id))
}

#[tauri::command]
fn run_delete(db: State<Db>, id: String) -> CmdResult<()> {
    db.with(|s| s.delete_run(&id))
}

/// The engine and the runs in progress, by run id.
struct Runs {
    engine: Engine,
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl Runs {
    fn new(ai: Arc<Ai>) -> Self {
        Self {
            engine: Engine::new(Arc::new(Registry::builtin_with(ai))),
            active: Arc::default(),
        }
    }
}

/// Model access: settings (saved as JSON next to the database) and API keys
/// (in the OS keychain). Keys go in through `ai_set_key` and never come
/// back out; the UI only learns whether each provider has one.
struct AiState {
    ai: Arc<Ai>,
    settings_path: Option<PathBuf>,
}

impl AiState {
    fn load(dir: Option<PathBuf>, keys: Arc<dyn flow_ai::KeyStore>) -> Self {
        let settings_path = dir.map(|d| d.join("ai-settings.json"));
        let settings = settings_path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            ai: Arc::new(Ai::new(keys, settings)),
            settings_path,
        }
    }
}

fn provider(id: &str) -> CmdResult<ProviderKind> {
    ProviderKind::parse(id).ok_or_else(|| format!("unknown provider `{id}`"))
}

#[tauri::command]
fn ai_settings(ai: State<AiState>) -> AiSettings {
    ai.ai.settings()
}

#[tauri::command]
fn ai_save_settings(ai: State<AiState>, settings: AiSettings) -> CmdResult<()> {
    if let Some(path) = &ai.settings_path {
        let json = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())?;
    }
    ai.ai.set_settings(settings);
    Ok(())
}

/// Which providers have a key. Never the keys themselves.
#[tauri::command]
fn ai_providers(ai: State<AiState>) -> CmdResult<Vec<ProviderStatus>> {
    ai.ai.status().map_err(|e| e.to_string())
}

/// Stores a key in the keychain and returns the updated statuses.
#[tauri::command]
fn ai_set_key(ai: State<AiState>, provider: String, key: String) -> CmdResult<Vec<ProviderStatus>> {
    ai.ai
        .set_key(self::provider(&provider)?, &key)
        .map_err(|e| e.to_string())?;
    ai_providers(ai)
}

#[tauri::command]
fn ai_clear_key(ai: State<AiState>, provider: String) -> CmdResult<Vec<ProviderStatus>> {
    ai.ai
        .clear_key(self::provider(&provider)?)
        .map_err(|e| e.to_string())?;
    ai_providers(ai)
}

/// Validates and starts a run (or, with `options.from`, a re-run from one
/// node); returns its id. Events stream over `on_event` until
/// `runFinished`, by which time the run is in the history. Validation
/// problems come back as the error, one per line.
#[tauri::command]
async fn run_workflow(
    runs: State<'_, Runs>,
    db: State<'_, Db>,
    workflow: Workflow,
    input: Option<Value>,
    options: Option<RunOptions>,
    on_event: Channel<RunEvent>,
) -> CmdResult<String> {
    let input = input.unwrap_or(Value::Null);
    let options = options.unwrap_or_default();
    let recorder = Mutex::new(Some(Recorder::new(
        workflow.clone(),
        input.clone(),
        options.from.clone(),
    )));
    let db = db.inner().clone();
    let sink = Arc::new(move |event: RunEvent| {
        if let Ok(mut slot) = recorder.lock() {
            if let Some(r) = slot.as_mut() {
                r.apply(&event);
            }
            // Saved before the UI hears the run ended, so its history
            // refresh finds it.
            if matches!(event, RunEvent::RunFinished { .. }) {
                if let Some(record) = slot.take().map(Recorder::finish) {
                    if let Err(e) = db.with(|s| s.save_run(&record)) {
                        eprintln!("couldn't save run {}: {e}", record.id);
                    }
                }
            }
        }
        // The window may be gone; the run carries on regardless.
        let _ = on_event.send(event);
    });
    let handle = runs
        .engine
        .start_with(&workflow, input, options, sink)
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

/// The AI copilot. It reads keys through the shared [`Ai`], so they stay
/// in Rust like everywhere else.
struct CopilotState(Copilot);

type CopilotResult<T> = Result<T, CopilotError>;

/// Problems that would stop a workflow from running (structure, ports,
/// config), with nodes named by label.
#[tauri::command]
fn copilot_validate(copilot: State<CopilotState>, workflow: Workflow) -> Vec<Issue> {
    copilot.0.validate(&workflow)
}

fn progress_sink(channel: Channel<Progress>) -> impl Fn(Progress) + Send + Sync {
    move |p| {
        let _ = channel.send(p);
    }
}

/// A new workflow from a description; progress streams over `on_progress`.
#[tauri::command]
async fn copilot_describe(
    copilot: State<'_, CopilotState>,
    prompt: String,
    on_progress: Channel<Progress>,
) -> CopilotResult<Draft> {
    copilot
        .0
        .describe(&prompt, &progress_sink(on_progress))
        .await
}

/// Proposed changes to `workflow` for `prompt`, for the user to review.
#[tauri::command]
async fn copilot_edit(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    prompt: String,
    on_progress: Channel<Progress>,
) -> CopilotResult<Proposal> {
    copilot
        .0
        .edit(&workflow, &prompt, &progress_sink(on_progress))
        .await
}

/// Proposed changes that fix `workflow`'s validation errors.
#[tauri::command]
async fn copilot_fix(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    on_progress: Channel<Progress>,
) -> CopilotResult<Proposal> {
    copilot.0.fix(&workflow, &progress_sink(on_progress)).await
}

#[tauri::command]
async fn copilot_suggest(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    node_id: String,
) -> CopilotResult<Vec<Suggestion>> {
    copilot.0.suggest(&workflow, &node_id).await
}

#[tauri::command]
async fn copilot_explain(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    node_id: String,
) -> CopilotResult<String> {
    copilot.0.explain(&workflow, &node_id).await
}

/// Values for the Preview page's input form.
#[tauri::command]
async fn copilot_test_inputs(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
) -> CopilotResult<Vec<InputSet>> {
    copilot.0.test_inputs(&workflow).await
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
        run_list,
        run_load,
        run_delete,
        ai_settings,
        ai_save_settings,
        ai_providers,
        ai_set_key,
        ai_clear_key,
        copilot_validate,
        copilot_describe,
        copilot_edit,
        copilot_fix,
        copilot_suggest,
        copilot_explain,
        copilot_test_inputs,
    ])
}

pub fn run() {
    with_commands(tauri::Builder::default())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let store = Store::open(dir.join("minicoder.db"))?;
            app.manage(Db::new(store));
            let keys = Arc::new(Keychain::new(app.config().identifier.clone()));
            let ai = AiState::load(Some(dir), keys);
            app.manage(Runs::new(ai.ai.clone()));
            app.manage(CopilotState(Copilot::new(ai.ai.clone())));
            app.manage(ai);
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
            .manage(Db::new(Store::open_in_memory().unwrap()))
            .manage(Runs::new(Arc::new(Ai::offline())))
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

        let runs = call(&webview, "run_list", json!({ "workflowId": id })).unwrap();
        assert_eq!(runs, json!([]));
        let err = call(&webview, "run_load", json!({ "id": "nope" })).unwrap_err();
        assert!(err.as_str().unwrap().contains("not found"), "{err}");
    }

    /// Keys go in, only `hasKey` comes out; settings round-trip.
    #[test]
    fn ai_commands_never_return_keys() {
        let ai = AiState::load(None, Arc::new(flow_ai::MemoryKeys::default()));
        let app = with_commands(mock_builder())
            .manage(Runs::new(ai.ai.clone()))
            .manage(ai)
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();

        let before = call(&webview, "ai_providers", json!({})).unwrap();
        assert_eq!(before[0]["provider"], "openrouter");
        assert_eq!(before[0]["hasKey"], false);
        assert_eq!(before[3]["provider"], "ollama");
        assert_eq!(before[3]["needsKey"], false);

        let after = call(
            &webview,
            "ai_set_key",
            json!({ "provider": "openrouter", "key": "sk-or-secret" }),
        )
        .unwrap();
        assert_eq!(after[0]["hasKey"], true);
        assert!(!after.to_string().contains("sk-or-secret"));

        let cleared = call(
            &webview,
            "ai_clear_key",
            json!({ "provider": "openrouter" }),
        )
        .unwrap();
        assert_eq!(cleared[0]["hasKey"], false);
        assert!(call(&webview, "ai_clear_key", json!({ "provider": "x" })).is_err());

        let mut settings = call(&webview, "ai_settings", json!({})).unwrap();
        assert_eq!(settings["defaultProvider"], "openrouter");
        assert_eq!(settings["openrouterModel"], "anthropic/claude-sonnet-5.5");
        settings["defaultProvider"] = json!("ollama");
        settings["ollamaUrl"] = json!("http://10.0.0.2:11434");
        call(
            &webview,
            "ai_save_settings",
            json!({ "settings": settings }),
        )
        .unwrap();
        let saved = call(&webview, "ai_settings", json!({})).unwrap();
        assert_eq!(saved["defaultProvider"], "ollama");
        assert_eq!(saved["ollamaUrl"], "http://10.0.0.2:11434");
    }
    /// Copilot commands over IPC: typed errors (a missing key is its own
    /// kind, so the UI can offer to add one) and scripted model replies.
    #[test]
    fn copilot_commands_over_ipc() {
        let build = |ai: Arc<Ai>| {
            let app = with_commands(mock_builder())
                .manage(CopilotState(Copilot::new(ai)))
                .build(mock_context(noop_assets()))
                .unwrap();
            tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
                .build()
                .unwrap()
        };
        let workflow = json!({
            "id": "wf", "name": "W",
            "nodes": [
                { "id": "a", "kind": "trigger.manual", "position": { "x": 0.0, "y": 0.0 }, "config": {} },
                { "id": "b", "kind": "output.display", "label": "Show", "position": { "x": 0.0, "y": 0.0 }, "config": { "format": "loud" } }
            ],
            "edges": [{ "id": "e", "source": "a", "sourcePort": "out", "target": "b", "targetPort": "in" }]
        });

        let offline = build(Arc::new(Ai::offline()));
        let issues = call(
            &offline,
            "copilot_validate",
            json!({ "workflow": workflow }),
        )
        .unwrap();
        assert_eq!(issues[0]["node"], "b");
        assert!(
            issues[0]["message"]
                .as_str()
                .unwrap()
                .starts_with("“Show”: setting `format`")
        );
        let err = call(
            &offline,
            "copilot_explain",
            json!({ "workflow": workflow, "nodeId": "b" }),
        )
        .unwrap_err();
        assert_eq!(err["kind"], "missingKey");
        assert_eq!(err["provider"], "openrouter");

        let scripted = flow_ai::testing::Scripted::new().text("Shows the input.");
        let online = build(Arc::new(Ai::with_provider(Arc::new(scripted))));
        let text = call(
            &online,
            "copilot_explain",
            json!({ "workflow": workflow, "nodeId": "b" }),
        )
        .unwrap();
        assert_eq!(text, "Shows the input.");
        let err = call(
            &online,
            "copilot_suggest",
            json!({ "workflow": workflow, "nodeId": "b" }),
        )
        .unwrap_err();
        assert_eq!(err["kind"], "badRequest");
    }
}
