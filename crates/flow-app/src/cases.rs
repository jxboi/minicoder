//! Saved workflow tests (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 6).
//!
//! **Save as test** turns a History run into a test case: [`capture`]
//! reads the run's trigger node, the input it emitted, the branches its If
//! nodes took and what its Display nodes showed; the user reviews that,
//! picks values to redact and the assertions to keep, and [`save`] stores
//! it (redacted values replaced before anything is written). Cases are
//! kept apart from History: pruning runs or the runner's queue never
//! removes one.
//!
//! [`run`] replays the saved cases against the workflow's saved draft, one
//! at a time, through a [`Runtime`] of their own whose history keeps
//! nothing: a test run is never written to History, never queued, and
//! never seen by the runner. The draft may only use the node kinds a
//! published routine may ([`ALLOWED_KINDS`]), the same as the local runner,
//! so a test can't reach files, the network or an AI provider. An
//! assertion on a node the draft no longer has fails, flagged as deleted.
//!
//! Nodes that read an outside service (**List GitHub issues**) don't read
//! again in a test: [`capture`] records what they emitted in the source
//! run, and [`run`] replays that, so a saved case runs offline and checks
//! the workflow against the same data every time.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use flow_core::Workflow;
use flow_core::run::{NodeStatus, RunRecord, RunStatus};
use flow_engine::{Engine, RunOptions};
use flow_nodes::kinds::{DISPLAY, FORM, MANUAL};
use flow_runtime::{NoHistory, RunRequest, Runtime};
use flow_store::cases::StoredCase;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::routines::{
    ALLOWED_KINDS, GITHUB_ISSUES, GMAIL_MAIL, NOTION_QUERY, OUTLOOK_MAIL, RECORDED_KINDS,
};
use crate::{AppResult, Db};

const IF: &str = "logic.if";

/// What a redacted input value is replaced with.
pub const REDACTED: &str = "[redacted]";

/// How long one case may run before it counts as failed.
pub const CASE_TIMEOUT: Duration = Duration::from_secs(30);

/// One thing a test run should do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum Expectation {
    /// A branching node (an If) sent its output down this port.
    Branch { node: String, port: String },
    /// A Display node showed this title and value.
    Shown {
        node: String,
        title: Value,
        value: Value,
    },
}

impl Expectation {
    pub fn node(&self) -> &str {
        match self {
            Self::Branch { node, .. } | Self::Shown { node, .. } => node,
        }
    }
}

/// A saved test case.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TestCase {
    pub id: String,
    pub workflow_id: String,
    pub name: String,
    /// The trigger node it starts at.
    pub trigger_node: String,
    /// What that trigger emits, redacted values replaced by `[redacted]`.
    pub input: Value,
    /// Where values were redacted (JSON pointers into `input`).
    pub redacted: Vec<String>,
    pub expectations: Vec<Expectation>,
    /// The History run it was saved from (it may have left History since).
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_run_id: Option<String>,
    #[ts(type = "number")]
    pub created_at: i64,
    /// Nodes whose recorded output it replays instead of reading again.
    pub recorded_nodes: Vec<String>,
    /// Nodes it names (its trigger or an assertion's node) that the draft
    /// no longer has.
    pub deleted_nodes: Vec<String>,
}

/// One leaf of a captured input, for the review step.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InputField {
    /// A JSON pointer into the input.
    pub path: String,
    pub value: Value,
    /// It looks sensitive (a header, or a key named like a secret): the
    /// review starts with it redacted.
    pub suggest_redact: bool,
}

/// A History run, ready to review before saving it as a test.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CaseDraft {
    pub workflow_id: String,
    pub run_id: String,
    /// A name to start from, made from the input.
    pub name: String,
    pub trigger_node: String,
    pub trigger_label: String,
    pub input: Value,
    pub fields: Vec<InputField>,
    /// What the run did: each If's branch and each Display's output.
    pub expectations: Vec<Expectation>,
    /// What its outside reads emitted, by node id (output ports), replayed
    /// when the test runs.
    #[ts(type = "Record<string, Record<string, unknown>>")]
    pub recorded: Value,
}

/// A case to save: a reviewed [`CaseDraft`] (or an existing test's id to update in place).
#[derive(Debug, Clone, PartialEq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NewCase {
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub workflow_id: String,
    pub name: String,
    pub trigger_node: String,
    pub input: Value,
    /// JSON pointers into `input` to redact before saving.
    #[serde(default)]
    pub redact: Vec<String>,
    pub expectations: Vec<Expectation>,
    #[serde(default)]
    #[ts(optional)]
    pub source_run_id: Option<String>,
    /// The draft's `recorded`, as captured.
    #[serde(default)]
    #[ts(optional, type = "Record<string, Record<string, unknown>>")]
    pub recorded: Option<Value>,
}

/// The outcome of running a workflow's saved tests.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TestReport {
    pub workflow_id: String,
    #[ts(type = "number")]
    pub passed: usize,
    #[ts(type = "number")]
    pub failed: usize,
    pub cases: Vec<CaseResult>,
}

impl TestReport {
    pub fn ok(&self) -> bool {
        self.failed == 0
    }
}

/// How one case went.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CaseResult {
    pub test_id: String,
    pub name: String,
    pub passed: bool,
    /// Why the case couldn't run, or how its run failed.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<RunStatus>,
    #[ts(type = "number")]
    pub duration_ms: u64,
    pub assertions: Vec<AssertionResult>,
}

/// One assertion, checked.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AssertionResult {
    pub expectation: Expectation,
    /// The node's label (or id, if the draft no longer has it).
    pub node_label: String,
    pub passed: bool,
    /// The draft has no node with this id any more.
    pub node_deleted: bool,
    /// The port taken, or what was shown.
    pub expected: Value,
    /// What the run did instead: the port it took or what it showed;
    /// `null` if the node didn't run.
    pub actual: Value,
    /// One line saying what happened.
    pub message: String,
}

fn label(workflow: &Workflow, node: &str) -> String {
    workflow
        .nodes
        .iter()
        .find(|n| n.id == node)
        .map(|n| n.label.clone().unwrap_or_else(|| n.id.clone()))
        .unwrap_or_else(|| node.to_string())
}

/// Why a workflow can't run as a test: nodes of kinds a published
/// routine can't use. A Form trigger is fine here (a test hands its saved
/// answers straight to the trigger's output), though routines can't serve
/// forms yet.
fn unsupported(workflow: &Workflow) -> Option<String> {
    let step = workflow
        .nodes
        .iter()
        .find(|n| n.kind != FORM && !ALLOWED_KINDS.contains(&n.kind.as_str()))?;
    if step.kind == "logic.call_workflow" {
        return Some("Runs that call another workflow can’t be saved as tests yet.".into());
    }
    let name = step.label.as_deref().unwrap_or("an unsupported step");
    Some(format!("Saved tests can’t replay “{name}” yet."))
}

/// The trigger node a run started at, and the input it emitted.
fn started_at(record: &RunRecord) -> Option<(String, Value)> {
    if let Some(trigger) = &record.trigger {
        return Some((trigger.node.clone(), record.input.clone()));
    }
    // A run from the editor: the trigger node that ran emitted its input.
    // Run fires every trigger; the Form or Manual trigger is the one
    // Preview's form filled in, so it's the one to replay when several ran.
    let ran: Vec<(String, Value, bool)> = record
        .workflow
        .nodes
        .iter()
        .filter(|n| n.kind.starts_with("trigger."))
        .filter_map(|n| {
            let trace = record.nodes.get(&n.id)?;
            if trace.status != NodeStatus::Done {
                return None;
            }
            let out = trace.outputs.as_ref()?.get("out")?.clone();
            Some((n.id.clone(), out, n.kind == MANUAL || n.kind == FORM))
        })
        .collect();
    let pick = ran.iter().position(|(_, _, manual)| *manual).unwrap_or(0);
    ran.into_iter().nth(pick).map(|(node, out, _)| (node, out))
}

/// The port a branching node took, if it ran.
fn taken(record: &RunRecord, node: &str) -> Option<String> {
    let trace = record.nodes.get(node)?;
    if trace.status != NodeStatus::Done {
        return None;
    }
    let outputs = trace.outputs.as_ref()?;
    (outputs.len() == 1).then(|| outputs.keys().next().cloned())?
}

/// The nodes a run from `trigger` can reach: the trigger and everything
/// downstream of it.
fn reachable(workflow: &Workflow, trigger: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::from([trigger.to_string()]);
    let mut next = vec![trigger.to_string()];
    while let Some(node) = next.pop() {
        for edge in workflow.edges.iter().filter(|e| e.source == node) {
            if seen.insert(edge.target.clone()) {
                next.push(edge.target.clone());
            }
        }
    }
    seen
}

/// What a run did from `trigger`, as assertions: each If's branch, each
/// Display's output. A test replays one trigger, so a run that started at
/// several (Run in the editor fires every trigger) only offers checks on
/// the branch that trigger reaches.
fn observed(record: &RunRecord, trigger: &str) -> Vec<Expectation> {
    let shown = flow_runtime::shown(record);
    let reach = reachable(&record.workflow, trigger);
    record
        .workflow
        .nodes
        .iter()
        .filter(|n| reach.contains(&n.id))
        .filter_map(|n| match n.kind.as_str() {
            IF => taken(record, &n.id).map(|port| Expectation::Branch {
                node: n.id.clone(),
                port,
            }),
            DISPLAY => shown
                .iter()
                .find(|s| s.node == n.id)
                .map(|s| Expectation::Shown {
                    node: n.id.clone(),
                    title: s.title.clone(),
                    value: s.value.clone(),
                }),
            _ => None,
        })
        .collect()
}

/// Every leaf of `value`, as JSON pointers.
fn leaves(value: &Value, path: &str, out: &mut Vec<InputField>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (k, v) in map {
                leaves(v, &format!("{path}/{}", escape(k)), out);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            for (i, v) in items.iter().enumerate() {
                leaves(v, &format!("{path}/{i}"), out);
            }
        }
        _ => out.push(InputField {
            path: path.to_string(),
            value: value.clone(),
            suggest_redact: sensitive(path),
        }),
    }
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// Headers and keys named like secrets start out redacted.
fn sensitive(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    if p.starts_with("/headers/") && p != "/headers/content-type" {
        return true;
    }
    [
        "token",
        "secret",
        "password",
        "auth",
        "cookie",
        "signature",
        "apikey",
        "api-key",
        "api_key",
    ]
    .iter()
    .any(|w| p.contains(w))
}

/// A short name for a case, from what it was sent.
fn suggested_name(input: &Value) -> String {
    let source = match input.get("body") {
        Some(body @ Value::Object(_)) => body,
        _ => input,
    };
    let text = match source {
        Value::Object(map) => map
            .iter()
            .filter(|(k, _)| k.as_str() != "receivedAt")
            .filter_map(|(k, v)| match v {
                Value::String(s) => Some(format!("{k} {s}")),
                Value::Number(n) => Some(format!("{k} {n}")),
                Value::Bool(b) => Some(format!("{k} {b}")),
                _ => None,
            })
            .take(3)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    match text.trim() {
        "" => "Saved run".into(),
        t if t.chars().count() > 60 => format!("{}…", t.chars().take(59).collect::<String>()),
        t => t.to_string(),
    }
}

/// What a run's outside reads emitted, by node id: every one must have
/// finished, so the test can replay it.
fn recorded(record: &RunRecord) -> AppResult<Value> {
    let mut out = serde_json::Map::new();
    for n in record
        .workflow
        .nodes
        .iter()
        .filter(|n| RECORDED_KINDS.contains(&n.kind.as_str()))
    {
        let Some(trace) = record.nodes.get(&n.id) else {
            continue;
        };
        match (&trace.status, &trace.outputs) {
            (NodeStatus::Done, Some(outputs)) => {
                out.insert(
                    n.id.clone(),
                    serde_json::to_value(outputs).map_err(|e| e.to_string())?,
                );
            }
            (NodeStatus::Skipped, _) => {}
            _ => {
                return Err(format!(
                    "“{}” didn't finish in this run, so there's nothing to replay",
                    n.label.as_deref().unwrap_or(&n.id)
                ));
            }
        }
    }
    Ok(Value::Object(out))
}

/// A History run as a test case to review: refused unless it succeeded and
/// its workflow can run as a test.
pub async fn capture(db: &Db, run_id: &str) -> AppResult<CaseDraft> {
    let id = run_id.to_string();
    let record = db.call(move |s| s.load_run(&id)).await?;
    if record.status != RunStatus::Succeeded {
        return Err("Only a run that succeeded can be saved as a test".into());
    }
    if record.from_node.is_some() {
        return Err(
            "This run started part-way (a re-run from a node); save a full run as a test".into(),
        );
    }
    if let Some(why) = unsupported(&record.workflow) {
        return Err(why);
    }
    let (trigger_node, input) = started_at(&record)
        .ok_or("This run didn't start at a trigger node, so it can't be replayed as a test")?;
    let mut fields = Vec::new();
    leaves(&input, "", &mut fields);
    let expectations = observed(&record, &trigger_node);
    if expectations.is_empty() {
        return Err(
            "This run took no branch and showed nothing, so there's nothing to check".into(),
        );
    }
    let recorded = recorded(&record)?;
    Ok(CaseDraft {
        workflow_id: record.workflow_id.clone(),
        run_id: record.id.clone(),
        recorded,
        name: suggested_name(&input),
        trigger_label: label(&record.workflow, &trigger_node),
        trigger_node,
        input,
        fields,
        expectations,
    })
}

/// Replaces the values at `paths` with [`REDACTED`]. Every path must be
/// in `input`. Returns the paths, and the values they had.
pub fn redact(input: &mut Value, paths: &[String]) -> AppResult<(Vec<String>, Vec<Value>)> {
    let mut done = BTreeSet::new();
    let mut values = Vec::new();
    for path in paths {
        let slot = input
            .pointer_mut(path)
            .ok_or_else(|| format!("the input has nothing at `{path}` to redact"))?;
        let old = std::mem::replace(slot, Value::String(REDACTED.into()));
        if done.insert(path.clone()) {
            values.push(old);
        }
    }
    Ok((done.into_iter().collect(), values))
}

/// Redacts `secrets` (values taken out of the input) wherever an expected
/// output repeats them, so the saved test holds none of them, and the
/// replayed run (which now carries `[redacted]`) still matches.
fn redact_outputs(value: &mut Value, secrets: &[Value]) {
    match value {
        Value::Object(map) => map.values_mut().for_each(|v| redact_outputs(v, secrets)),
        Value::Array(items) => items.iter_mut().for_each(|v| redact_outputs(v, secrets)),
        leaf if secrets.contains(leaf) => *leaf = Value::String(REDACTED.into()),
        Value::String(text) => {
            for secret in secrets {
                if let Value::String(secret) = secret
                    && secret != REDACTED
                    && secret.chars().count() >= 3
                    && text.contains(secret.as_str())
                {
                    *text = text.replace(secret.as_str(), REDACTED);
                }
            }
        }
        _ => {}
    }
}

/// Saves a reviewed case (or updates an existing test in place when `id` is set),
/// with its redacted values replaced first and any existing redactions preserved.
pub async fn save(db: &Db, case: NewCase) -> AppResult<TestCase> {
    let NewCase {
        id: existing_id,
        workflow_id,
        name,
        trigger_node,
        mut input,
        redact: paths,
        mut expectations,
        source_run_id,
        recorded,
    } = case;
    let recorded_explicit = match recorded {
        None | Some(Value::Null) => None,
        Some(v @ Value::Object(_)) => Some(v),
        Some(_) => return Err("`recorded` must map node ids to their outputs".into()),
    };
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Give the test a name".into());
    }
    if expectations.is_empty() {
        return Err("Keep at least one thing for the test to check".into());
    }
    let existing_id = existing_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let now = Utc::now().timestamp_millis();
    db.call(move |s| {
        let draft = s.load(&workflow_id)?;
        let existing = match &existing_id {
            Some(id) => {
                let found = s.case(id)?;
                if found.workflow_id != workflow_id {
                    return Err(flow_store::StoreError::Invalid(format!(
                        "test `{id}` belongs to another workflow"
                    )));
                }
                Some(found)
            }
            None => None,
        };
        let mut all_paths = Vec::new();
        if let Some(prev) = &existing {
            for ptr in &prev.redacted {
                if let Some(slot) = input.pointer_mut(ptr) {
                    *slot = Value::String(REDACTED.into());
                } else {
                    return Err(flow_store::StoreError::Invalid(format!(
                        "the input must keep redacted path `{ptr}`"
                    )));
                }
                all_paths.push(ptr.clone());
            }
        }
        all_paths.extend(paths);
        let (redacted, secrets) =
            redact(&mut input, &all_paths).map_err(flow_store::StoreError::Invalid)?;
        let fresh_secrets: Vec<Value> = secrets
            .into_iter()
            .filter(|v| v != &Value::String(REDACTED.into()))
            .collect();
        if !fresh_secrets.is_empty() {
            for e in &mut expectations {
                if let Expectation::Shown { title, value, .. } = e {
                    redact_outputs(title, &fresh_secrets);
                    redact_outputs(value, &fresh_secrets);
                }
            }
        }
        let stored = StoredCase {
            id: existing
                .as_ref()
                .map(|c| c.id.clone())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            workflow_id,
            name,
            trigger_node,
            input,
            redacted,
            expectations: serde_json::to_value(&expectations)?,
            source_run_id: source_run_id
                .or_else(|| existing.as_ref().and_then(|c| c.source_run_id.clone())),
            recorded: recorded_explicit
                .or_else(|| existing.as_ref().map(|c| c.recorded.clone()))
                .unwrap_or_else(|| Value::Object(Default::default())),
            created_at: existing.as_ref().map(|c| c.created_at).unwrap_or(now),
            updated_at: now,
        };
        s.save_case(&stored)?;
        test_case(stored, &draft).map_err(flow_store::StoreError::Invalid)
    })
    .await
}

fn expectations_of(stored: &StoredCase) -> AppResult<Vec<Expectation>> {
    serde_json::from_value(stored.expectations.clone())
        .map_err(|e| format!("test “{}” is unreadable: {e}", stored.name))
}

fn test_case(stored: StoredCase, draft: &Workflow) -> AppResult<TestCase> {
    let expectations = expectations_of(&stored)?;
    let has = |id: &str| draft.nodes.iter().any(|n| n.id == id);
    let mut deleted_nodes: Vec<String> = Vec::new();
    for node in std::iter::once(stored.trigger_node.as_str())
        .chain(expectations.iter().map(Expectation::node))
    {
        if !has(node) && !deleted_nodes.iter().any(|d| d == node) {
            deleted_nodes.push(node.to_string());
        }
    }
    Ok(TestCase {
        id: stored.id,
        workflow_id: stored.workflow_id,
        name: stored.name,
        trigger_node: stored.trigger_node,
        input: stored.input,
        redacted: stored.redacted,
        expectations,
        source_run_id: stored.source_run_id,
        created_at: stored.created_at,
        recorded_nodes: stored
            .recorded
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default(),
        deleted_nodes,
    })
}

/// A workflow's saved tests, oldest first, each flagged with the nodes it
/// names that the draft no longer has.
pub async fn list(db: &Db, workflow_id: &str) -> AppResult<Vec<TestCase>> {
    let id = workflow_id.to_string();
    let (draft, stored) = db.call(move |s| Ok((s.load(&id)?, s.cases(&id)?))).await?;
    stored.into_iter().map(|c| test_case(c, &draft)).collect()
}

pub async fn delete(db: &Db, test_id: &str) -> AppResult<()> {
    let id = test_id.to_string();
    db.call(move |s| s.delete_case(&id)).await
}

/// Runs a workflow's saved tests (or those of `only`) against its saved
/// draft, in a runtime of their own that saves nothing.
pub async fn run(
    db: &Db,
    engine: &Engine,
    workflow_id: &str,
    only: Option<&[String]>,
) -> AppResult<TestReport> {
    let id = workflow_id.to_string();
    let (draft, stored) = db.call(move |s| Ok((s.load(&id)?, s.cases(&id)?))).await?;
    run_against(engine, &draft, stored, only).await
}

/// Runs `cases` against `draft` (a snapshot: later edits don't change it).
pub async fn run_against(
    engine: &Engine,
    draft: &Workflow,
    cases: Vec<StoredCase>,
    only: Option<&[String]>,
) -> AppResult<TestReport> {
    let cases: Vec<StoredCase> = match only {
        Some(ids) => cases.into_iter().filter(|c| ids.contains(&c.id)).collect(),
        None => cases,
    };
    // Its own runtime: no History, no queue, nothing the runner sees.
    let runtime = Runtime::new(engine.clone(), Arc::new(NoHistory));
    let refused = unsupported(draft).or_else(|| engine.check(draft).err().map(|e| e.0.join("; ")));
    let mut results = Vec::with_capacity(cases.len());
    for case in cases {
        let recorded = case.recorded.clone();
        let test = test_case(case, draft)?;
        results.push(run_case(&runtime, draft, test, &recorded, refused.as_deref()).await);
    }
    let passed = results.iter().filter(|r| r.passed).count();
    Ok(TestReport {
        workflow_id: draft.id.clone(),
        passed,
        failed: results.len() - passed,
        cases: results,
    })
}

async fn run_case(
    runtime: &Runtime,
    draft: &Workflow,
    test: TestCase,
    recorded: &Value,
    refused: Option<&str>,
) -> CaseResult {
    let mut result = CaseResult {
        test_id: test.id.clone(),
        name: test.name.clone(),
        passed: false,
        error: None,
        status: None,
        duration_ms: 0,
        assertions: Vec::new(),
    };
    let replay = replayed(draft, recorded);
    let record = if let Some(why) = refused {
        result.error = Some(why.to_string());
        None
    } else if let Err(why) = &replay {
        result.error = Some(why.clone());
        None
    } else if !draft.nodes.iter().any(|n| n.id == test.trigger_node) {
        result.error = Some(format!(
            "Its trigger node `{}` was deleted from the workflow",
            test.trigger_node
        ));
        None
    } else {
        let request = RunRequest::new(draft.clone(), test.input.clone()).with_options(RunOptions {
            trigger: Some(test.trigger_node.clone()),
            recorded: replay.clone().unwrap_or_default(),
            ..Default::default()
        });
        match runtime.start(request, Arc::new(|_| {})) {
            Err(e) => {
                result.error = Some(e.0.join("; "));
                None
            }
            Ok(started) => {
                let run_id = started.run_id.clone();
                match tokio::time::timeout(CASE_TIMEOUT, started.wait()).await {
                    Ok(record) => record,
                    Err(_) => {
                        runtime.cancel(&run_id);
                        result.error = Some(format!(
                            "It didn't finish within {} s",
                            CASE_TIMEOUT.as_secs()
                        ));
                        None
                    }
                }
            }
        }
    };
    if let Some(record) = &record {
        result.status = Some(record.status);
        result.duration_ms = record.duration_ms;
        if record.status != RunStatus::Succeeded {
            result.error =
                Some(record.error.clone().unwrap_or_else(|| {
                    format!("The run ended {:?}", record.status).to_lowercase()
                }));
        }
    }
    result.assertions = test
        .expectations
        .iter()
        .map(|e| check(draft, record.as_ref(), e))
        .collect();
    result.passed = result.error.is_none() && result.assertions.iter().all(|a| a.passed);
    result
}

/// The outputs a test replays for the draft's outside reads. Every such
/// node must have a recording: a test never reads the network.
fn replayed(
    draft: &Workflow,
    recorded: &Value,
) -> Result<std::collections::HashMap<String, flow_nodes::Ports>, String> {
    let mut out = std::collections::HashMap::new();
    for n in draft
        .nodes
        .iter()
        .filter(|n| RECORDED_KINDS.contains(&n.kind.as_str()))
    {
        let name = n.label.as_deref().unwrap_or(&n.id);
        let Some(outputs) = recorded.get(&n.id) else {
            let what = if n.kind == GITHUB_ISSUES {
                "reads GitHub"
            } else if n.kind == OUTLOOK_MAIL {
                "reads Outlook"
            } else if n.kind == GMAIL_MAIL {
                "reads Gmail"
            } else if n.kind == NOTION_QUERY {
                "reads Notion"
            } else {
                "asks an AI model"
            };
            return Err(format!(
                "“{name}” {what}, and this test has no recording of it; \
                 save a new test from a run that has one"
            ));
        };
        let ports: flow_nodes::Ports = serde_json::from_value(outputs.clone())
            .map_err(|e| format!("the recording of “{name}” is unreadable: {e}"))?;
        out.insert(n.id.clone(), ports);
    }
    Ok(out)
}

/// What a node did in the run, in words, when it didn't do what was
/// expected.
fn did(record: &RunRecord, node: &str) -> String {
    match record.nodes.get(node) {
        Some(t) if t.status == NodeStatus::Failed => format!(
            "failed{}",
            t.error
                .as_deref()
                .map(|e| format!(": {e}"))
                .unwrap_or_default()
        ),
        Some(t) if t.status == NodeStatus::Done => "ran".into(),
        _ => "didn't run".into(),
    }
}

fn check(
    draft: &Workflow,
    record: Option<&RunRecord>,
    expectation: &Expectation,
) -> AssertionResult {
    let node = expectation.node();
    let node_label = label(draft, node);
    let expected = match expectation {
        Expectation::Branch { port, .. } => Value::String(port.clone()),
        Expectation::Shown { title, value, .. } => {
            serde_json::json!({ "title": title, "value": value })
        }
    };
    let mut out = AssertionResult {
        expectation: expectation.clone(),
        node_label: node_label.clone(),
        passed: false,
        node_deleted: false,
        expected,
        actual: Value::Null,
        message: String::new(),
    };
    if !draft.nodes.iter().any(|n| n.id == node) {
        out.node_deleted = true;
        out.message = format!("`{node}` was deleted from the workflow; update or delete this test");
        return out;
    }
    let Some(record) = record else {
        out.message = "Not checked: the test didn't run".into();
        return out;
    };
    match expectation {
        Expectation::Branch { port, .. } => match taken(record, node) {
            Some(actual) => {
                out.passed = &actual == port;
                out.message = if out.passed {
                    format!("“{node_label}” took “{port}”")
                } else {
                    format!("“{node_label}” took “{actual}”, expected “{port}”")
                };
                out.actual = Value::String(actual);
            }
            None => {
                out.message = format!(
                    "“{node_label}” {}, expected it to take “{port}”",
                    did(record, node)
                );
            }
        },
        Expectation::Shown { title, value, .. } => {
            match flow_runtime::shown(record)
                .into_iter()
                .find(|s| s.node == node)
            {
                Some(shown) => {
                    out.passed = &shown.title == title && &shown.value == value;
                    out.message = if out.passed {
                        format!("“{node_label}” showed what was expected")
                    } else {
                        format!("“{node_label}” showed something else")
                    };
                    out.actual = serde_json::json!({ "title": shown.title, "value": shown.value });
                }
                None => {
                    // Say which route it took instead, if another Display showed.
                    let instead: Vec<String> = flow_runtime::shown(record)
                        .into_iter()
                        .map(|s| format!("“{}”", label(draft, &s.node)))
                        .collect();
                    out.message = format!(
                        "“{node_label}” {}{}",
                        did(record, node),
                        if instead.is_empty() {
                            String::new()
                        } else {
                            format!("; {} showed instead", instead.join(", "))
                        }
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn greet_explains_why_its_run_cannot_be_saved() {
        let greet = crate::templates::bundle("greet").unwrap();
        assert_eq!(
            unsupported(&greet.workflow).as_deref(),
            Some("Runs that call another workflow can’t be saved as tests yet.")
        );
    }

    #[test]
    fn form_workflows_can_be_tested() {
        let signup: Workflow = serde_json::from_str(include_str!(
            "../../../docs/examples/cli/workshop-signup.json"
        ))
        .unwrap();
        assert_eq!(unsupported(&signup), None);
    }

    #[test]
    fn redaction_replaces_values_and_refuses_unknown_paths() {
        let mut input = json!({ "headers": { "x-api-key": "k-123", "content-type": "application/json" }, "body": { "id": "SH-1" } });
        let done = redact(
            &mut input,
            &["/headers/x-api-key".into(), "/headers/x-api-key".into()],
        )
        .unwrap();
        assert_eq!(
            done,
            (vec!["/headers/x-api-key".to_string()], vec![json!("k-123")])
        );
        assert_eq!(input["headers"]["x-api-key"], REDACTED);
        assert_eq!(input["body"]["id"], "SH-1");
        assert!(redact(&mut input, &["/nope".into()]).is_err());

        let mut shown = json!({ "id": "SH-42", "note": "Ship SH-42 today", "kg": 20 });
        redact_outputs(&mut shown, &[json!("SH-42")]);
        assert_eq!(
            shown,
            json!({ "id": REDACTED, "note": "Ship [redacted] today", "kg": 20 })
        );
    }

    #[test]
    fn fields_flag_sensitive_values() {
        let mut fields = Vec::new();
        leaves(
            &json!({ "headers": { "x-delivery-id": "d1", "content-type": "a" }, "body": { "a/b": 1, "token": "t" } }),
            "",
            &mut fields,
        );
        let flagged: Vec<(&str, bool)> = fields
            .iter()
            .map(|f| (f.path.as_str(), f.suggest_redact))
            .collect();
        assert_eq!(
            flagged,
            [
                ("/body/a~1b", false),
                ("/body/token", true),
                ("/headers/content-type", false),
                ("/headers/x-delivery-id", true),
            ]
        );
    }

    #[test]
    fn names_come_from_the_body() {
        assert_eq!(
            suggested_name(
                &json!({ "body": { "id": "SH-42", "weightKg": 20 }, "receivedAt": "x" })
            ),
            "id SH-42, weightKg 20"
        );
        assert_eq!(suggested_name(&Value::Null), "Saved run");
    }

    #[tokio::test]
    async fn save_updates_in_place_preserving_redactions_and_source_metadata() {
        use flow_core::{Node, Position};
        use flow_store::Store;

        let store = Store::open_in_memory().unwrap();
        let mut wf = store.create("Signup check").unwrap();
        wf.nodes = vec![
            Node {
                id: "form".into(),
                kind: MANUAL.into(),
                label: Some("Start".into()),
                position: Position { x: 0.0, y: 0.0 },
                config: json!({}),
                pinned: None,
            },
            Node {
                id: "out".into(),
                kind: DISPLAY.into(),
                label: Some("Reply".into()),
                position: Position { x: 200.0, y: 0.0 },
                config: json!({}),
                pinned: None,
            },
        ];
        store.save(&wf).unwrap();
        let other = store.create("Other workflow").unwrap();
        let db = Db::new(store);

        let created = save(
            &db,
            NewCase {
                id: None,
                workflow_id: wf.id.clone(),
                name: "Wrong test label".into(),
                trigger_node: "form".into(),
                input: json!({ "apiKey": "secret-123", "name": "Ada" }),
                redact: vec!["/apiKey".into()],
                expectations: vec![Expectation::Shown {
                    node: "out".into(),
                    title: "Hi".into(),
                    value: json!("Hello secret-123"),
                }],
                source_run_id: Some("run-1".into()),
                recorded: Some(json!({ "lookup": { "rows": ["r1"] } })),
            },
        )
        .await
        .unwrap();

        assert_eq!(created.input["apiKey"], REDACTED);
        assert_eq!(created.redacted, vec!["/apiKey"]);
        assert_eq!(
            created.expectations,
            vec![Expectation::Shown {
                node: "out".into(),
                title: "Hi".into(),
                value: json!("Hello [redacted]"),
            }]
        );

        let updated = save(
            &db,
            NewCase {
                id: Some(created.id.clone()),
                workflow_id: wf.id.clone(),
                name: "Updated label".into(),
                trigger_node: "form".into(),
                input: json!({ "apiKey": "different-val", "name": "Grace" }),
                redact: vec![],
                expectations: vec![Expectation::Shown {
                    node: "out".into(),
                    title: "Hi".into(),
                    value: json!("Welcome Grace"),
                }],
                source_run_id: None,
                recorded: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(updated.id, created.id);
        assert_eq!(updated.created_at, created.created_at);
        assert_eq!(updated.name, "Updated label");
        assert_eq!(updated.input["name"], "Grace");
        assert_eq!(updated.input["apiKey"], REDACTED);
        assert_eq!(updated.redacted, vec!["/apiKey"]);
        assert_eq!(updated.source_run_id.as_deref(), Some("run-1"));
        assert_eq!(
            db.with(|s| s.case(&created.id)).unwrap().recorded,
            json!({ "lookup": { "rows": ["r1"] } })
        );
        assert_eq!(db.with(|s| s.cases(&wf.id)).unwrap().len(), 1);

        // Dropping an existing redacted path is refused.
        let dropped = save(
            &db,
            NewCase {
                id: Some(created.id.clone()),
                workflow_id: wf.id.clone(),
                name: "Missing redact".into(),
                trigger_node: "form".into(),
                input: json!({ "name": "Grace" }),
                redact: vec![],
                expectations: updated.expectations.clone(),
                source_run_id: None,
                recorded: None,
            },
        )
        .await;
        assert!(dropped.is_err());

        // Editing across workflows is refused.
        let wrong_wf = save(
            &db,
            NewCase {
                id: Some(created.id.clone()),
                workflow_id: other.id,
                name: "Wrong workflow".into(),
                trigger_node: "form".into(),
                input: json!({ "apiKey": REDACTED, "name": "Grace" }),
                redact: vec![],
                expectations: updated.expectations,
                source_run_id: None,
                recorded: None,
            },
        )
        .await;
        assert!(wrong_wf.is_err());
    }
}
