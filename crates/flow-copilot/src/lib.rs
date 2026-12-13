//! The AI copilot: build a workflow from a description, edit one by prompt,
//! suggest the next node, explain a node, fix validation errors and write
//! test inputs.
//!
//! Model replies are structured output (see [`prompt`]) and are checked
//! against the node catalog and each node's config schema, the same
//! descriptors the editor renders from. Small mistakes are repaired in
//! place; anything else goes back to the model once, with the problems
//! listed, before the request fails.

mod check;
mod intent;
mod ops;
mod prompt;
mod setup;

use std::collections::HashMap;
use std::sync::Mutex;

use std::collections::HashSet;
use std::sync::Arc;

use flow_ai::{Ai, AiError, ChatRequest, Message, Output, ProviderKind, StopReason};
pub use flow_core::Issue;
use flow_core::{Edge, Node, NodeDescriptor, Workflow};
use serde::Serialize;
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::check::{Catalog, check_config, check_workflow};

/// A new workflow from a description. Positions are left at zero: the
/// editor lays the graph out.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Draft {
    pub name: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Repairs made to the model's reply.
    pub notes: Vec<String>,
    /// Model calls made (2 when the first reply needed another try).
    pub attempts: u32,
    /// The id of a template that already does what was asked, which the
    /// user may start from instead.
    pub template: Option<String>,
    /// What the user still has to choose before it runs (a connection, a
    /// database…), a line per node.
    pub setup: Vec<String>,
    /// What the description asked for that the draft doesn't do (settings
    /// that fell back to defaults, a schedule's time, "no AI"…), for the
    /// user to check before relying on it. Unlike `notes`, never harmless.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ChangeKind {
    Added,
    Removed,
    Changed,
}

/// One line of a proposal's summary list.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ChangeItem {
    pub change: ChangeKind,
    pub node: Option<String>,
    pub edge: Option<String>,
    pub text: String,
    pub detail: Option<String>,
}

/// A node as it will be after the change, and which fields changed
/// (config keys, plus `label` / `kind`).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NodeChange {
    pub node: Node,
    pub fields: Vec<String>,
}

/// A reviewable change to a workflow. New nodes have zero positions.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Proposal {
    pub summary: String,
    pub added_nodes: Vec<Node>,
    /// Node ids.
    pub removed_nodes: Vec<String>,
    pub updated_nodes: Vec<NodeChange>,
    pub added_edges: Vec<Edge>,
    /// Edge ids, including the edges of removed nodes.
    pub removed_edges: Vec<String>,
    pub items: Vec<ChangeItem>,
    pub notes: Vec<String>,
    /// What the user still has to choose before an added or changed node
    /// runs (a connection, a database…), a line per node.
    pub setup: Vec<String>,
    pub attempts: u32,
}

/// A likely next node after the selected one, ready to add.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Suggestion {
    pub kind: String,
    pub label: Option<String>,
    /// Complete (defaults filled in).
    pub config: Value,
    /// An output port of the selected node.
    pub source_port: String,
    /// An input port of the new node.
    pub target_port: String,
    pub reason: String,
}

/// Values for the Preview page's input form, by field name (text, or a
/// boolean for switches).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InputSet {
    pub label: String,
    pub values: Map<String, Value>,
}

/// Streamed while a describe, edit or fix request works.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(tag = "stage", rename_all = "camelCase")]
#[ts(export)]
pub enum Progress {
    /// Waiting on the model; `chars` of the reply so far.
    Drafting {
        attempt: u32,
        chars: u32,
    },
    Validating,
    /// The first reply had problems; asking again with them listed.
    Repairing {
        issues: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, TS, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum CopilotError {
    /// The provider needs an API key and has none.
    #[error("{message}")]
    MissingKey {
        provider: ProviderKind,
        message: String,
    },
    /// The model or the network failed.
    #[error("{message}")]
    Ai { message: String },
    /// The model's reply still had problems after a second try.
    #[error("{message}")]
    Invalid {
        message: String,
        issues: Vec<String>,
    },
    /// The request can't be done (e.g. no node with that id).
    #[error("{message}")]
    BadRequest { message: String },
    /// The model needs an answer before it can build anything: the request
    /// contradicts itself or leaves out something it can't assume.
    #[error("{message}")]
    Question { message: String },
    /// The user cancelled the request; the model call was stopped.
    #[error("{message}")]
    Cancelled { message: String },
}

impl From<AiError> for CopilotError {
    fn from(e: AiError) -> Self {
        match e {
            AiError::MissingKey(provider) => Self::MissingKey {
                provider,
                message: e.to_string(),
            },
            other => Self::Ai {
                message: other.to_string(),
            },
        }
    }
}

fn bad(message: impl Into<String>) -> CopilotError {
    CopilotError::BadRequest {
        message: message.into(),
    }
}

/// Called with each progress update.
pub type OnProgress<'a> = &'a (dyn Fn(Progress) + Send + Sync);

#[derive(Clone, Copy)]
enum ModelUse {
    Default,
    NextNode,
}

/// The names of the connections set up in Settings, read fresh for each
/// request. Only names: the copilot never sees a connection's value.
pub type ConnectionNames = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// The names of the saved workflows, which Call workflow nodes can run.
pub type WorkflowNames = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// The names of the MCP servers set up in Settings.
pub type McpServerNames = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// The node types the copilot may use, read fresh for each request.
pub type CatalogSource = Arc<dyn Fn() -> Vec<NodeDescriptor> + Send + Sync>;

enum Catalogs {
    Fixed(Arc<Catalog>),
    Live(CatalogSource),
}

/// The names of the published workflows (routines the background runner
/// runs), read fresh for each request.
pub type PublishedNames = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Workflows with saved tests, by name, and how many each has; read
/// fresh for each request.
pub type TestedWorkflows = Arc<dyn Fn() -> Vec<(String, usize)> + Send + Sync>;

/// The templates gallery, which "describe" may point the user to.
pub type TemplateList = Arc<dyn Fn() -> Vec<flow_core::Template> + Send + Sync>;

pub struct Copilot {
    ai: Arc<Ai>,
    catalog: Catalogs,
    connections: ConnectionNames,
    workflows: WorkflowNames,
    mcp_servers: McpServerNames,
    templates: TemplateList,
    /// Node kinds a published routine may use; empty if publishing isn't
    /// offered.
    publishable: Vec<String>,
    published: PublishedNames,
    /// `None` if saved tests aren't offered.
    tested: Option<TestedWorkflows>,
    /// Requests the user can still cancel, by the id the UI gave them.
    in_flight: Mutex<HashMap<String, futures::channel::oneshot::Sender<()>>>,
}

impl Copilot {
    /// Runs a request under `id` (when the UI gave one) so that
    /// [`Copilot::cancel`] can stop it. Stopping drops the request, and
    /// with it the open connection to the model.
    pub async fn tracked<T>(
        &self,
        id: Option<&str>,
        request: impl std::future::Future<Output = Result<T, CopilotError>>,
    ) -> Result<T, CopilotError> {
        let Some(id) = id.filter(|id| !id.is_empty()) else {
            return request.await;
        };
        let (tx, rx) = futures::channel::oneshot::channel();
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string(), tx);
        let request = std::pin::pin!(request);
        let outcome = futures::future::select(request, rx).await;
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        match outcome {
            futures::future::Either::Left((result, _)) => result,
            futures::future::Either::Right(_) => Err(CopilotError::Cancelled {
                message: "Cancelled.".into(),
            }),
        }
    }

    /// Stops the request running under `id`. False if it already finished.
    pub fn cancel(&self, id: &str) -> bool {
        let tx = self
            .in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        tx.is_some_and(|tx| tx.send(()).is_ok())
    }

    /// A copilot over the built-in node catalog.
    pub fn new(ai: Arc<Ai>) -> Self {
        Self::with_catalog(ai, flow_nodes::catalog())
    }

    pub fn with_catalog(ai: Arc<Ai>, catalog: Vec<NodeDescriptor>) -> Self {
        Self {
            ai,
            catalog: Catalogs::Fixed(Arc::new(Catalog::new(catalog))),
            connections: Arc::new(Vec::new),
            workflows: Arc::new(Vec::new),
            mcp_servers: Arc::new(Vec::new),
            templates: Arc::new(Vec::new),
            publishable: Vec::new(),
            published: Arc::new(Vec::new),
            tested: None,
            in_flight: Mutex::default(),
        }
    }

    /// Reads the node catalog from `source` on each request, so node types
    /// added while the app runs (plugins) are known.
    pub fn with_catalog_source(mut self, source: CatalogSource) -> Self {
        self.catalog = Catalogs::Live(source);
        self
    }

    fn catalog(&self) -> Arc<Catalog> {
        match &self.catalog {
            Catalogs::Fixed(c) => c.clone(),
            Catalogs::Live(source) => Arc::new(Catalog::new(source())),
        }
    }

    /// Lets the copilot reference the connections `names` lists.
    pub fn with_connections(mut self, names: ConnectionNames) -> Self {
        self.connections = names;
        self
    }

    /// Lets the copilot point Call workflow nodes at the workflows `names`
    /// lists.
    pub fn with_workflows(mut self, names: WorkflowNames) -> Self {
        self.workflows = names;
        self
    }

    /// Lets the copilot point MCP nodes at the servers `names` lists.
    pub fn with_mcp_servers(mut self, names: McpServerNames) -> Self {
        self.mcp_servers = names;
        self
    }

    /// Tells the copilot about publishing: the node kinds a published
    /// routine may use, and which workflows are published now.
    pub fn with_publishing(mut self, kinds: &[&str], published: PublishedNames) -> Self {
        self.publishable = kinds.iter().map(|k| k.to_string()).collect();
        self.published = published;
        self
    }

    /// Tells the copilot about saved workflow tests, and which workflows
    /// have them.
    pub fn with_tests(mut self, tested: TestedWorkflows) -> Self {
        self.tested = Some(tested);
        self
    }

    /// Lets "describe" suggest starting from one of these templates.
    pub fn with_templates(mut self, list: TemplateList) -> Self {
        self.templates = list;
        self
    }

    /// The names the model may use, read fresh.
    fn known(&self) -> prompt::Known {
        prompt::Known {
            connections: (self.connections)(),
            workflows: (self.workflows)(),
            mcp_servers: (self.mcp_servers)(),
            templates: (self.templates)()
                .into_iter()
                .map(|t| (t.id, t.name, t.description))
                .collect(),
            publishable: self.publishable.clone(),
            published: (self.published)(),
            tested: self.tested.as_ref().map(|t| t()),
        }
    }

    /// Everything that would stop `wf` from running: structure, ports and
    /// config. Messages name nodes by label.
    pub fn validate(&self, wf: &Workflow) -> Vec<Issue> {
        let catalog = self.catalog();
        flow_core::check::validate(wf, |k| catalog.get(k))
    }

    fn humanize(&self, wf: &Workflow, message: &str) -> String {
        let catalog = self.catalog();
        flow_core::check::humanize(wf, |k| catalog.get(k), message)
    }

    /// Sends one request, returning the reply text.
    async fn call(
        &self,
        model_use: ModelUse,
        system: &str,
        messages: Vec<Message>,
        output: Output,
        max_tokens: u32,
        on_chars: &(dyn Fn(u32) + Send + Sync),
    ) -> Result<Message, CopilotError> {
        let settings = self.ai.settings();
        let kind = settings.default_provider;
        let configured = settings.model(kind).trim();
        let model = match (model_use, kind, configured) {
            (ModelUse::NextNode, ProviderKind::Openrouter, "anthropic/claude-sonnet-5.5") => {
                "anthropic/claude-haiku-5.5"
            }
            (ModelUse::NextNode, ProviderKind::Anthropic, "claude-sonnet-5-5") => {
                "claude-haiku-5-5"
            }
            _ => configured,
        };
        let (provider, model) = self.ai.resolve(Some(kind), model)?;
        let mut req = ChatRequest::new(model, messages);
        req.system = Some(system.to_string());
        req.output = output;
        req.max_tokens = max_tokens;
        let chars = std::sync::atomic::AtomicU32::new(0);
        let res = provider
            .chat(&req, &|d| {
                if let flow_ai::Delta::Text(t) = d {
                    let n = chars.fetch_add(
                        t.chars().count() as u32,
                        std::sync::atomic::Ordering::Relaxed,
                    );
                    on_chars(n + t.chars().count() as u32);
                }
            })
            .await?;
        match res.stop {
            StopReason::MaxTokens => Err(CopilotError::Ai {
                message: "The model's reply was cut off. Try a smaller request.".into(),
            }),
            StopReason::Refusal => Err(CopilotError::Ai {
                message: "The model declined this request.".into(),
            }),
            _ => Ok(res.message),
        }
    }

    /// Asks for structured output and checks it, giving the model one more
    /// try (with the problems listed) if the first reply doesn't pass.
    async fn ask<T>(
        &self,
        model_use: ModelUse,
        system: String,
        user: String,
        schema: Value,
        progress: OnProgress<'_>,
        check: impl Fn(&str, bool) -> Result<T, Vec<String>>,
    ) -> Result<(T, u32), CopilotError> {
        let mut messages = vec![Message::user(user)];
        for attempt in 1..=2u32 {
            progress(Progress::Drafting { attempt, chars: 0 });
            let reply = self
                .call(
                    model_use,
                    &system,
                    messages.clone(),
                    Output::Json(schema.clone()),
                    16_000,
                    &|chars| progress(Progress::Drafting { attempt, chars }),
                )
                .await?;
            progress(Progress::Validating);
            // The second reply is the last: the check may settle for less.
            match check(&reply.text(), attempt == 2) {
                Ok(value) => return Ok((value, attempt)),
                Err(issues) if attempt == 1 => {
                    progress(Progress::Repairing {
                        issues: issues.clone(),
                    });
                    let list = issues
                        .iter()
                        .map(|i| format!("- {i}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    messages.push(reply);
                    messages.push(Message::user(format!(
                        "Your reply has these problems:\n{list}\n\nFix them and reply with the complete corrected JSON."
                    )));
                }
                Err(issues) => {
                    return Err(CopilotError::Invalid {
                        message: format!(
                            "The model's reply still had {} after a second try.",
                            plural(issues.len(), "problem")
                        ),
                        issues,
                    });
                }
            }
        }
        unreachable!("the loop returns on its second pass")
    }

    /// A new workflow from a plain-language description.
    pub async fn describe(
        &self,
        description: &str,
        progress: OnProgress<'_>,
    ) -> Result<Draft, CopilotError> {
        let catalog = self.catalog();
        let description = description.trim();
        if description.is_empty() {
            return Err(bad("Describe the workflow you want."));
        }
        let known = self.known();
        let system = prompt::system(
            &catalog,
            &known,
            "Design a complete workflow for the user's description. Use only the node types listed, wire every port you use, and fill in real settings (URLs, prompts, conditions) rather than placeholders where you can. If the user wants to keep or track submissions in one place, use output.write_file with append=true and a dedicated path under ~/Minicoder/ unless the user names another destination. Wire the input to the file on a separate branch so a classification or alert failure can't lose the submission. If alerts should be conditional, wire output.notify only to the matching branch and keep the normal path silent. When the description contradicts itself (asks for two things that can't both hold) or can't be built without an answer only the user has, don't guess: set `question` to one short question that names the conflict, and return no nodes.",
        );
        let (reply, attempts) = self
            .ask(
                ModelUse::Default,
                system,
                description.to_string(),
                prompt::draft_schema(&catalog),
                progress,
                |text, last| {
                    if let Some(question) = ops::draft_question(text)? {
                        return Ok(Err(question));
                    }
                    ops::build_draft(text, &catalog, last)
                        .map(|d| Ok((d, ops::draft_template(text))))
                },
            )
            .await?;
        let ((name, mut wf, mut report), template) =
            reply.map_err(|message| CopilotError::Question { message })?;
        let setup = setup::clear_invented(
            &mut wf,
            None,
            &catalog,
            &known.connections,
            &mut report.notes,
        );
        let warnings = intent::draft_warnings(description, &wf, &catalog, &report.notes);
        // Only a template that exists.
        let template = template.filter(|id| known.templates.iter().any(|t| &t.0 == id));
        Ok(Draft {
            name,
            nodes: wf.nodes,
            edges: wf.edges,
            notes: report.notes,
            attempts,
            template,
            setup: setup.into_iter().map(|(_, line)| line).collect(),
            warnings,
        })
    }

    async fn propose(
        &self,
        wf: &Workflow,
        task: &str,
        request: String,
        only_new: bool,
        progress: OnProgress<'_>,
    ) -> Result<Proposal, CopilotError> {
        let catalog = self.catalog();
        let known = self.known();
        let system = prompt::system(&catalog, &known, task);
        let user = format!(
            "Current workflow:\n```json\n{}\n```\n\n{request}",
            prompt::workflow_text(wf)
        );
        let (mut applied, attempts) = self
            .ask(
                ModelUse::Default,
                system,
                user,
                prompt::ops_schema(&catalog),
                progress,
                |text, _| ops::apply_ops(wf, text, &catalog, only_new),
            )
            .await?;
        let mut notes = applied.report.notes;
        let setup = setup::clear_invented(
            &mut applied.workflow,
            Some(wf),
            &catalog,
            &known.connections,
            &mut notes,
        );
        let mut p = ops::diff(
            wf,
            &applied.workflow,
            &catalog,
            applied.summary,
            notes,
            attempts,
        );
        // Only what this change adds or touches; a node it leaves alone
        // keeps whatever hint it already had.
        let touched: HashSet<&str> = p
            .added_nodes
            .iter()
            .map(|n| n.id.as_str())
            .chain(p.updated_nodes.iter().map(|u| u.node.id.as_str()))
            .collect();
        p.setup = setup
            .into_iter()
            .filter(|(id, _)| touched.contains(id.as_str()))
            .map(|(_, line)| line)
            .collect();
        Ok(p)
    }

    /// Changes to `wf` that do what `instruction` asks, for review.
    pub async fn edit(
        &self,
        wf: &Workflow,
        instruction: &str,
        progress: OnProgress<'_>,
    ) -> Result<Proposal, CopilotError> {
        let instruction = instruction.trim();
        if instruction.is_empty() {
            return Err(bad("Say what to change."));
        }
        self.propose(
            wf,
            "Change the user's workflow as they ask, with as few operations as possible. Keep existing node ids; give new nodes new ids. Operations apply in order.",
            format!("Change request: {instruction}"),
            true,
            progress,
        )
        .await
    }

    /// Changes that fix `wf`'s validation errors, for review.
    pub async fn fix(
        &self,
        wf: &Workflow,
        progress: OnProgress<'_>,
    ) -> Result<Proposal, CopilotError> {
        let catalog = self.catalog();
        let mut copy = wf.clone();
        let issues = check_workflow(&mut copy, &catalog, false, None).issues;
        if issues.is_empty() {
            return Err(bad(
                "Nothing to fix: this workflow has no validation errors.",
            ));
        }
        let list = issues
            .iter()
            .map(|i| format!("- {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        self.propose(
            wf,
            "Fix the validation errors in the user's workflow with as few operations as possible, keeping what it does.",
            format!("Validation errors:\n{list}"),
            false,
            progress,
        )
        .await
    }

    fn node<'a>(
        &self,
        wf: &'a Workflow,
        id: &str,
    ) -> Result<(&'a Node, NodeDescriptor), CopilotError> {
        let node = wf
            .nodes
            .iter()
            .find(|n| n.id == id)
            .ok_or_else(|| bad(format!("There is no node `{id}` in this workflow.")))?;
        let d = self
            .catalog()
            .get(&node.kind)
            .cloned()
            .ok_or_else(|| bad(format!("Unknown node type `{}`.", node.kind)))?;
        Ok((node, d))
    }

    /// Up to three nodes that would likely come after `node_id`.
    pub async fn suggest(
        &self,
        wf: &Workflow,
        node_id: &str,
    ) -> Result<Vec<Suggestion>, CopilotError> {
        let catalog = self.catalog();
        let (node, d) = self.node(wf, node_id)?;
        if d.outputs_for(&node.config).is_empty() {
            return Err(bad(format!(
                "“{}” has no outputs to connect to.",
                flow_core::check::name_of(wf, |k| catalog.get(k), node_id)
            )));
        }
        let system = prompt::system(
            &catalog,
            &self.known(),
            "Suggest the three most likely next nodes after the selected node, each with settings that fit this workflow. Prefer different kinds.",
        );
        let user = format!(
            "Current workflow:\n```json\n{}\n```\n\nSelected node: `{}`. Suggest what comes after it.",
            prompt::workflow_text(wf),
            node.id
        );
        let progress = |_: Progress| {};
        let (list, _) = self
            .ask(
                ModelUse::NextNode,
                system,
                user,
                prompt::suggest_schema(&catalog),
                &progress,
                |text, _| {
                    let value = ops::json_reply(text).map_err(|e| vec![e])?;
                    let items = value["suggestions"].as_array().cloned().unwrap_or_default();
                    let list: Vec<Suggestion> = items
                        .into_iter()
                        .filter_map(|s| self.suggestion(&d, &node.config, s))
                        .take(3)
                        .collect();
                    if list.is_empty() {
                        Err(vec![
                            "none of the suggestions used a known node kind with compatible ports"
                                .into(),
                        ])
                    } else {
                        Ok(list)
                    }
                },
            )
            .await?;
        Ok(list)
    }

    /// A suggestion with ports that fit and a complete config, or `None`.
    fn suggestion(
        &self,
        from: &NodeDescriptor,
        from_config: &Value,
        s: Value,
    ) -> Option<Suggestion> {
        let catalog = self.catalog();
        let kind = s["kind"].as_str()?.to_string();
        let d = catalog.get(&kind)?;
        let source = from
            .output_for(from_config, s["sourcePort"].as_str().unwrap_or_default())
            .or_else(|| from.outputs_for(from_config).into_iter().next())?;
        let target = d
            .input(s["targetPort"].as_str().unwrap_or_default())
            .filter(|p| p.ty.accepts(source.ty))
            .or_else(|| d.inputs.iter().find(|p| p.ty.accepts(source.ty)))?;
        let mut config = match &s["config"] {
            Value::String(t) => serde_json::from_str(t).unwrap_or(Value::Object(Map::new())),
            v @ Value::Object(_) => v.clone(),
            _ => Value::Object(Map::new()),
        };
        let report = check_config(d, &mut config, "suggestion", true);
        if !report.issues.is_empty() {
            config = d.default_config();
        }
        Some(Suggestion {
            kind,
            label: s["label"]
                .as_str()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from),
            config,
            source_port: source.id.clone(),
            target_port: target.id.clone(),
            reason: s["reason"].as_str().unwrap_or_default().trim().to_string(),
        })
    }

    /// What a node does in this workflow, in a few sentences of Markdown.
    pub async fn explain(&self, wf: &Workflow, node_id: &str) -> Result<String, CopilotError> {
        let catalog = self.catalog();
        let (node, _) = self.node(wf, node_id)?;
        let system = prompt::system(
            &catalog,
            &self.known(),
            "Explain what one node does in the user's workflow: what it receives, what it does with its settings, and what it passes on. Be concrete and brief: at most 4 short sentences or bullets, Markdown, no heading. Mention a likely problem only if there is one.",
        );
        let user = format!(
            "Current workflow:\n```json\n{}\n```\n\nExplain node `{}`.",
            prompt::workflow_text(wf),
            node.id
        );
        let reply = self
            .call(
                ModelUse::Default,
                &system,
                vec![Message::user(user)],
                Output::Text,
                800,
                &|_| {},
            )
            .await?;
        Ok(self.humanize(wf, reply.text().trim()))
    }

    /// Three sets of realistic values for the Manual trigger's form.
    pub async fn test_inputs(&self, wf: &Workflow) -> Result<Vec<InputSet>, CopilotError> {
        let catalog = self.catalog();
        let trigger = wf
            .nodes
            .iter()
            .find(|n| n.kind == flow_nodes::kinds::MANUAL)
            .ok_or_else(|| bad("This workflow has no Manual trigger, so it takes no input."))?;
        let fields: Vec<(String, String)> = trigger.config["fields"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|f| {
                        let name = f["name"].as_str()?.trim();
                        (!name.is_empty()).then(|| {
                            (
                                name.to_string(),
                                f["type"].as_str().unwrap_or("text").to_string(),
                            )
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if fields.is_empty() {
            return Err(bad("The Manual trigger has no input fields."));
        }
        let names: HashSet<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
        let list = fields
            .iter()
            .map(|(n, t)| format!("- {n} ({t})"))
            .collect::<Vec<_>>()
            .join("\n");
        let system = prompt::system(
            &catalog,
            &self.known(),
            "Write test inputs for the workflow's input form: three sets that exercise it well — a typical case, an edge case, and a tricky or adversarial one. Values are text; numbers as digits, booleans as true or false.",
        );
        let user = format!(
            "Current workflow:\n```json\n{}\n```\n\nInput fields:\n{list}",
            prompt::workflow_text(wf)
        );
        let progress = |_: Progress| {};
        let (sets, _) = self
            .ask(
                ModelUse::Default,
                system,
                user,
                prompt::inputs_schema(),
                &progress,
                |text, _| {
                    let value = ops::json_reply(text).map_err(|e| vec![e])?;
                    let mut out = Vec::new();
                    let mut issues = Vec::new();
                    for set in value["sets"].as_array().into_iter().flatten() {
                        let mut values = Map::new();
                        for v in set["values"].as_array().into_iter().flatten() {
                            let name = v["name"].as_str().unwrap_or_default();
                            let raw = match &v["value"] {
                                Value::String(s) => s.clone(),
                                Value::Null => String::new(),
                                other => other.to_string(),
                            };
                            let Some((_, ty)) = fields.iter().find(|(n, _)| n == name) else {
                                issues.push(format!("there is no input field `{name}`"));
                                continue;
                            };
                            let value = match ty.as_str() {
                                "boolean" => match raw.trim() {
                                    "true" => Value::Bool(true),
                                    "false" => Value::Bool(false),
                                    _ => {
                                        issues.push(format!("`{name}` must be true or false"));
                                        continue;
                                    }
                                },
                                "number" if raw.trim().parse::<f64>().is_err() => {
                                    issues
                                        .push(format!("`{name}` must be a number, not \"{raw}\""));
                                    continue;
                                }
                                _ => Value::String(raw),
                            };
                            values.insert(name.to_string(), value);
                        }
                        if values.len() == names.len() {
                            out.push(InputSet {
                                label: set["label"]
                                    .as_str()
                                    .unwrap_or("Test case")
                                    .trim()
                                    .to_string(),
                                values,
                            });
                        }
                    }
                    match (out.is_empty(), issues.is_empty()) {
                        (false, _) => Ok(out),
                        (true, false) => Err(issues),
                        (true, true) => Err(vec![
                            "every set must give a value for each input field".into(),
                        ]),
                    }
                },
            )
            .await?;
        Ok(sets)
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

impl Copilot {
    /// Remove fields marked secret by the current node catalog (including plugins).
    pub fn hide_secret_fields(&self, workflow: &mut Workflow) {
        let catalog = self.catalog();
        for node in &mut workflow.nodes {
            let Some(desc) = catalog.get(&node.kind) else {
                continue;
            };
            if let Some(fields) = node.config.as_object_mut() {
                for (key, value) in fields {
                    if desc.config_schema["properties"][key]["x-widget"] == "secret" {
                        *value = Value::String("[masked]".into());
                    }
                }
            }
        }
    }

    /// Ask the configured provider for a typed Chat plan, with the same
    /// structured-output repair and cancellation semantics as graph drafts.
    pub async fn chat_plan<T: serde::de::DeserializeOwned>(
        &self,
        system: &str,
        context: Value,
        schema: Value,
    ) -> Result<T, CopilotError> {
        self.ask(
            ModelUse::Default,
            system.into(),
            context.to_string(),
            schema,
            &|_| {},
            |text, _| serde_json::from_str(text).map_err(|e| vec![e.to_string()]),
        )
        .await
        .map(|(plan, _)| plan)
    }
}

#[cfg(test)]
mod tests;
