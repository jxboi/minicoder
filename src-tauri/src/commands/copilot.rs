//! The AI copilot: build, edit, fix and explain workflows by prompt.

use flow_copilot::{Copilot, CopilotError, Draft, InputSet, Issue, Progress, Proposal, Suggestion};
use flow_core::Workflow;
use tauri::State;
use tauri::ipc::Channel;

/// The AI copilot. It reads keys through the shared [`Ai`], so they stay
/// in Rust like everywhere else.
pub struct CopilotState(pub Copilot);

type CopilotResult<T> = Result<T, CopilotError>;

/// Problems that would stop a workflow from running (structure, ports,
/// config), with nodes named by label.
#[tauri::command]
pub fn copilot_validate(copilot: State<CopilotState>, workflow: Workflow) -> Vec<Issue> {
    copilot.0.validate(&workflow)
}

fn progress_sink(channel: Channel<Progress>) -> impl Fn(Progress) + Send + Sync {
    move |p| {
        let _ = channel.send(p);
    }
}

/// A new workflow from a description; progress streams over `on_progress`.
#[tauri::command]
pub async fn copilot_describe(
    copilot: State<'_, CopilotState>,
    prompt: String,
    on_progress: Channel<Progress>,
    request: Option<String>,
) -> CopilotResult<Draft> {
    let c = &copilot.0;
    c.tracked(
        request.as_deref(),
        c.describe(&prompt, &progress_sink(on_progress)),
    )
    .await
}

/// Proposed changes to `workflow` for `prompt`, for the user to review.
#[tauri::command]
pub async fn copilot_edit(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    prompt: String,
    on_progress: Channel<Progress>,
    request: Option<String>,
) -> CopilotResult<Proposal> {
    let c = &copilot.0;
    c.tracked(
        request.as_deref(),
        c.edit(&workflow, &prompt, &progress_sink(on_progress)),
    )
    .await
}

/// Proposed changes that fix `workflow`'s validation errors.
#[tauri::command]
pub async fn copilot_fix(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    on_progress: Channel<Progress>,
    request: Option<String>,
) -> CopilotResult<Proposal> {
    let c = &copilot.0;
    c.tracked(
        request.as_deref(),
        c.fix(&workflow, &progress_sink(on_progress)),
    )
    .await
}

/// Stops a describe, edit or fix request, model call included. False if
/// it had already finished.
#[tauri::command]
pub fn copilot_cancel(copilot: State<CopilotState>, request: String) -> bool {
    copilot.0.cancel(&request)
}

#[tauri::command]
pub async fn copilot_suggest(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    node_id: String,
) -> CopilotResult<Vec<Suggestion>> {
    copilot.0.suggest(&workflow, &node_id).await
}

#[tauri::command]
pub async fn copilot_explain(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    node_id: String,
) -> CopilotResult<String> {
    copilot.0.explain(&workflow, &node_id).await
}

/// Values for the Preview page's input form.
#[tauri::command]
pub async fn copilot_test_inputs(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
) -> CopilotResult<Vec<InputSet>> {
    copilot.0.test_inputs(&workflow).await
}

#[tauri::command]
pub async fn chat(
    db: State<'_, flow_app::Db>,
    triggers: State<'_, crate::commands::trigger::Triggers>,
    copilot: State<'_, CopilotState>,
    input: flow_app::chat::Request,
) -> Result<serde_json::Value, String> {
    flow_app::chat::handle(&db, &triggers.hub, &copilot.0, input).await
}
