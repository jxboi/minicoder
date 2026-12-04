//! The scheduler. A run executes a set of nodes: each starts as soon as
//! everything it waits for has settled, so independent branches run
//! concurrently. A loop node runs its branch as a nested set, once per item.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use flow_nodes::{Join, NodeContext, NodeSignal, NodeTool, Ports, Redactor, ToolCall};
use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use serde_json::{Map, Value, json};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::events::RunEvent;
use crate::plan::Plan;
use flow_core::run::{NodeStatus, Origin};

pub type EventSink = Arc<dyn Fn(RunEvent) + Send + Sync>;

#[derive(Debug, Clone)]
pub(crate) struct NodeResult {
    pub status: NodeStatus,
    pub inputs: Ports,
    pub outputs: Ports,
    pub error: Option<String>,
    pub duration: Duration,
}

impl NodeResult {
    /// A node from the previous run whose outputs a re-run reuses.
    pub fn reused(outputs: Ports) -> Self {
        Self {
            status: NodeStatus::Done,
            outputs,
            ..Self::skipped()
        }
    }

    pub fn skipped() -> Self {
        Self {
            status: NodeStatus::Skipped,
            inputs: Ports::new(),
            outputs: Ports::new(),
            error: None,
            duration: Duration::ZERO,
        }
    }
}

pub(crate) type Results = HashMap<usize, NodeResult>;

pub(crate) struct Run {
    pub id: String,
    pub workflow_id: String,
    pub plan: Plan,
    pub input: Value,
    /// Set when another workflow called this one.
    pub parent: Option<flow_core::RunParent>,
    pub cancel: CancellationToken,
    /// Already applied by `sink`; executors add the secrets they resolve.
    pub sink: EventSink,
    pub redactor: Redactor,
    /// Where nodes that pause open their waits.
    pub waits: flow_nodes::Waits,
}

/// Everything a set can read: what settled outside it, plus its own results.
struct View<'a> {
    base: &'a Results,
    local: &'a Results,
}

impl View<'_> {
    fn get(&self, n: usize) -> Option<&NodeResult> {
        self.local.get(&n).or_else(|| self.base.get(&n))
    }

    fn snapshot(&self) -> Results {
        let mut all = self.base.clone();
        all.extend(self.local.iter().map(|(k, v)| (*k, v.clone())));
        all
    }
}

enum Decision {
    Wait,
    Skip(&'static str),
    Start(Ports),
}

fn ms(d: Duration) -> u64 {
    d.as_millis().try_into().unwrap_or(u64::MAX)
}

impl Run {
    fn emit(&self, event: RunEvent) {
        (self.sink)(event)
    }

    /// Runs `set` to completion and returns the result of each of its
    /// nodes (for a loop, also its branch's aggregated results).
    pub fn run_set(
        self: Arc<Self>,
        set: Vec<usize>,
        base: Arc<Results>,
        iteration: Option<u32>,
        extra: Map<String, Value>,
    ) -> BoxFuture<'static, Results> {
        async move {
            let plan = &self.plan;
            let mut pending = plan.direct(&set);
            let members: HashSet<usize> = pending.iter().copied().collect();
            let mut local = Results::new();
            let mut running = JoinSet::new();
            let mut task_node = HashMap::new();

            loop {
                if !self.cancel.is_cancelled() {
                    let mut still = Vec::with_capacity(pending.len());
                    for n in std::mem::take(&mut pending) {
                        let view = View {
                            base: &base,
                            local: &local,
                        };
                        match self.decide(n, &members, &view) {
                            Decision::Wait => still.push(n),
                            Decision::Skip(reason) => {
                                self.emit(RunEvent::NodeFinished {
                                    node: plan.nodes[n].id.clone(),
                                    iteration,
                                    status: NodeStatus::Skipped,
                                    duration_ms: 0,
                                    reason: Some(reason.into()),
                                    iterations: None,
                                    origin: None,
                                });
                                local.insert(n, NodeResult::skipped());
                            }
                            Decision::Start(inputs) => {
                                let snapshot = Arc::new(view.snapshot());
                                let run = self.clone();
                                let extra = extra.clone();
                                let handle = running.spawn(async move {
                                    run.run_node(n, inputs, snapshot, iteration, extra).await
                                });
                                task_node.insert(handle.id(), n);
                            }
                        }
                    }
                    pending = still;
                }

                let Some(joined) = running.join_next_with_id().await else {
                    if !pending.is_empty() && !self.cancel.is_cancelled() {
                        // Only reachable if a loop's branch waits on the
                        // loop's own output through another path.
                        for n in pending.drain(..) {
                            self.finish_failed(
                                n,
                                iteration,
                                "can't be scheduled: it waits on itself through a loop".into(),
                                Instant::now(),
                            );
                            local.insert(n, failed("can't be scheduled", Ports::new()));
                        }
                    }
                    break;
                };
                match joined {
                    Ok((_, results)) => local.extend(results),
                    Err(e) => {
                        let n = task_node[&e.id()];
                        let message = if e.is_panic() {
                            "the node crashed"
                        } else {
                            "the node was stopped"
                        };
                        self.finish_failed(n, iteration, message.into(), Instant::now());
                        local.insert(n, failed(message, Ports::new()));
                    }
                }
            }
            local
        }
        .boxed()
    }

    fn decide(&self, n: usize, members: &HashSet<usize>, view: &View) -> Decision {
        let plan = &self.plan;
        let node = &plan.nodes[n];
        let deps = plan.deps(n);
        let settled = deps
            .iter()
            .all(|d| !members.contains(d) || view.get(*d).is_some());

        let mut delivered: Vec<(&str, Value)> = Vec::new();
        let mut upstream_failed = false;
        for e in &plan.incoming[n] {
            match view.get(e.source) {
                Some(r) if r.status == NodeStatus::Done => {
                    if let Some(v) = r.outputs.get(&e.source_port) {
                        delivered.push((&e.target_port, v.clone()));
                    }
                }
                Some(r) if matches!(r.status, NodeStatus::Failed | NodeStatus::Cancelled) => {
                    upstream_failed = true;
                }
                _ => {}
            }
        }

        let eager = node.join == Join::Any && !delivered.is_empty();
        if !settled && !eager {
            return Decision::Wait;
        }
        if upstream_failed && !eager {
            return Decision::Skip("an earlier step failed");
        }
        if !plan.incoming[n].is_empty() && delivered.is_empty() {
            return Decision::Skip("no input arrived (branch not taken)");
        }
        let mut inputs = Ports::new();
        for (port, value) in delivered {
            if node.multiple.contains(port) {
                let list = inputs
                    .entry(port.to_string())
                    .or_insert_with(|| Value::Array(vec![]));
                list.as_array_mut().expect("list").push(value);
            } else {
                inputs.insert(port.to_string(), value);
            }
        }
        Decision::Start(inputs)
    }

    /// The template scope a node sees.
    fn scope(&self, results: &Results, extra: &Map<String, Value>) -> Value {
        let mut nodes = Map::new();
        for (&i, r) in results {
            let n = &self.plan.nodes[i];
            if r.status == NodeStatus::Done {
                nodes.insert(
                    n.id.clone(),
                    json!({ "output": r.outputs, "label": n.name }),
                );
            }
        }
        let mut scope = Map::new();
        scope.insert("nodes".into(), Value::Object(nodes));
        scope.extend(extra.clone());
        Value::Object(scope)
    }

    fn finish_failed(&self, n: usize, iteration: Option<u32>, message: String, started: Instant) {
        let id = self.plan.nodes[n].id.clone();
        self.emit(RunEvent::NodeError {
            node: id.clone(),
            iteration,
            message,
            attempt: 1,
            will_retry: false,
        });
        self.emit(RunEvent::NodeFinished {
            node: id,
            iteration,
            status: NodeStatus::Failed,
            duration_ms: ms(started.elapsed()),
            reason: None,
            iterations: None,
            origin: None,
        });
    }

    /// Runs one node with its timeout and retries; for a loop node, then its
    /// branch once per item.
    async fn run_node(
        self: Arc<Self>,
        n: usize,
        inputs: Ports,
        snapshot: Arc<Results>,
        iteration: Option<u32>,
        extra: Map<String, Value>,
    ) -> Results {
        let node = &self.plan.nodes[n];
        let started = Instant::now();
        self.emit(RunEvent::NodeStarted {
            node: node.id.clone(),
            iteration,
            inputs: inputs.clone(),
        });
        let scope = self.scope(&snapshot, &extra);
        let outcome = match self.tools_for(n, &snapshot, iteration, &extra).await {
            Ok(tools) => {
                let ctx = self.context(n, iteration, scope).with_tools(tools);
                self.attempts(n, &inputs, &ctx, iteration).await
            }
            Err(message) => {
                self.emit(RunEvent::NodeError {
                    node: node.id.clone(),
                    iteration,
                    message: message.clone(),
                    attempt: 1,
                    will_retry: false,
                });
                Err(Stop::Failed(message))
            }
        };
        let mut results = Results::new();
        let outcome = match (outcome, node.map) {
            (Ok(ports), Some(spec)) => {
                let done = self
                    .run_loop(n, spec, ports, &snapshot, iteration, &extra, &mut results)
                    .await;
                if let Err(Stop::Failed(message)) = &done {
                    self.emit(RunEvent::NodeError {
                        node: node.id.clone(),
                        iteration,
                        message: message.clone(),
                        attempt: 1,
                        will_retry: false,
                    });
                }
                done
            }
            (other, _) => other,
        };
        // A failure the node routes to its error output.
        let (outcome, reason) = match outcome {
            Err(Stop::Failed(message)) if node.policy.on_error => {
                let input = match inputs.get("in") {
                    Some(v) => v.clone(),
                    None => Value::Object(inputs.clone()),
                };
                let error = json!({ "error": message, "input": input });
                let ports = Ports::from_iter([(flow_core::ERROR_PORT.to_string(), error)]);
                (
                    Ok(ports),
                    Some("failed; sent to its error output".to_string()),
                )
            }
            other => (other, None),
        };

        let duration = started.elapsed();
        let result = match outcome {
            Ok(outputs) => {
                self.emit(RunEvent::NodeOutput {
                    node: node.id.clone(),
                    iteration,
                    outputs: outputs.clone(),
                });
                NodeResult {
                    status: NodeStatus::Done,
                    inputs,
                    outputs,
                    error: None,
                    duration,
                }
            }
            Err(Stop::Failed(message)) => failed(&message, inputs),
            Err(Stop::Cancelled) => NodeResult {
                status: NodeStatus::Cancelled,
                ..NodeResult::skipped()
            },
        };
        self.emit(RunEvent::NodeFinished {
            node: node.id.clone(),
            iteration,
            status: result.status,
            duration_ms: ms(duration),
            reason,
            iterations: None,
            origin: self.origin(n, result.status),
        });
        results.insert(n, NodeResult { duration, ..result });
        results
    }

    /// Pinned nodes report where their outputs came from.
    fn origin(&self, n: usize, status: NodeStatus) -> Option<Origin> {
        (status == NodeStatus::Done && self.plan.nodes[n].pinned.is_some())
            .then_some(Origin::Pinned)
    }

    /// A node's context; its signals become token and log events.
    fn context(&self, n: usize, iteration: Option<u32>, scope: Value) -> NodeContext {
        let id = self.plan.nodes[n].id.clone();
        let signals: Arc<dyn Fn(NodeSignal) + Send + Sync> = {
            let sink = self.sink.clone();
            let id = id.clone();
            Arc::new(move |signal| {
                sink(match signal {
                    NodeSignal::Token(text) => RunEvent::NodeToken {
                        node: id.clone(),
                        iteration,
                        text,
                    },
                    NodeSignal::Log(line) => RunEvent::NodeLog {
                        node: id.clone(),
                        iteration,
                        line,
                    },
                    NodeSignal::Usage {
                        model,
                        input_tokens,
                        output_tokens,
                    } => RunEvent::NodeUsage {
                        node: id.clone(),
                        iteration,
                        model,
                        input_tokens,
                        output_tokens,
                    },
                    NodeSignal::Waiting(wait) => RunEvent::NodeWaiting {
                        node: id.clone(),
                        iteration,
                        wait,
                    },
                    NodeSignal::Resumed { key, answer } => RunEvent::NodeResumed {
                        node: id.clone(),
                        iteration,
                        key,
                        answer,
                    },
                    NodeSignal::Fault(fault) => RunEvent::NodeFault {
                        node: id.clone(),
                        iteration,
                        fault,
                    },
                })
            })
        };
        NodeContext::new(
            self.id.clone(),
            id,
            self.input.clone(),
            scope,
            self.cancel.child_token(),
            signals,
        )
        .with_redactor(self.redactor.clone())
        .with_parent(self.parent.clone())
        .with_workflow(self.workflow_id.clone())
        .with_iteration(iteration)
        .with_waits(self.waits.clone())
    }

    /// The tools an agent node may call: one per node on its tools port,
    /// or each tool a node there offers (an MCP server's). Fails when such
    /// a node can't list its tools.
    async fn tools_for(
        self: &Arc<Self>,
        n: usize,
        snapshot: &Arc<Results>,
        iteration: Option<u32>,
        extra: &Map<String, Value>,
    ) -> Result<Vec<NodeTool>, String> {
        let mut used = HashSet::new();
        let mut tools = Vec::with_capacity(self.plan.tools[n].len());
        for &t in &self.plan.tools[n] {
            let node = &self.plan.nodes[t];
            let call_with = |wrap: Option<String>| -> ToolCall {
                let run = self.clone();
                let snapshot = snapshot.clone();
                let extra = extra.clone();
                Arc::new(move |input| {
                    let input = match &wrap {
                        Some(tool) => json!({ "tool": tool, "arguments": input }),
                        None => input,
                    };
                    run.clone()
                        .call_tool(t, input, snapshot.clone(), iteration, extra.clone())
                        .boxed()
                })
            };
            if let Some(set) = node.executor.tool_set(&node.config).await {
                let set = set.map_err(|e| format!("“{}” can't list its tools: {e}", node.name))?;
                for tool in set {
                    tools.push(NodeTool {
                        name: unique_tool_name(&tool.name, &mut used),
                        description: tool.shape.description,
                        input_schema: Some(tool.shape.input_schema),
                        call: call_with(Some(tool.name)),
                    });
                }
                continue;
            }
            let name = unique_tool_name(&node.name, &mut used);
            let (description, input_schema) = match node.executor.as_tool(&node.config).await {
                Some(shape) => (
                    format!("{}: {}", node.name, shape.description),
                    Some(shape.input_schema),
                ),
                None => (tool_description(node), None),
            };
            tools.push(NodeTool {
                name,
                description,
                input_schema,
                call: call_with(None),
            });
        }
        Ok(tools)
    }

    /// Runs a tool node for its agent, reporting it like any other node.
    async fn call_tool(
        self: Arc<Self>,
        t: usize,
        input: Value,
        snapshot: Arc<Results>,
        iteration: Option<u32>,
        extra: Map<String, Value>,
    ) -> Result<Value, String> {
        let node = &self.plan.nodes[t];
        let started = Instant::now();
        let mut inputs = Ports::new();
        inputs.insert("in".into(), input);
        self.emit(RunEvent::NodeStarted {
            node: node.id.clone(),
            iteration,
            inputs: inputs.clone(),
        });
        let mut scope = self.scope(&snapshot, &extra);
        scope["input"] = inputs["in"].clone();
        let ctx = self.context(t, iteration, scope);
        let outcome = self.attempts(t, &inputs, &ctx, iteration).await;
        // A tool node runs once per call, and its trace keeps the last
        // call's inputs and outputs; its log keeps every call.
        let line = match &outcome {
            Ok(outputs) => format!(
                "tool call: {} → {}",
                brief(&inputs["in"]),
                brief(&Value::Object(outputs.clone()))
            ),
            Err(Stop::Failed(message)) => {
                format!("tool call: {} failed: {message}", brief(&inputs["in"]))
            }
            Err(Stop::Cancelled) => format!("tool call: {} cancelled", brief(&inputs["in"])),
        };
        self.emit(RunEvent::NodeLog {
            node: node.id.clone(),
            iteration,
            line,
        });
        let (status, result) = match outcome {
            Ok(outputs) => {
                self.emit(RunEvent::NodeOutput {
                    node: node.id.clone(),
                    iteration,
                    outputs: outputs.clone(),
                });
                let value = match node.first_output.as_ref().and_then(|p| outputs.get(p)) {
                    Some(v) => v.clone(),
                    None => Value::Object(outputs),
                };
                (NodeStatus::Done, Ok(value))
            }
            Err(Stop::Failed(message)) => (NodeStatus::Failed, Err(message)),
            Err(Stop::Cancelled) => (NodeStatus::Cancelled, Err("cancelled".into())),
        };
        self.emit(RunEvent::NodeFinished {
            node: node.id.clone(),
            iteration,
            status,
            duration_ms: ms(started.elapsed()),
            reason: None,
            iterations: None,
            origin: self.origin(t, status),
        });
        result
    }

    async fn attempts(
        &self,
        n: usize,
        inputs: &Ports,
        ctx: &NodeContext,
        iteration: Option<u32>,
    ) -> Result<Ports, Stop> {
        let node = &self.plan.nodes[n];
        if let Some(pinned) = &node.pinned {
            return Ok(pinned.clone());
        }
        let policy = node.policy;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let work = node.executor.execute(inputs.clone(), &node.config, ctx);
            let timed = async {
                match policy.timeout {
                    Some(limit) => within(limit, &ctx.paused, work).await.unwrap_or_else(|| {
                        Err(flow_nodes::NodeError(format!(
                            "timed out after {}",
                            human(limit)
                        )))
                    }),
                    None => work.await,
                }
            };
            let message = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(Stop::Cancelled),
                result = timed => match result {
                    Ok(ports) => return Ok(ports),
                    Err(e) => e.0,
                },
            };
            let will_retry = attempt <= policy.retries;
            self.emit(RunEvent::NodeError {
                node: node.id.clone(),
                iteration,
                message: message.clone(),
                attempt,
                will_retry,
            });
            if !will_retry {
                return Err(Stop::Failed(message));
            }
            let backoff = policy
                .retry_delay
                .saturating_mul(1 << (attempt - 1).min(8))
                .min(Duration::from_secs(30));
            tokio::select! {
                _ = self.cancel.cancelled() => return Err(Stop::Cancelled),
                _ = tokio::time::sleep(backoff) => {}
            }
        }
    }

    /// Runs a loop's branch once per item, or per batch of items (up to
    /// `concurrency` at a time), reports each branch node's combined
    /// result, and returns the loop's outputs: the items and, on `done`,
    /// what the spec collects.
    #[allow(clippy::too_many_arguments)]
    async fn run_loop(
        self: &Arc<Self>,
        n: usize,
        spec: flow_nodes::MapSpec,
        mut ports: Ports,
        snapshot: &Results,
        outer_iteration: Option<u32>,
        extra: &Map<String, Value>,
        results: &mut Results,
    ) -> Result<Ports, Stop> {
        let plan = &self.plan;
        let items = match ports.get(spec.each) {
            Some(Value::Array(items)) => items.clone(),
            _ => return Err(Stop::Failed(format!("`{}` must be a list", spec.each))),
        };
        let units: Vec<Value> = if spec.batch_size > 1 {
            items
                .chunks(spec.batch_size)
                .map(|c| Value::Array(c.to_vec()))
                .collect()
        } else {
            items.clone()
        };
        let body = plan.body[n].clone().unwrap_or_default();

        let runs: Vec<Results> = futures::stream::iter(units.iter().cloned().enumerate())
            .map(|(i, item)| {
                let mut base = snapshot.clone();
                let mut outputs = ports.clone();
                outputs.insert(spec.each.into(), item.clone());
                base.insert(
                    n,
                    NodeResult {
                        status: NodeStatus::Done,
                        inputs: Ports::new(),
                        outputs,
                        error: None,
                        duration: Duration::ZERO,
                    },
                );
                let mut extra = extra.clone();
                extra.insert("item".into(), item);
                extra.insert("index".into(), json!(i));
                self.clone()
                    .run_set(body.clone(), Arc::new(base), Some(i as u32), extra)
            })
            .buffered(spec.concurrency.max(1))
            .collect()
            .await;

        // The first failure in each run of the branch: the node and error.
        let failures: Vec<Option<(usize, String)>> = runs
            .iter()
            .map(|r| {
                body.iter().find_map(|b| {
                    let res = r.get(b).filter(|r| r.status == NodeStatus::Failed)?;
                    Some((*b, res.error.clone().unwrap_or_else(|| "error".into())))
                })
            })
            .collect();
        let failed = failures.iter().flatten().count();
        // Failures the loop handles (it goes on, or sends them to its error
        // output) don't fail the branch nodes' combined result.
        let tolerated = spec.keep_going || plan.nodes[n].policy.on_error;

        // Combine each branch node's per-item results into lists.
        for &b in &body {
            let per: Vec<Option<&NodeResult>> = runs.iter().map(|r| r.get(&b)).collect();
            let statuses: Vec<NodeStatus> = per.iter().flatten().map(|r| r.status).collect();
            let item_failures = statuses
                .iter()
                .filter(|s| **s == NodeStatus::Failed)
                .count();
            let mut reason = None;
            let status = if item_failures > 0 && tolerated {
                reason = Some(format!(
                    "failed for {item_failures} of {} items",
                    statuses.len()
                ));
                NodeStatus::Done
            } else if item_failures > 0 {
                NodeStatus::Failed
            } else if statuses.contains(&NodeStatus::Cancelled) {
                NodeStatus::Cancelled
            } else if statuses.contains(&NodeStatus::Done) {
                NodeStatus::Done
            } else {
                NodeStatus::Skipped
            };
            let mut port_names: Vec<&String> = Vec::new();
            for r in per.iter().flatten() {
                for k in r.outputs.keys() {
                    if !port_names.contains(&k) {
                        port_names.push(k);
                    }
                }
            }
            let collect = |pick: &dyn Fn(&NodeResult) -> Option<&Ports>| -> Ports {
                let mut out = Ports::new();
                for port in &port_names {
                    let list = per
                        .iter()
                        .map(|r| {
                            r.and_then(pick)
                                .and_then(|p| p.get(*port))
                                .cloned()
                                .unwrap_or(Value::Null)
                        })
                        .collect();
                    out.insert((*port).clone(), Value::Array(list));
                }
                out
            };
            let outputs = collect(&|r| Some(&r.outputs));
            let duration = per.iter().flatten().map(|r| r.duration).sum();
            let id = plan.nodes[b].id.clone();
            if status == NodeStatus::Done {
                self.emit(RunEvent::NodeOutput {
                    node: id.clone(),
                    iteration: outer_iteration,
                    outputs: outputs.clone(),
                });
            }
            self.emit(RunEvent::NodeFinished {
                node: id,
                iteration: outer_iteration,
                status,
                duration_ms: ms(duration),
                reason,
                iterations: Some(units.len() as u32),
                origin: None,
            });
            let error = per.iter().flatten().find_map(|r| r.error.clone());
            results.insert(
                b,
                NodeResult {
                    status,
                    inputs: per
                        .iter()
                        .flatten()
                        .next()
                        .map(|r| r.inputs.clone())
                        .unwrap_or_default(),
                    outputs,
                    error,
                    duration,
                },
            );
        }

        if self.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        let describe = |b: usize, error: &str| format!("“{}”: {error}", plan.nodes[b].name);
        if !spec.keep_going
            && let Some((i, Some((b, error)))) =
                failures.iter().enumerate().find(|(_, f)| f.is_some())
        {
            let what = if spec.batch_size > 1 { "batch" } else { "item" };
            return Err(Stop::Failed(format!(
                "{what} {} failed at {}",
                i + 1,
                describe(*b, error)
            )));
        }
        if failed > 0 {
            self.emit(RunEvent::NodeLog {
                node: plan.nodes[n].id.clone(),
                iteration: outer_iteration,
                line: format!("{failed} of {} failed; carried on", units.len()),
            });
        }

        let leaves = plan.leaves(&body);
        let value_of = |r: &Results, leaf: usize| -> Value {
            let Some(res) = r.get(&leaf).filter(|r| r.status == NodeStatus::Done) else {
                return Value::Null;
            };
            let first = plan.nodes[leaf].first_output.as_ref();
            match first.and_then(|p| res.outputs.get(p)) {
                Some(v) => v.clone(),
                // A sink (e.g. Display): its input is the result.
                None if first.is_none() => res.inputs.get("in").cloned().unwrap_or(Value::Null),
                None => Value::Null,
            }
        };
        let results: Vec<Value> = runs
            .iter()
            .zip(&units)
            .zip(&failures)
            .map(|((r, item), failure)| match (failure, leaves.as_slice()) {
                (Some((b, error)), _) => json!({ "error": describe(*b, error), "item": item }),
                (None, []) => item.clone(),
                (None, [leaf]) => value_of(r, *leaf),
                (None, many) => Value::Object(
                    many.iter()
                        .map(|&l| (plan.nodes[l].id.clone(), value_of(r, l)))
                        .collect(),
                ),
            })
            .collect();
        let done = match spec.collect {
            flow_nodes::Collect::Results => results,
            flow_nodes::Collect::Flattened => results
                .into_iter()
                .flat_map(|v| match v {
                    Value::Array(list) => list,
                    one => vec![one],
                })
                .collect(),
            flow_nodes::Collect::Items => items,
        };
        ports.insert(spec.done.into(), Value::Array(done));
        Ok(ports)
    }
}

enum Stop {
    Failed(String),
    Cancelled,
}

fn failed(message: &str, inputs: Ports) -> NodeResult {
    NodeResult {
        status: NodeStatus::Failed,
        inputs,
        outputs: Ports::new(),
        error: Some(message.into()),
        duration: Duration::ZERO,
    }
}

/// A tool name the model APIs accept (`^[a-zA-Z0-9_-]{1,64}$`), made from
/// the node's name and unique among the agent's tools.
fn unique_tool_name(name: &str, used: &mut HashSet<String>) -> String {
    let mut base: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    while base.contains("__") {
        base = base.replace("__", "_");
    }
    let mut base = base.trim_matches('_').chars().take(56).collect::<String>();
    if base.is_empty() {
        base = "tool".into();
    }
    let mut name = base.clone();
    let mut i = 2;
    while !used.insert(name.clone()) {
        name = format!("{base}_{i}");
        i += 1;
    }
    name
}

/// What the model is told about a tool node: what it does, and the
/// settings that use its input, so it knows what to pass.
fn tool_description(node: &crate::plan::PlanNode) -> String {
    let mut text = format!("{}: {}.", node.name, node.description.trim_end_matches('.'));
    let uses: Vec<String> = node
        .config
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| {
            let v = v.as_str()?;
            v.contains("input")
                .then(|| format!("{k} = {}", v.chars().take(200).collect::<String>()))
        })
        .collect();
    if !uses.is_empty() {
        text.push_str(" Its settings read the input as `input`: ");
        text.push_str(&uses.join("; "));
    }
    text
}

/// A value on one line, cut to 160 characters.
fn brief(v: &Value) -> String {
    let s = match v {
        Value::String(s) => s.replace('\n', " "),
        other => other.to_string(),
    };
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

/// Runs `work` for up to `limit`, not counting time it spends paused on a
/// wait. `None` if it ran out of time.
async fn within<F: std::future::Future>(
    limit: Duration,
    clock: &flow_nodes::PauseClock,
    work: F,
) -> Option<F::Output> {
    let start = tokio::time::Instant::now();
    let paused_before = clock.total();
    let mut work = std::pin::pin!(work);
    loop {
        let paused = clock.total().saturating_sub(paused_before);
        let used = start.elapsed().saturating_sub(paused);
        let left = if clock.is_paused() {
            // The clock is stopped; look again in a while.
            Duration::from_secs(1)
        } else if used >= limit {
            return None;
        } else {
            limit - used
        };
        tokio::select! {
            out = &mut work => return Some(out),
            _ = tokio::time::sleep(left) => {}
        }
    }
}

fn human(d: Duration) -> String {
    if d.as_secs() >= 1 && d.subsec_millis() == 0 {
        format!("{}s", d.as_secs())
    } else {
        format!("{}ms", d.as_millis())
    }
}
