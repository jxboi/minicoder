//! Paused runs: what they wait for, answering them from Preview, and how
//! the app hears about them (a notification per approval, `waits-changed`
//! and `run-saved` events for the UI).

use std::sync::Arc;

use flow_core::run::{Answer, RunRecord, Wait, WaitKind};
use flow_engine::WaitChange;
use flow_runtime::{RunHistory, Runtime};
use serde::Serialize;
use tauri::{Emitter, State};
use ts_rs::TS;

use crate::CmdResult;
use crate::commands::trigger::Triggers;
use crate::db::Db;

/// An open wait, with where to answer it outside the app.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OpenWait {
    pub run_id: String,
    pub workflow_id: String,
    pub wait: Wait,
    /// The signed approval link, while the webhook server listens.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub link: Option<String>,
    /// For a webhook wait: the URL that resumes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

/// Runs are saved to the store; the UI hears `run-saved` after each save
/// (a checkpoint or the end), so history shows paused runs as they pause.
pub struct AppHistory<R: tauri::Runtime> {
    pub db: Db,
    pub app: tauri::AppHandle<R>,
}

impl<R: tauri::Runtime> RunHistory for AppHistory<R> {
    fn save_run(&self, record: &RunRecord) {
        self.db.save_run(record);
        let _ = self.app.emit("run-saved", record.summary());
    }

    fn load_run(&self, id: &str) -> Option<RunRecord> {
        self.db.load_run(id)
    }

    fn unfinished_runs(&self) -> Vec<RunRecord> {
        self.db.unfinished_runs()
    }
}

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
    let mut out = Vec::new();
    for (run_id, wait) in runtime.waits().open() {
        let workflow_id = runtime
            .history_run(&run_id)
            .map(|r| r.workflow_id)
            .unwrap_or_default();
        let (link, url) = match wait.kind {
            WaitKind::Approval => (triggers.hub.approval_url(&run_id, &wait.key).await, None),
            WaitKind::Webhook => {
                let key = wait.correlation.clone().unwrap_or_default();
                (None, triggers.hub.wait_url(&key).await)
            }
        };
        out.push(OpenWait {
            run_id,
            workflow_id,
            wait,
            link,
            url,
        });
    }
    Ok(out)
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
    let answer = Answer {
        choice: Some(choice),
        comment: comment.filter(|c| !c.trim().is_empty()),
        via: "preview".into(),
        data: serde_json::Value::Null,
    };
    runtime.answer(&run_id, &key, answer, Arc::new(|_| {}))
}
