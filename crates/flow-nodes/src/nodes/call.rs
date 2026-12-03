//! Call workflow: runs another saved workflow as a sub-run of this one and
//! returns what it displayed. Wired to an agent's Tools port, the called
//! workflow's input form becomes the tool's arguments.

use std::sync::Arc;

use async_trait::async_trait;
use flow_core::check::name_of;
use flow_core::run::{NodeStatus, NodeTrace, RunStatus};
use flow_core::{RunParent, RunRecord, Workflow};
use serde_json::{Map, Value, json};

use super::{out, scope_with_input};
use crate::kinds::{DISPLAY, MANUAL};
use crate::{
    ChildRun, NodeContext, NodeError, NodeExecutor, Ports, RunPolicy, ToolShape, WorkflowCaller,
    template,
};

pub struct CallWorkflow(pub Arc<dyn WorkflowCaller>);

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CallWorkflowConfig {
    /// The workflow's id (or exact name).
    pub workflow: String,
    /// The child's run input: an object of its Manual trigger's fields.
    pub input: String,
    /// The node (id or label) whose output to return; empty for the
    /// child's Display nodes.
    pub output: String,
    pub max_depth: u32,
}

impl Default for CallWorkflowConfig {
    fn default() -> Self {
        Self {
            workflow: String::new(),
            input: "{{ input }}".into(),
            output: String::new(),
            max_depth: DEFAULT_MAX_DEPTH,
        }
    }
}

pub const DEFAULT_MAX_DEPTH: u32 = 8;

/// The Manual trigger's input fields: `(name, type)`.
fn form_fields(wf: &Workflow) -> Vec<(String, String)> {
    let Some(trigger) = wf.nodes.iter().find(|n| n.kind == MANUAL) else {
        return vec![];
    };
    trigger.config["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let name = f["name"].as_str()?.trim();
            (!name.is_empty()).then(|| {
                let ty = f["type"].as_str().unwrap_or("text");
                (name.to_string(), ty.to_string())
            })
        })
        .collect()
}

/// The JSON Schema of a workflow's input form.
pub fn input_schema(wf: &Workflow) -> Value {
    let fields = form_fields(wf);
    let properties: Map<String, Value> = fields
        .iter()
        .map(|(name, ty)| {
            let schema = match ty.as_str() {
                "number" => json!({ "type": "number" }),
                "boolean" => json!({ "type": "boolean" }),
                "file" => json!({ "type": "string", "description": "A file path" }),
                _ => json!({ "type": "string" }),
            };
            (name.clone(), schema)
        })
        .collect();
    let required: Vec<&String> = fields.iter().map(|(n, _)| n).collect();
    json!({ "type": "object", "properties": properties, "required": required })
}

/// Shapes a value into the child's run input. An object is used as is;
/// anything else fills the form's only field (or a field named `input`).
fn child_input(value: Value, wf: &Workflow) -> Value {
    match value {
        Value::Object(_) => value,
        Value::Null => json!({}),
        other => {
            let fields = form_fields(wf);
            let name = match fields.as_slice() {
                [(only, _)] => only.clone(),
                _ => "input".into(),
            };
            json!({ name: other })
        }
    }
}

/// What a finished child run returns: the chosen node's output, or what
/// its Display nodes showed (one value, or an object by label).
fn result(record: &RunRecord, output: &str) -> Result<Value, NodeError> {
    let wf = &record.workflow;
    let label = |id: &str| name_of(wf, |_| None, id);
    // A Display node's value is its input; other nodes' is their output
    // (the only port's value, or every port's).
    let shown = |trace: &NodeTrace| -> Value {
        trace
            .inputs
            .as_ref()
            .and_then(|i| i.get("in"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let value_of = |node: &flow_core::Node, trace: &NodeTrace| -> Value {
        match &trace.outputs {
            _ if node.kind == DISPLAY => shown(trace),
            Some(outputs) if outputs.len() == 1 => {
                outputs.values().next().cloned().unwrap_or_default()
            }
            Some(outputs) if !outputs.is_empty() => Value::Object(outputs.clone()),
            _ => shown(trace),
        }
    };
    let output = output.trim();
    if !output.is_empty() {
        let node = wf
            .nodes
            .iter()
            .find(|n| n.id == output)
            .or_else(|| wf.nodes.iter().find(|n| label(&n.id) == output))
            .ok_or_else(|| NodeError(format!("“{}” has no node “{output}” to return", wf.name)))?;
        let trace = record
            .nodes
            .get(&node.id)
            .filter(|t| t.status == NodeStatus::Done);
        return Ok(trace.map(|t| value_of(node, t)).unwrap_or(Value::Null));
    }
    let shown: Vec<(String, Value)> = wf
        .nodes
        .iter()
        .filter(|n| n.kind == DISPLAY)
        .filter_map(|n| {
            let trace = record.nodes.get(&n.id)?;
            (trace.status == NodeStatus::Done).then(|| (label(&n.id), shown(trace)))
        })
        .collect();
    let displays = wf.nodes.iter().filter(|n| n.kind == DISPLAY).count();
    match shown.len() {
        0 if displays == 0 => Err(NodeError(format!(
            "“{}” has no Display node; add one, or set Return to the node whose output you want",
            wf.name
        ))),
        0 => Ok(Value::Null),
        1 if displays == 1 => Ok(shown.into_iter().next().map(|(_, v)| v).unwrap_or_default()),
        _ => Ok(Value::Object(shown.into_iter().collect())),
    }
}

#[async_trait]
impl NodeExecutor for CallWorkflow {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let config: CallWorkflowConfig = crate::config::parse(config)?;
        let id = config.workflow.trim();
        if id.is_empty() {
            return Err(NodeError::new("pick a workflow to call"));
        }
        let depth = ctx.depth() + 1;
        let max = config.max_depth.max(1);
        if depth > max {
            return Err(NodeError(format!(
                "workflows call each other more than {max} deep; check for a workflow that calls itself"
            )));
        }
        let wf = self.0.load(id).await.map_err(NodeError)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let input = child_input(template::eval(&config.input, &scope)?, &wf);
        let name = wf.name.clone();
        let record = self
            .0
            .run(ChildRun {
                workflow: wf,
                input,
                parent: RunParent {
                    run_id: ctx.run_id.clone(),
                    node_id: ctx.node_id.clone(),
                    depth,
                },
                cancel: ctx.cancel.clone(),
            })
            .await
            .map_err(NodeError)?;
        ctx.log(format!("child run {} of “{name}”", record.id));
        match record.status {
            RunStatus::Succeeded => {}
            RunStatus::Failed => {
                return Err(NodeError(format!(
                    "“{name}” failed: {}",
                    record.error.as_deref().unwrap_or("error")
                )));
            }
            RunStatus::Cancelled => return Err(NodeError(format!("“{name}” was cancelled"))),
            RunStatus::Running | RunStatus::Waiting | RunStatus::Interrupted => {
                return Err(NodeError(format!("“{name}” stopped before it finished")));
            }
        }
        let mut ports = out("out", result(&record, &config.output)?);
        ports.insert(
            "run".into(),
            json!({ "runId": record.id, "workflowId": record.workflow_id }),
        );
        Ok(ports)
    }

    /// The child has its own timeouts; the call waits for it.
    fn policy(&self, config: &Value) -> RunPolicy {
        RunPolicy {
            timeout: None,
            ..RunPolicy::from_config(config)
        }
    }

    async fn as_tool(&self, config: &Value) -> Option<ToolShape> {
        let config: CallWorkflowConfig = crate::config::parse(config).ok()?;
        let wf = self.0.load(config.workflow.trim()).await.ok()?;
        let fields: Vec<String> = form_fields(&wf).into_iter().map(|(n, _)| n).collect();
        let mut description = format!("Runs the workflow “{}”", wf.name);
        if !fields.is_empty() {
            description.push_str(&format!(" with its inputs {}", fields.join(", ")));
        }
        description.push('.');
        Some(ToolShape {
            description,
            input_schema: input_schema(&wf),
        })
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![Builtin::runs(
        cfg(
            io(
                def(
                    crate::kinds::CALL_WORKFLOW,
                    "Call workflow",
                    Logic,
                    "Run another workflow and use its result",
                    "workflow",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Result", Any), port("run", "Child run", Object)],
            ),
            vec![
                (
                    "workflow",
                    about(
                        placeholder(
                            json!({ "type": "string", "title": "Workflow", "default": "", "x-widget": "workflow" }),
                            "Pick a workflow",
                        ),
                        "The saved workflow to run. Its Manual trigger's fields are its inputs.",
                    ),
                ),
                (
                    "input",
                    about(
                        text("Input", "{{ input }}", Some("template")),
                        "An object of the workflow's input fields. Any other value fills its only field.",
                    ),
                ),
                (
                    "output",
                    about(
                        placeholder(text("Return", "", None), "What its Display nodes show"),
                        "The node (id or name) whose output to return; empty for the Display nodes.",
                    ),
                ),
                (
                    "maxDepth",
                    about(
                        integer("Max depth", 1, 32, DEFAULT_MAX_DEPTH as i64),
                        "How deep workflows may call each other before the call fails.",
                    ),
                ),
            ],
        )
        .summary("workflow"),
        |deps| Arc::new(CallWorkflow(deps.workflows.clone())),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use flow_core::Node;

    fn node(id: &str, kind: &str, config: Value) -> Node {
        serde_json::from_value(json!({
            "id": id, "kind": kind, "position": { "x": 0, "y": 0 }, "config": config
        }))
        .unwrap()
    }

    fn child() -> Workflow {
        Workflow {
            id: "wf-child".into(),
            name: "Lookup".into(),
            nodes: vec![
                node(
                    "start",
                    MANUAL,
                    json!({ "fields": [{ "name": "city", "type": "text" }, { "name": "days", "type": "number" }] }),
                ),
                node("show", DISPLAY, json!({})),
            ],
            edges: vec![],
            frames: vec![],
        }
    }

    fn trace(status: NodeStatus, inputs: Value, outputs: Value) -> NodeTrace {
        NodeTrace {
            status,
            inputs: inputs.as_object().cloned(),
            outputs: outputs.as_object().cloned(),
            ..NodeTrace::default()
        }
    }

    /// Answers every call with a run whose Display showed the input.
    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<(Value, RunParent)>>,
        status: Option<RunStatus>,
    }

    #[async_trait]
    impl WorkflowCaller for Fake {
        async fn load(&self, workflow: &str) -> Result<Workflow, String> {
            match workflow {
                "wf-child" | "Lookup" => Ok(child()),
                other => Err(format!("there's no workflow `{other}`")),
            }
        }

        async fn run(&self, call: ChildRun) -> Result<RunRecord, String> {
            self.calls
                .lock()
                .unwrap()
                .push((call.input.clone(), call.parent.clone()));
            let nodes = BTreeMap::from([
                (
                    "start".to_string(),
                    trace(NodeStatus::Done, json!({}), json!({ "out": call.input })),
                ),
                (
                    "show".to_string(),
                    trace(
                        NodeStatus::Done,
                        json!({ "in": call.input }),
                        json!({ "display": { "value": call.input } }),
                    ),
                ),
            ]);
            let status = self.status.unwrap_or(RunStatus::Succeeded);
            Ok(RunRecord {
                id: "child-run".into(),
                workflow_id: call.workflow.id.clone(),
                started_at: 0,
                duration_ms: 1,
                status,
                error: (status == RunStatus::Failed).then(|| "Fetch: 500".into()),
                input: call.input,
                from_node: None,
                trigger: None,
                workflow: call.workflow,
                nodes,
                waits: Vec::new(),
            })
        }
    }

    fn ctx(parent: Option<RunParent>) -> NodeContext {
        NodeContext::detached(json!({})).with_parent(parent)
    }

    #[tokio::test]
    async fn calls_the_workflow_and_returns_what_it_displayed() {
        let fake = Arc::new(Fake::default());
        let node = CallWorkflow(fake.clone());
        let got = node
            .execute(
                out("in", json!({ "city": "Oslo", "days": 2 })),
                &json!({ "workflow": "wf-child" }),
                &ctx(None),
            )
            .await
            .unwrap();
        assert_eq!(got["out"], json!({ "city": "Oslo", "days": 2 }));
        assert_eq!(
            got["run"],
            json!({ "runId": "child-run", "workflowId": "wf-child" })
        );
        let calls = fake.calls.lock().unwrap();
        assert_eq!(
            calls[0].1,
            RunParent {
                run_id: "test".into(),
                node_id: "node".into(),
                depth: 1
            }
        );
    }

    #[tokio::test]
    async fn shapes_input_and_picks_an_output() {
        let fake = Arc::new(Fake::default());
        let node = CallWorkflow(fake.clone());
        // Not an object, and the form has two fields: it goes in `input`.
        let config = json!({ "workflow": "Lookup", "input": "{{ input.q }}", "output": "start" });
        let got = node
            .execute(out("in", json!({ "q": "Oslo" })), &config, &ctx(None))
            .await
            .unwrap();
        assert_eq!(got["out"], json!({ "input": "Oslo" }));

        let err = node
            .execute(
                Ports::new(),
                &json!({ "workflow": "Lookup", "output": "nope" }),
                &ctx(None),
            )
            .await
            .unwrap_err();
        assert_eq!(err.0, "“Lookup” has no node “nope” to return");
    }

    #[tokio::test]
    async fn reports_failures_and_caps_depth() {
        let node = CallWorkflow(Arc::new(Fake {
            status: Some(RunStatus::Failed),
            ..Fake::default()
        }));
        let config = json!({ "workflow": "wf-child" });
        let err = node
            .execute(Ports::new(), &config, &ctx(None))
            .await
            .unwrap_err();
        assert_eq!(err.0, "“Lookup” failed: Fetch: 500");

        let deep = RunParent {
            run_id: "r".into(),
            node_id: "n".into(),
            depth: 8,
        };
        let err = node
            .execute(Ports::new(), &config, &ctx(Some(deep)))
            .await
            .unwrap_err();
        assert!(err.0.contains("more than 8 deep"), "{err}");

        let err = node
            .execute(Ports::new(), &json!({}), &ctx(None))
            .await
            .unwrap_err();
        assert_eq!(err.0, "pick a workflow to call");

        let err = CallWorkflow(Arc::new(crate::NoWorkflows))
            .execute(Ports::new(), &config, &ctx(None))
            .await
            .unwrap_err();
        assert!(err.0.contains("isn't available"), "{err}");
    }

    #[tokio::test]
    async fn exposes_the_input_form_as_a_tool_schema() {
        let node = CallWorkflow(Arc::new(Fake::default()));
        let shape = node
            .as_tool(&json!({ "workflow": "wf-child" }))
            .await
            .unwrap();
        assert_eq!(
            shape.input_schema,
            json!({
                "type": "object",
                "properties": { "city": { "type": "string" }, "days": { "type": "number" } },
                "required": ["city", "days"]
            })
        );
        assert_eq!(
            shape.description,
            "Runs the workflow “Lookup” with its inputs city, days."
        );
        assert!(node.as_tool(&json!({ "workflow": "x" })).await.is_none());
    }
}
