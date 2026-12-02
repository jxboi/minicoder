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
) -> CopilotResult<Draft> {
    copilot
        .0
        .describe(&prompt, &progress_sink(on_progress))
        .await
}

/// Proposed changes to `workflow` for `prompt`, for the user to review.
#[tauri::command]
pub async fn copilot_edit(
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
pub async fn copilot_fix(
    copilot: State<'_, CopilotState>,
    workflow: Workflow,
    on_progress: Channel<Progress>,
) -> CopilotResult<Proposal> {
    copilot.0.fix(&workflow, &progress_sink(on_progress)).await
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
