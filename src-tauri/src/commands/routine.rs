//! Published routines: publish, pause, resume, unpublish, rerun, and the
//! **Live** and **History** views (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 3),
//! and saved workflow tests (Phase 6).

use flow_app::cases::{CaseDraft, NewCase, TestCase, TestReport};
use flow_app::labels::{InboxPage, LabelProposal};
use flow_app::routines::{
    PublishResult, QueueItem, RoutineRun, RoutineSettings, RoutineStatus, Routines, RunnerStatus,
};
use tauri::State;

use crate::CmdResult;

/// Publishes the workflow's saved draft as its active revision once its
/// saved tests pass on it (Phase 7); the background runner runs it from
/// then on. A failed check comes back with `published: false`.
#[tauri::command]
pub async fn routine_publish(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<PublishResult> {
    routines.publish(&workflow_id).await
}

#[tauri::command]
pub async fn routine_pause(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.pause(&workflow_id).await
}

#[tauri::command]
pub async fn routine_resume(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.resume(&workflow_id).await
}

#[tauri::command]
pub async fn routine_unpublish(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.unpublish(&workflow_id).await
}

/// **Live** for one workflow (published or not).
#[tauri::command]
pub async fn routine_status(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<RoutineStatus> {
    routines.status(&workflow_id).await
}

/// **Live** for every published routine.
#[tauri::command]
pub async fn routine_list(routines: State<'_, Routines>) -> CmdResult<Vec<RoutineStatus>> {
    routines.statuses().await
}

#[tauri::command]
pub async fn routine_history(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<Vec<RoutineRun>> {
    routines.history(&workflow_id).await
}

/// The labels a routine's digests suggested, newest first (Phase 4).
#[tauri::command]
pub async fn label_proposals(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<Vec<LabelProposal>> {
    routines.label_proposals(&workflow_id).await
}

/// One page of **Inbox**: every routine's pending label suggestions.
#[tauri::command]
pub async fn inbox(
    routines: State<'_, Routines>,
    after: Option<String>,
    limit: Option<usize>,
) -> CmdResult<InboxPage> {
    routines.inbox(after.as_deref(), limit).await
}

/// Approves or skips a suggested label, from **Live** or **Inbox**.
#[tauri::command]
pub async fn label_decide(
    routines: State<'_, Routines>,
    id: String,
    approve: bool,
) -> CmdResult<LabelProposal> {
    routines.decide_label(&id, approve).await
}

/// Marks a possible reply reviewed, from **Inbox**, for the question the
/// person saw (`message_id`).
#[tauri::command]
pub async fn reply_review(
    routines: State<'_, Routines>,
    id: String,
    message_id: String,
) -> CmdResult<flow_store::replies::Reviewed> {
    routines.review_reply(&id, &message_id).await
}

/// Marks a flagged Notion page reviewed, from **Inbox**, for the raise the
/// person saw (`raised_at`).
#[tauri::command]
pub async fn page_review(
    routines: State<'_, Routines>,
    id: String,
    raised_at: String,
) -> CmdResult<flow_store::page_items::PageReviewed> {
    routines.review_page(&id, &raised_at).await
}

/// A possible reply and its local draft, for **Draft reply**.
#[tauri::command]
pub async fn reply_draft(
    routines: State<'_, Routines>,
    id: String,
) -> CmdResult<flow_store::replies::DraftView> {
    routines.reply_draft(&id).await
}

/// Saves the draft reply to `message_id`. Local only: nothing is sent.
#[tauri::command]
pub async fn reply_draft_save(
    routines: State<'_, Routines>,
    id: String,
    message_id: String,
    body: String,
) -> CmdResult<flow_store::replies::DraftView> {
    routines.save_reply_draft(&id, &message_id, &body).await
}

#[tauri::command]
pub async fn reply_draft_discard(
    routines: State<'_, Routines>,
    id: String,
) -> CmdResult<flow_store::replies::DraftView> {
    routines.discard_reply_draft(&id).await
}

/// Proposes sending a draft reply (docs/EMAIL-CONNECTOR-PLAN.md, Phase
/// 5): nothing is sent until it's approved.
#[tauri::command]
pub async fn reply_propose(
    routines: State<'_, Routines>,
    id: String,
) -> CmdResult<flow_store::outbox::OutboxEmail> {
    routines.propose_reply(&id).await
}

/// Approves and sends a proposed email, as the approval shown.
#[tauri::command]
pub async fn email_approve(
    routines: State<'_, Routines>,
    id: String,
    approval: String,
) -> CmdResult<flow_store::outbox::OutboxEmail> {
    routines.approve_email(&id, &approval).await
}

#[tauri::command]
pub async fn email_reject(
    routines: State<'_, Routines>,
    id: String,
) -> CmdResult<flow_store::outbox::OutboxEmail> {
    routines.reject_email(&id).await
}

/// Sends a failed or uncertain email again, as approved on seeing attempt
/// `attempts`.
#[tauri::command]
pub async fn email_send_again(
    routines: State<'_, Routines>,
    id: String,
    attempts: i64,
) -> CmdResult<flow_store::outbox::OutboxEmail> {
    routines.send_email_again(&id, attempts).await
}

/// Edits a mini app email waiting for approval: it needs a new approval.
#[tauri::command]
pub async fn email_edit(
    routines: State<'_, Routines>,
    id: String,
    subject: String,
    body: String,
) -> CmdResult<flow_store::outbox::OutboxEmail> {
    routines.edit_email(&id, &subject, &body).await
}

/// Looks in Sent Items for an uncertain email.
#[tauri::command]
pub async fn email_check_sent(
    routines: State<'_, Routines>,
    id: String,
) -> CmdResult<flow_store::outbox::OutboxEmail> {
    routines.check_sent_items(&id).await
}

/// Queues an interrupted run again.
#[tauri::command]
pub async fn routine_rerun(routines: State<'_, Routines>, run_id: String) -> CmdResult<QueueItem> {
    routines.rerun(&run_id).await
}

#[tauri::command]
pub async fn runner_status(routines: State<'_, Routines>) -> CmdResult<RunnerStatus> {
    Ok(routines.runner().await)
}

/// Installs, reloads or removes the runner's agent to match the routines.
#[tauri::command]
pub async fn runner_repair(routines: State<'_, Routines>) -> CmdResult<RunnerStatus> {
    Ok(routines.repair().await)
}

/// The settings for published routines (published webhooks,
/// the runner's webhook port, the queue's capacity).
#[tauri::command]
pub fn routine_settings(routines: State<'_, Routines>) -> RoutineSettings {
    routines.settings()
}

/// Saves them; a running runner picks them up within 5 seconds.
#[tauri::command]
pub fn routine_save_settings(
    routines: State<'_, Routines>,
    settings: RoutineSettings,
) -> CmdResult<()> {
    routines.save_settings(settings)
}

/// **Save as test**: a History run as a test case to review.
#[tauri::command]
pub async fn test_capture(routines: State<'_, Routines>, run_id: String) -> CmdResult<CaseDraft> {
    routines.capture_test(&run_id).await
}

/// Saves a reviewed test case (redacted values replaced first).
#[tauri::command]
pub async fn test_save(routines: State<'_, Routines>, case: NewCase) -> CmdResult<TestCase> {
    routines.save_test(case).await
}

/// A workflow's saved tests.
#[tauri::command]
pub async fn test_list(
    routines: State<'_, Routines>,
    workflow_id: String,
) -> CmdResult<Vec<TestCase>> {
    routines.tests(&workflow_id).await
}

#[tauri::command]
pub async fn test_delete(routines: State<'_, Routines>, test_id: String) -> CmdResult<()> {
    routines.delete_test(&test_id).await
}

/// Runs a workflow's saved tests (all, or `testIds`) against its draft.
#[tauri::command]
pub async fn test_run(
    routines: State<'_, Routines>,
    workflow_id: String,
    test_ids: Option<Vec<String>>,
) -> CmdResult<TestReport> {
    routines.run_tests(&workflow_id, test_ids.as_deref()).await
}
