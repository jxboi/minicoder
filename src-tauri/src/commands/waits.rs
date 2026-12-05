//! Paused runs: what they wait for, answering them from Preview, and how
//! the app hears about them (a notification per approval, `waits-changed`
//! and `run-saved` events for the UI).

use std::sync::Arc;

pub use flow_app::waits::OpenWait;
use flow_core::run::WaitKind;
use flow_engine::WaitChange;
use flow_runtime::Runtime;
use tauri::{Emitter, State};

use crate::CmdResult;
use crate::commands::trigger::Triggers;

/// Tells the UI when waits open or close, and shows a notification for
/// each approval that opens.
pub fn watch<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    runtime: &Runtime,
    notifier: Option<Arc<dyn flow_nodes::Notifier>>,
) {
    let app = app.clone();
    let names = runtime.clone();
    runtime.waits().subscribe(move |change| {
        let _ = app.emit("waits-changed", ());
        let (Some(notifier), WaitChange::Opened { run_id, wait }) = (&notifier, change) else {
            return;
        };
        if wait.kind != WaitKind::Approval {
            return;
        }
        let workflow = names
            .history_run(run_id)
            .map(|r| r.workflow.name)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "A workflow".into());
        let body: String = wait.message.chars().take(180).collect();
        let _ = notifier.notify(
            &format!("{workflow} needs your approval"),
            &format!("{body}\n\nAnswer in Preview, or with the approval link there."),
        );
    });
}

/// Every open wait, oldest first.
#[tauri::command]
pub async fn waits_list(
    runtime: State<'_, Runtime>,
    triggers: State<'_, Triggers>,
) -> CmdResult<Vec<OpenWait>> {
    Ok(flow_app::waits::open(&runtime, &triggers.hub).await)
}

/// Answers an approval from Preview. A run saved as waiting that isn't
/// going yet is picked up from its checkpoint.
#[tauri::command]
pub fn run_answer(
    runtime: State<'_, Runtime>,
    run_id: String,
    key: String,
    choice: String,
    comment: Option<String>,
) -> CmdResult<()> {
    flow_app::waits::answer(&runtime, &run_id, &key, choice, comment, "preview")
}
