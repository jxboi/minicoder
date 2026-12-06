//! Paused runs: what they wait for, where to answer them, and answering an
//! approval from inside the app.

use std::sync::Arc;

use flow_core::run::{Answer, Wait, WaitKind};
use flow_runtime::Runtime;
use flow_trigger::TriggerHub;
use serde::Serialize;
use ts_rs::TS;

use crate::db::AppResult;

/// An open wait, with where to answer it outside the app.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OpenWait {
    pub run_id: String,
    pub workflow_id: String,
    pub wait: Wait,
    /// The signed approval link (or, for a form wait, answer link), while
    /// the webhook server listens.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub link: Option<String>,
    /// For a webhook wait: the URL that resumes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

/// Every open wait, oldest first.
pub async fn open(runtime: &Runtime, hub: &TriggerHub) -> Vec<OpenWait> {
    let mut out = Vec::new();
    for (run_id, wait) in runtime.waits().open() {
        let workflow_id = runtime
            .history_run(&run_id)
            .map(|r| r.workflow_id)
            .unwrap_or_default();
        let (link, url) = match wait.kind {
            WaitKind::Approval => (hub.approval_url(&run_id, &wait.key).await, None),
            WaitKind::Form => (hub.answer_url(&run_id, &wait.key).await, None),
            WaitKind::Webhook => {
                let key = wait.correlation.clone().unwrap_or_default();
                (None, hub.wait_url(&key).await)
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
    out
}

/// Answers a wait from inside the app (`via` says which part): an
/// approval with `choice`, a Wait for answers node with `data`, the
/// answers keyed by field (checked against its fields; what's wrong comes
/// back as the error). A run saved as waiting that isn't going yet is
/// picked up from its checkpoint.
pub fn answer(
    runtime: &Runtime,
    run_id: &str,
    key: &str,
    choice: Option<String>,
    comment: Option<String>,
    data: serde_json::Value,
    via: &str,
) -> AppResult<()> {
    let answer = Answer {
        choice: choice.filter(|c| !c.is_empty()),
        comment: comment.filter(|c| !c.trim().is_empty()),
        via: via.into(),
        data,
    };
    runtime.answer(run_id, key, answer, Arc::new(|_| {}))
}
