//! `POST /api/<command>`: the desktop app's IPC commands, by the same names
//! and with the same arguments (a JSON object of camelCase fields). Each
//! maps its arguments to a service call, as `src-tauri/src/commands` does.
//!
//! A command that answers answers `200` with its value. One that fails
//! answers `400` with its error: a message string, or a `CopilotError`
//! object for the copilot. An unknown command is a `404`.
//!
//! The commands that take a Tauri channel stream instead: `run_workflow`
//! answers the run's id, and its events come from
//! `GET /api/runs/<id>/events`; `copilot_describe`, `copilot_edit` and
//! `copilot_fix` answer SSE: `progress` events, then one `result` or
//! `error`.

use std::convert::Infallible;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use flow_ai::{AiSettings, ProviderKind};
use flow_app::connections::{self, NewConnection};
use flow_copilot::{CopilotError, Progress};
use flow_core::{Connection, ConnectionKind, McpServer, Workflow};
use flow_engine::RunOptions;
use flow_nodes::McpServers;
use flow_runtime::RunRequest;
use flow_trigger::TriggerSettings;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::Shared;

/// A failed command: the status and the error value the UI receives.
pub(crate) struct Failure(StatusCode, Value);

impl Failure {
    fn bad(error: impl Serialize) -> Self {
        Self(
            StatusCode::BAD_REQUEST,
            serde_json::to_value(error).unwrap_or(Value::Null),
        )
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::bad(message)
    }
}

impl From<CopilotError> for Failure {
    fn from(error: CopilotError) -> Self {
        Self::bad(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(self.1)).into_response()
    }
}

type Reply = Result<Value, Failure>;

fn ok(value: impl Serialize) -> Reply {
    serde_json::to_value(value).map_err(|e| Failure::bad(e.to_string()))
}

fn args<T: DeserializeOwned>(args: Value) -> Result<T, Failure> {
    serde_json::from_value(args).map_err(|e| Failure::bad(format!("bad arguments: {e}")))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutlookConnect {
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    reconnect: Option<String>,
    /// Also ask for Mail.Read, to read message text.
    #[serde(default)]
    read_text: bool,
    /// Also ask for Mail.Send, to send replies the user approves.
    #[serde(default)]
    send_mail: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutlookFolders {
    connection: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GmailConnect {
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    reconnect: Option<String>,
    /// Ask for gmail.readonly, to read message text.
    #[serde(default)]
    read_text: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotionConnect {
    token: String,
    #[serde(default, rename = "approvedWrites")]
    approved_writes: bool,
    #[serde(default)]
    reconnect: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotionProperties {
    connection: String,
    data_source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageReview {
    id: String,
    raised_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdName {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Name {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowId {
    workflow_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InboxArgs {
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct LabelDecision {
    id: String,
    approve: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplyReview {
    id: String,
    message_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmailEdit {
    id: String,
    subject: String,
    body: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmailApprove {
    id: String,
    approval: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmailSendAgain {
    id: String,
    attempts: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplyDraftSave {
    id: String,
    message_id: String,
    body: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunId {
    run_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WithWorkflow {
    workflow: Workflow,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowNode {
    workflow: Workflow,
    node_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings<T> {
    settings: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    provider: String,
    #[serde(default)]
    key: String,
}

/// `run_workflow`'s arguments. Besides the graph the desktop app sends, a
/// saved workflow can be named by id or exact name, which is handier from
/// `curl`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunArgs {
    workflow: Option<Workflow>,
    workflow_id: Option<String>,
    input: Option<Value>,
    options: Option<RunOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleExport {
    id: String,
    description: Option<String>,
    #[serde(default)]
    include_tests: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleImport {
    bundle: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    run_id: String,
    key: String,
    #[serde(default)]
    choice: Option<String>,
    #[serde(default)]
    comment: Option<String>,
    /// A Wait for answers node's answers, keyed by field.
    #[serde(default)]
    data: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateConnection {
    name: String,
    kind: ConnectionKind,
    header: Option<String>,
    host_allowlist: Vec<String>,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateConnection {
    connection: Connection,
    value: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveMcp {
    server: McpServer,
    previous: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Prompt {
    prompt: String,
    workflow: Option<Workflow>,
    /// An id `copilot_cancel` can stop the request by.
    #[serde(default)]
    request: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotFix {
    workflow: Workflow,
    #[serde(default)]
    request: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestId {
    request: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    workflow_id: String,
    kind: String,
    config: Value,
}

fn provider(id: &str) -> Result<ProviderKind, Failure> {
    ProviderKind::parse(id).ok_or_else(|| Failure::bad(format!("unknown provider `{id}`")))
}

pub(crate) async fn invoke(
    State(app): State<Shared>,
    Path(command): Path<String>,
    body: Option<Json<Value>>,
) -> Response {
    let body = body.map_or(Value::Object(Default::default()), |Json(v)| v);
    let result = match command.as_str() {
        "copilot_describe" | "copilot_edit" | "copilot_fix" => {
            return copilot_stream(app, command, body).await;
        }
        _ => dispatch(&app, &command, body).await,
    };
    match result {
        Ok(value) => Json(value).into_response(),
        Err(failure) => failure.into_response(),
    }
}

async fn dispatch(app: &Shared, command: &str, body: Value) -> Reply {
    let s = &app.services;
    match command {
        // Workflows
        "node_catalog" => ok(s.catalog()),
        "workflow_list" => ok(s.db.call(|s| s.list()).await?),
        "workflow_create" => {
            let Name { name } = args(body)?;
            ok(s.db.call(move |s| s.create(&name)).await?)
        }
        "workflow_load" => {
            let Id { id } = args(body)?;
            ok(s.db.call(move |s| s.load(&id)).await?)
        }
        "workflow_save" => {
            let WithWorkflow { workflow } = args(body)?;
            ok(flow_app::triggers::save_workflow(&s.db, &s.triggers, workflow).await?)
        }
        "workflow_rename" => {
            let IdName { id, name } = args(body)?;
            ok(s.db.call(move |s| s.rename(&id, &name)).await?)
        }
        "workflow_duplicate" => {
            let Id { id } = args(body)?;
            ok(flow_app::bundle::duplicate(&s.db, id, s.plugins.catalog()).await?)
        }
        "workflow_delete" => {
            let Id { id } = args(body)?;
            ok(flow_app::triggers::delete_workflow(&s.db, &s.triggers, &id).await?)
        }

        // Bundles and templates. Over HTTP a bundle travels as JSON; the UI
        // downloads and uploads the `.minicoder` file itself.
        "bundle_export" => {
            let BundleExport {
                id,
                description,
                include_tests,
            } = args(body)?;
            let description = description.unwrap_or_default();
            ok(
                flow_app::bundle::export_with_tests(&s.db, &id, &description, include_tests)
                    .await?,
            )
        }
        "bundle_import" => {
            let BundleImport { bundle } = args(body)?;
            let bundle = flow_app::bundle::from_value(bundle)?;
            ok(flow_app::bundle::import(&s.db, bundle).await?)
        }
        "template_list" => ok(flow_app::templates::list()),
        "template_use" => {
            let Id { id } = args(body)?;
            ok(flow_app::templates::use_template(&s.db, &s.mail, &id).await?)
        }

        // Runs
        "run_workflow" => run_workflow(app, args(body)?).await,
        "cancel_run" => {
            let RunId { run_id } = args(body)?;
            ok(s.runtime.cancel(&run_id))
        }
        "run_list" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.db.call(move |s| s.list_runs(&workflow_id)).await?)
        }
        "run_load" => {
            let Id { id } = args(body)?;
            ok(s.db.call(move |s| s.load_run(&id)).await?)
        }
        "run_delete" => {
            let Id { id } = args(body)?;
            ok(s.db.call(move |s| s.delete_run(&id)).await?)
        }
        "waits_list" => ok(flow_app::waits::open(&s.runtime, &s.triggers).await),
        "run_answer" => {
            let Answer {
                run_id,
                key,
                choice,
                comment,
                data,
            } = args(body)?;
            ok(flow_app::waits::answer(
                &s.runtime, &run_id, &key, choice, comment, data, "preview",
            )?)
        }

        // Models. Keys go in and never come back out.
        "ai_settings" => ok(s.ai.ai.settings()),
        "ai_save_settings" => {
            let Settings { settings } = args::<Settings<AiSettings>>(body)?;
            ok(s.ai.save(settings)?)
        }
        "ai_providers" => ok(s.ai.ai.status().map_err(|e| e.to_string())?),
        "ai_set_key" => {
            let Provider { provider, key } = args(body)?;
            s.ai.ai
                .set_key(self::provider(&provider)?, &key)
                .map_err(|e| e.to_string())?;
            ok(s.ai.ai.status().map_err(|e| e.to_string())?)
        }
        "ai_clear_key" => {
            let Provider { provider, .. } = args(body)?;
            s.ai.ai
                .clear_key(self::provider(&provider)?)
                .map_err(|e| e.to_string())?;
            ok(s.ai.ai.status().map_err(|e| e.to_string())?)
        }

        // Connections. Values go in and never come back out.
        "connection_list" => ok(connections::statuses(&s.db, &s.vault)?),
        "connection_create" => {
            let c: CreateConnection = args(body)?;
            let new = NewConnection {
                name: c.name,
                kind: c.kind,
                header: c.header,
                host_allowlist: c.host_allowlist,
            };
            ok(connections::create(&s.db, &s.vault, new, &c.value)?)
        }
        "connection_update" => {
            let UpdateConnection { connection, value } = args(body)?;
            ok(connections::update(&s.db, &s.vault, connection, value)?)
        }
        "connection_delete" => {
            let Id { id } = args(body)?;
            ok(connections::delete(&s.db, &s.vault, &id)?)
        }

        // Connect Outlook and its folder picker
        "outlook_setup" => ok(s.mail.setup()),
        "outlook_connect" => {
            let c: OutlookConnect = args(body)?;
            ok(s.mail
                .start(c.client_id, c.reconnect, c.read_text, c.send_mail)?)
        }
        "outlook_connect_wait" => {
            let Id { id } = args(body)?;
            ok(s.mail.wait(&id).await?)
        }
        "outlook_connect_cancel" => {
            let Id { id } = args(body)?;
            s.mail.cancel(&id);
            ok(())
        }
        "outlook_folders" => {
            let c: OutlookFolders = args(body)?;
            ok(s.mail.folders(&c.connection).await?)
        }

        // Connect Gmail and its label picker
        "gmail_setup" => ok(s.mail.gmail_setup()),
        "gmail_connect" => {
            let c: GmailConnect = args(body)?;
            ok(s.mail
                .start_gmail(c.client_id, c.client_secret, c.reconnect, c.read_text)?)
        }
        "gmail_labels" => {
            let c: OutlookFolders = args(body)?;
            ok(s.mail.labels(&c.connection).await?)
        }
        // Connect Notion and its database picker
        "notion_connect" => {
            let c: NotionConnect = args(body)?;
            ok(s.notion
                .connect_with_writes(&c.token, c.reconnect, c.approved_writes)
                .await?)
        }
        "notion_data_sources" => {
            let c: OutlookFolders = args(body)?;
            ok(s.notion.data_sources(&c.connection).await?)
        }
        "notion_resolve_write_target" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Resolve {
                connection: String,
                input: String,
                allow_database: bool,
            }
            let resolve: Resolve = args(body)?;
            ok(s.notion
                .resolve_write_target(&resolve.connection, &resolve.input, resolve.allow_database)
                .await?)
        }
        "notion_properties" => {
            let c: NotionProperties = args(body)?;
            ok(s.notion.properties(&c.connection, &c.data_source).await?)
        }

        // MCP servers
        "mcp_list" => ok(flow_app::mcp::statuses(&s.db, &s.mcp).await?),
        "mcp_save" => {
            let SaveMcp { server, previous } = args(body)?;
            ok(flow_app::mcp::save(&s.db, &s.mcp, server, previous).await?)
        }
        "mcp_delete" => {
            let Name { name } = args(body)?;
            ok(flow_app::mcp::delete(&s.db, &s.mcp, name).await?)
        }
        "mcp_tools" => {
            let Name { name } = args(body)?;
            ok(s.mcp.tools(&name).await?)
        }

        // Plugins. Installing compiles the component, so off the workers.
        "plugin_list" => ok(s.plugins.list()),
        "plugin_install" => {
            #[derive(Deserialize)]
            struct Install {
                data: String,
            }
            let Install { data } = args(body)?;
            let plugins = s.plugins.clone();
            tokio::task::spawn_blocking(move || plugins.install_base64(&data))
                .await
                .map_err(|e| e.to_string())??;
            ok(s.plugins.list())
        }
        "plugin_remove" => {
            let Id { id } = args(body)?;
            s.plugins.remove(&id)?;
            ok(s.plugins.list())
        }

        // Copilot (the streaming ones are in `copilot_stream`)
        "chat" => ok(flow_app::chat::handle(
            &s.db,
            &s.triggers,
            &s.copilot,
            args(body["input"].clone())?,
        )
        .await?),
        "copilot_validate" => {
            let WithWorkflow { workflow } = args(body)?;
            ok(s.copilot.validate(&workflow))
        }
        "copilot_cancel" => {
            let RequestId { request } = args(body)?;
            ok(s.copilot.cancel(&request))
        }
        "copilot_suggest" => {
            let WorkflowNode { workflow, node_id } = args(body)?;
            ok(s.copilot.suggest(&workflow, &node_id).await?)
        }
        "copilot_explain" => {
            let WorkflowNode { workflow, node_id } = args(body)?;
            ok(s.copilot.explain(&workflow, &node_id).await?)
        }
        "copilot_test_inputs" => {
            let WithWorkflow { workflow } = args(body)?;
            ok(s.copilot.test_inputs(&workflow).await?)
        }

        // Triggers
        "triggers_enable" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(flow_app::triggers::enable(&s.db, &s.triggers, &workflow_id).await?)
        }
        "triggers_disable" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(flow_app::triggers::disable(&s.db, &s.triggers, &workflow_id).await?)
        }
        "triggers_status" => ok(s.triggers.statuses()),
        "trigger_preview" => {
            let Preview {
                workflow_id,
                kind,
                config,
            } = args(body)?;
            ok(s.triggers.preview(&workflow_id, &kind, &config).await)
        }
        "trigger_settings" => ok(s.triggers.settings()),
        "trigger_save_settings" => {
            let Settings { settings } = args::<Settings<TriggerSettings>>(body)?;
            ok(flow_app::save_trigger_settings(
                &s.triggers,
                s.trigger_settings_path.as_deref(),
                settings,
            )
            .await?)
        }
        // Published routines (docs/PUBLISHED-ROUTINES-PLAN.md)
        "routine_publish" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.routines.publish(&workflow_id).await?)
        }
        "routine_pause" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.routines.pause(&workflow_id).await?)
        }
        "routine_resume" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.routines.resume(&workflow_id).await?)
        }
        "routine_unpublish" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.routines.unpublish(&workflow_id).await?)
        }
        "routine_status" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.routines.status(&workflow_id).await?)
        }
        "routine_list" => ok(s.routines.statuses().await?),
        "routine_history" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.routines.history(&workflow_id).await?)
        }
        "label_proposals" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.routines.label_proposals(&workflow_id).await?)
        }
        "inbox" => {
            let InboxArgs { after, limit } = args(body)?;
            ok(s.routines.inbox(after.as_deref(), limit).await?)
        }
        "label_decide" => {
            let LabelDecision { id, approve } = args(body)?;
            ok(s.routines.decide_label(&id, approve).await?)
        }
        "reply_review" => {
            let ReplyReview { id, message_id } = args(body)?;
            ok(s.routines.review_reply(&id, &message_id).await?)
        }
        "page_review" => {
            let PageReview { id, raised_at } = args(body)?;
            ok(s.routines.review_page(&id, &raised_at).await?)
        }
        "reply_draft" => {
            let Id { id } = args(body)?;
            ok(s.routines.reply_draft(&id).await?)
        }
        "reply_draft_save" => {
            let ReplyDraftSave {
                id,
                message_id,
                body,
            } = args(body)?;
            ok(s.routines.save_reply_draft(&id, &message_id, &body).await?)
        }
        "reply_draft_discard" => {
            let Id { id } = args(body)?;
            ok(s.routines.discard_reply_draft(&id).await?)
        }
        "reply_propose" => {
            let Id { id } = args(body)?;
            ok(s.routines.propose_reply(&id).await?)
        }
        "email_approve" => {
            let EmailApprove { id, approval } = args(body)?;
            ok(s.routines.approve_email(&id, &approval).await?)
        }
        "email_reject" => {
            let Id { id } = args(body)?;
            ok(s.routines.reject_email(&id).await?)
        }
        "email_send_again" => {
            let EmailSendAgain { id, attempts } = args(body)?;
            ok(s.routines.send_email_again(&id, attempts).await?)
        }
        "email_edit" => {
            let EmailEdit { id, subject, body } = args(body)?;
            ok(s.routines.edit_email(&id, &subject, &body).await?)
        }
        "email_check_sent" => {
            let Id { id } = args(body)?;
            ok(s.routines.check_sent_items(&id).await?)
        }
        "routine_rerun" => {
            let RunId { run_id } = args(body)?;
            ok(s.routines.rerun(&run_id).await?)
        }
        "routine_settings" => ok(s.routines.settings()),
        "routine_save_settings" => {
            let Settings { settings } =
                args::<Settings<flow_app::routines::RoutineSettings>>(body)?;
            ok(s.routines.save_settings(settings)?)
        }
        "runner_status" => ok(s.routines.runner().await),
        "runner_repair" => ok(s.routines.repair().await),
        // Mini apps (docs/MINI-APPS-PLAN.md, Phase 1)
        "mini_app_list" => ok(s.mini_apps.list().await?),
        "mini_app_get" => {
            let Id { id } = args(body)?;
            ok(s.mini_apps.get(&id).await?)
        }
        "mini_app_save" => {
            #[derive(Deserialize)]
            struct Save {
                app: flow_app::mini_apps::MiniAppDraft,
            }
            let Save { app } = args(body)?;
            ok(s.mini_apps.save(app).await?)
        }
        "mini_app_delete_state" => {
            let Id { id } = args(body)?;
            ok(s.mini_apps.delete_state(&id).await?)
        }
        "mini_app_delete" => {
            #[derive(Deserialize)]
            struct DeleteApp {
                id: String,
                confirmed: flow_app::mini_apps::MiniAppDeleteState,
            }
            let DeleteApp { id, confirmed } = args(body)?;
            ok(s.mini_apps.delete(&id, confirmed).await?)
        }
        "mini_app_submit" => {
            #[derive(Deserialize)]
            struct Submit {
                id: String,
                #[serde(default)]
                values: serde_json::Map<String, Value>,
            }
            let Submit { id, values } = args(body)?;
            ok(s.mini_apps.submit(&id, values).await?)
        }
        "mini_app_records" | "mini_app_records_csv" => {
            #[derive(Deserialize)]
            struct Records {
                id: String,
                #[serde(default)]
                query: flow_app::mini_apps::RecordQuery,
            }
            let Records { id, query } = args(body)?;
            if command == "mini_app_records" {
                ok(s.mini_apps.records(&id, query).await?)
            } else {
                ok(s.mini_apps.records_csv(&id, query).await?)
            }
        }
        "mini_app_record_delete" => {
            let Id { id } = args(body)?;
            ok(s.mini_apps.delete_record(&id).await?)
        }
        // Published pages (docs/MINI-APPS-PLAN.md, Phase 5)
        "mini_app_publish" => {
            #[derive(Deserialize)]
            struct Publish {
                id: String,
                published: bool,
            }
            let Publish { id, published } = args(body)?;
            ok(s.routines.publish_app(&id, published).await?)
        }
        "mini_app_share" => {
            let Id { id } = args(body)?;
            ok(s.routines.app_share(&id).await?)
        }
        "mini_app_test_link" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TestLink {
                id: String,
                event_id: Option<String>,
            }
            let TestLink { id, event_id } = args(body)?;
            ok(s.routines.test_app_link(&id, event_id).await?)
        }
        "routine_test_form_link" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TestFormLink {
                workflow_id: String,
                url: String,
            }
            let TestFormLink { workflow_id, url } = args(body)?;
            ok(s.routines.test_form_link(&workflow_id, &url).await?)
        }
        // Events and quotas (docs/MINI-APPS-PLAN.md, Phase 1b)
        "event_list" => ok(s.events.list().await?),
        "event_get" => {
            let Id { id } = args(body)?;
            ok(s.events.get(&id).await?)
        }
        "event_save" => {
            #[derive(Deserialize)]
            struct Save {
                event: flow_app::events::EventDraft,
            }
            let Save { event } = args(body)?;
            ok(s.events.save(event).await?)
        }
        "event_set_closed" => {
            #[derive(Deserialize)]
            struct Registration {
                id: String,
                closed: bool,
            }
            let Registration { id, closed } = args(body)?;
            ok(s.events.set_closed(&id, closed).await?)
        }
        "event_delete" => {
            let Id { id } = args(body)?;
            ok(s.events.delete(&id).await?)
        }
        // Waitlists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4)
        "event_waitlist" => {
            let Id { id } = args(body)?;
            ok(s.events.waitlist(&id).await?)
        }
        "event_promote" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Promote {
                id: String,
                person_id: String,
            }
            let Promote { id, person_id } = args(body)?;
            ok(s.events.promote(&id, &person_id).await?)
        }
        // People (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1)
        "people_list" => {
            #[derive(Deserialize, Default)]
            struct List {
                #[serde(default)]
                search: Option<String>,
            }
            let List { search } = if body.is_null() {
                List::default()
            } else {
                args(body)?
            };
            ok(s.people.list(search).await?)
        }
        "person_get" => {
            let Id { id } = args(body)?;
            ok(s.people.get(&id).await?)
        }
        "person_forget_preview" => {
            let Id { id } = args(body)?;
            ok(s.people.forget_preview(&id).await?)
        }
        "person_forget" => {
            let Id { id } = args(body)?;
            ok(s.people.forget(&id).await?)
        }
        "customer_id_format" => ok(s.people.customer_id_format().await?),
        "customer_id_format_save" => {
            #[derive(Deserialize)]
            struct Format {
                prefix: String,
                width: u32,
            }
            let Format { prefix, width } = args(body)?;
            ok(s.people.save_customer_id_format(prefix, width).await?)
        }
        // Lists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2)
        "lists_list" => ok(s.lists.list().await?),
        "list_get" => {
            let Id { id } = args(body)?;
            ok(s.lists.get(&id).await?)
        }
        "list_save" => {
            #[derive(Deserialize)]
            struct Save {
                #[serde(default)]
                id: Option<String>,
                name: String,
                #[serde(default)]
                ordered: bool,
            }
            let Save { id, name, ordered } = args(body)?;
            ok(s.lists.save(id, name, ordered).await?)
        }
        "list_delete" => {
            let Id { id } = args(body)?;
            ok(s.lists.delete(&id).await?)
        }
        "list_rule_save" => {
            #[derive(Deserialize)]
            struct Rule {
                id: String,
                #[serde(default)]
                rule: Option<flow_app::lists::ListRule>,
            }
            let Rule { id, rule } = args(body)?;
            ok(s.lists.save_rule(&id, rule).await?)
        }
        "list_members" => {
            #[derive(Deserialize)]
            struct Members {
                id: String,
                #[serde(default)]
                all: bool,
            }
            let Members { id, all } = args(body)?;
            ok(s.lists.members(&id, all).await?)
        }
        "list_add" => {
            #[derive(Deserialize)]
            struct Add {
                id: String,
                who: flow_app::lists::Who,
            }
            let Add { id, who } = args(body)?;
            ok(s.lists.add(&id, who).await?)
        }
        "list_remove" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Remove {
                id: String,
                person_id: String,
            }
            let Remove { id, person_id } = args(body)?;
            ok(s.lists.remove(&id, &person_id).await?)
        }
        "list_move" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Move {
                id: String,
                person_id: String,
                position: i64,
            }
            let Move {
                id,
                person_id,
                position,
            } = args(body)?;
            ok(s.lists.move_member(&id, &person_id, position).await?)
        }
        "list_history" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct History {
                id: String,
                #[serde(default)]
                person_id: Option<String>,
            }
            let History { id, person_id } = args(body)?;
            ok(s.lists.history(&id, person_id).await?)
        }
        // Overview (docs/MINI-APPS-PLAN.md, Phase 1c)
        "mini_app_summary" => {
            #[derive(Deserialize)]
            struct Summary {
                id: String,
                #[serde(default)]
                query: flow_app::overview::SummaryQuery,
            }
            let Summary { id, query } = args(body)?;
            ok(s.mini_apps.summary(&id, query).await?)
        }
        "mini_app_import" => {
            #[derive(Deserialize)]
            struct Import {
                id: String,
                records: Vec<flow_app::overview::ImportRow>,
            }
            let Import { id, records } = args(body)?;
            ok(s.mini_apps.import(&id, records).await?)
        }
        "event_apps" => {
            let Id { id } = args(body)?;
            ok(s.mini_apps.event_apps(&id).await?)
        }
        // Templates (docs/MINI-APPS-PLAN.md, Phase 2)
        "mini_app_template_list" => ok(s.mini_apps.templates().await?),
        "mini_app_template_save" => {
            #[derive(Deserialize)]
            struct Save {
                name: String,
                #[serde(default)]
                fields: Value,
                #[serde(default)]
                settings: flow_app::mini_apps::MiniAppSettings,
            }
            let Save {
                name,
                fields,
                settings,
            } = args(body)?;
            ok(s.mini_apps.save_template(name, fields, settings).await?)
        }
        "mini_app_template_rename" => {
            #[derive(Deserialize)]
            struct Rename {
                id: String,
                name: String,
            }
            let Rename { id, name } = args(body)?;
            ok(s.mini_apps.rename_template(id, name).await?)
        }
        "mini_app_template_delete" => {
            let Id { id } = args(body)?;
            ok(s.mini_apps.delete_template(id).await?)
        }
        // Saved workflow tests (Phase 6)
        "test_capture" => {
            let RunId { run_id } = args(body)?;
            ok(s.routines.capture_test(&run_id).await?)
        }
        "test_save" => {
            #[derive(Deserialize)]
            struct Case {
                case: flow_app::cases::NewCase,
            }
            let Case { case } = args(body)?;
            ok(s.routines.save_test(case).await?)
        }
        "test_list" => {
            let WorkflowId { workflow_id } = args(body)?;
            ok(s.routines.tests(&workflow_id).await?)
        }
        "test_delete" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TestId {
                test_id: String,
            }
            let TestId { test_id } = args(body)?;
            ok(s.routines.delete_test(&test_id).await?)
        }
        "test_run" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TestRun {
                workflow_id: String,
                #[serde(default)]
                test_ids: Option<Vec<String>>,
            }
            let TestRun {
                workflow_id,
                test_ids,
            } = args(body)?;
            ok(s.routines
                .run_tests(&workflow_id, test_ids.as_deref())
                .await?)
        }
        _ => Err(Failure(
            StatusCode::NOT_FOUND,
            Value::String(format!("there's no command `{command}`")),
        )),
    }
}

/// Validates and starts a run; answers its id. Validation problems come
/// back as the error, one per line, as in the desktop app.
async fn run_workflow(app: &Shared, args: RunArgs) -> Reply {
    let s = &app.services;
    let workflow = match (args.workflow, args.workflow_id) {
        (Some(workflow), _) => workflow,
        (None, Some(key)) => flow_runtime::WorkflowSource::load(&s.db, &key).await?,
        (None, None) => return Err(Failure::bad("name a `workflow` or a `workflowId`")),
    };
    let request = RunRequest::new(workflow, args.input.unwrap_or(Value::Null))
        .with_options(args.options.unwrap_or_default());
    let (stream, sink) = app.runs.sink();
    let started = s
        .runtime
        .start(request, sink)
        .map_err(|e| Failure::bad(e.0.join("\n")))?;
    app.runs.insert(&started.run_id, stream);
    ok(started.run_id)
}

/// The copilot commands that report progress, as SSE.
async fn copilot_stream(app: Shared, command: String, body: Value) -> Response {
    let Prompt {
        prompt,
        workflow,
        request,
    } = match command.as_str() {
        "copilot_fix" => match args::<CopilotFix>(body) {
            Ok(CopilotFix { workflow, request }) => Prompt {
                prompt: String::new(),
                workflow: Some(workflow),
                request,
            },
            Err(f) => return f.into_response(),
        },
        _ => match args::<Prompt>(body) {
            Ok(p) => p,
            Err(f) => return f.into_response(),
        },
    };
    if command != "copilot_describe" && workflow.is_none() {
        return Failure::bad("bad arguments: missing field `workflow`").into_response();
    }
    let (tx, rx) = mpsc::unbounded_channel::<Event>();
    tokio::spawn(async move {
        let progress = {
            let tx = tx.clone();
            move |p: Progress| {
                if let Ok(event) = Event::default().event("progress").json_data(p) {
                    let _ = tx.send(event);
                }
            }
        };
        let copilot = &app.services.copilot;
        let work = async {
            match (command.as_str(), &workflow) {
                ("copilot_describe", _) => copilot.describe(&prompt, &progress).await.map(json),
                ("copilot_edit", Some(wf)) => copilot.edit(wf, &prompt, &progress).await.map(json),
                (_, Some(wf)) => copilot.fix(wf, &progress).await.map(json),
                _ => Ok(Value::Null),
            }
        };
        // A client that goes away (a closed tab, an aborted fetch) stops
        // the model request too.
        let result: Result<Value, CopilotError> = tokio::select! {
            r = copilot.tracked(request.as_deref(), work) => r,
            _ = tx.closed() => return,
        };
        let event = match result {
            Ok(value) => Event::default().event("result").json_data(value),
            Err(error) => Event::default().event("error").json_data(error),
        };
        if let Ok(event) = event {
            let _ = tx.send(event);
        }
    });
    let events = futures::stream::unfold(rx, |mut rx| async move {
        let event = rx.recv().await?;
        Some((Ok::<_, Infallible>(event), rx))
    });
    Sse::new(events).into_response()
}

fn json(value: impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}
