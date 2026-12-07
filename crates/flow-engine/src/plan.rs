//! Turns a workflow into something the scheduler can run: indexed nodes,
//! incoming edges per node, executors, and the branch each loop repeats.
//! Everything that would make a run impossible is reported here, before
//! anything starts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use flow_core::Workflow;
use flow_nodes::{Join, MapSpec, NodeExecutor, Ports, Registry, RunPolicy};
use serde_json::Value;

pub(crate) struct PlanNode {
    pub id: String,
    pub kind: String,
    /// The user's label, else the node type's.
    pub name: String,
    pub config: Value,
    pub executor: Arc<dyn NodeExecutor>,
    pub policy: RunPolicy,
    pub join: Join,
    pub map: Option<MapSpec>,
    /// Input ports that collect several edges into a list.
    pub multiple: HashSet<String>,
    /// The first declared output port, if any.
    pub first_output: Option<String>,
    /// For a trigger with several outputs (**Mini app submitted**: one per
    /// field, then the record's): every output port. A run it starts gets
    /// its input spread over them by key, not all on the first.
    pub trigger_ports: Vec<String>,
    /// What the node type does (an agent shows it to the model).
    pub description: String,
    /// For agents: the port whose targets are its tools.
    pub tools_port: Option<&'static str>,
    /// Mock outputs used instead of executing the node.
    pub pinned: Option<Ports>,
}

#[derive(Clone)]
pub(crate) struct Incoming {
    pub source: usize,
    pub source_port: String,
    pub target_port: String,
}

pub(crate) struct Plan {
    pub nodes: Vec<PlanNode>,
    /// Per node, its incoming edges in workflow order.
    pub incoming: Vec<Vec<Incoming>>,
    pub outgoing: Vec<Vec<usize>>,
    /// Position of each node in a topological order (for stable scheduling).
    pub rank: Vec<usize>,
    /// For loop nodes: every node downstream of the `each` port.
    pub body: Vec<Option<Vec<usize>>>,
    /// For agents: the nodes wired to their tools port. Tool nodes aren't
    /// scheduled; they run when their agent calls them.
    pub tools: Vec<Vec<usize>>,
    pub is_tool: Vec<bool>,
}

/// Why a workflow can't run. Each message names nodes by their label.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", .0.join("; "))]
pub struct Invalid(pub Vec<String>);

impl Plan {
    pub fn build(wf: &Workflow, registry: &Registry) -> Result<Plan, Invalid> {
        let describe = |k: &str| registry.describe(k);
        let name_of = |id: &str| flow_core::check::name_of(wf, describe, id);
        let humanize = |message: String| flow_core::check::humanize(wf, describe, &message);
        // The same checks the editor and the copilot show, worded with
        // node names instead of ids.
        let mut errors: Vec<String> = flow_core::check::problems(wf, describe)
            .into_iter()
            .map(humanize)
            .collect();
        if wf.nodes.is_empty() {
            errors.push("add a node first".into());
        }
        let mut nodes = Vec::with_capacity(wf.nodes.len());
        for n in &wf.nodes {
            let Some(descriptor) = registry.describe(&n.kind) else {
                continue; // reported by validate_ports
            };
            let Some(executor) = registry.executor(&n.kind) else {
                errors.push(format!(
                    "“{}” can't run yet: {} nodes arrive in a later version",
                    name_of(&n.id),
                    descriptor.label
                ));
                continue;
            };
            let config = n.config.clone();
            // The error output is the same for every node, whatever its
            // executor says about timeouts and retries.
            let policy = RunPolicy {
                on_error: descriptor
                    .output_for(&config, flow_core::ERROR_PORT)
                    .is_some(),
                ..executor.policy(&config)
            };
            nodes.push(PlanNode {
                id: n.id.clone(),
                kind: n.kind.clone(),
                name: name_of(&n.id),
                policy,
                join: executor.join(&config),
                map: executor.map(&config),
                multiple: descriptor
                    .inputs
                    .iter()
                    .filter(|p| p.multiple)
                    .map(|p| p.id.clone())
                    .collect(),
                first_output: descriptor.outputs.first().map(|p| p.id.clone()),
                trigger_ports: match descriptor.outputs_for(&config) {
                    ports if crate::is_trigger(&n.kind) && ports.len() > 1 => {
                        ports.into_iter().map(|p| p.id).collect()
                    }
                    _ => Vec::new(),
                },
                description: descriptor.description.clone(),
                tools_port: executor.tools_port(),
                pinned: n.pinned.clone(),
                executor,
                config,
            });
        }
        if !errors.is_empty() {
            return Err(Invalid(errors));
        }

        let index: HashMap<&str, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let mut incoming = vec![Vec::new(); nodes.len()];
        let mut outgoing = vec![Vec::new(); nodes.len()];
        let mut tools = vec![Vec::new(); nodes.len()];
        let mut is_tool = vec![false; nodes.len()];
        for e in &wf.edges {
            let (s, t) = (index[e.source.as_str()], index[e.target.as_str()]);
            if nodes[s].tools_port == Some(e.source_port.as_str()) {
                tools[s].push(t);
                is_tool[t] = true;
            }
        }
        let mut errors = Vec::new();
        for e in &wf.edges {
            let (s, t) = (index[e.source.as_str()], index[e.target.as_str()]);
            if is_tool[t] && nodes[s].tools_port != Some(e.source_port.as_str()) {
                errors.push(format!(
                    "`{}` is an agent's tool, so the agent gives it its input; disconnect it from `{}`",
                    nodes[t].id, nodes[s].id
                ));
                continue;
            }
            if is_tool[s] {
                errors.push(format!(
                    "`{}` is an agent's tool, and its result goes back to the agent; remove its outgoing connections",
                    nodes[s].id
                ));
                continue;
            }
            if is_tool[t] {
                continue;
            }
            incoming[t].push(Incoming {
                source: s,
                source_port: e.source_port.clone(),
                target_port: e.target_port.clone(),
            });
            outgoing[s].push(t);
        }
        let mut rank = vec![0; nodes.len()];
        let order = wf.topo_order().expect("validate rejects cycles");
        for (r, id) in order.into_iter().enumerate() {
            rank[index[id]] = r;
        }

        for (i, n) in nodes.iter().enumerate() {
            if n.kind == "ai.agent"
                && n.pinned.is_none()
                && !is_tool[i]
                && !incoming[i].iter().any(|edge| edge.target_port == "in")
            {
                errors.push(format!("Connect an input to the Task port on `{}`", n.id));
            }
            if is_tool[i] && tools.iter().filter(|t| t.contains(&i)).count() > 1 {
                errors.push(format!("`{}` is a tool of more than one agent", n.id));
            }
            if is_tool[i] && (n.tools_port.is_some() || n.map.is_some()) {
                errors.push(format!(
                    "`{}` can't be a tool: agents and loops can't be called as tools",
                    n.id
                ));
            }
        }
        if !errors.is_empty() {
            errors.sort();
            errors.dedup();
            return Err(Invalid(errors.into_iter().map(humanize).collect()));
        }

        let mut plan = Plan {
            nodes,
            incoming,
            outgoing,
            rank,
            body: Vec::new(),
            tools,
            is_tool,
        };
        plan.body = (0..plan.nodes.len())
            .map(|i| plan.nodes[i].map.map(|m| plan.downstream_of(i, m.each)))
            .collect();
        plan.check_loops()
            .map_err(|e| Invalid(e.into_iter().map(humanize).collect()))?;
        Ok(plan)
    }

    /// Every node reachable from `node`'s `port`.
    fn downstream_of(&self, node: usize, port: &str) -> Vec<usize> {
        let mut seen = HashSet::new();
        let mut queue: VecDeque<usize> = (0..self.nodes.len())
            .filter(|&t| {
                self.incoming[t]
                    .iter()
                    .any(|e| e.source == node && e.source_port == port)
            })
            .collect();
        while let Some(n) = queue.pop_front() {
            if seen.insert(n) {
                queue.extend(self.outgoing[n].iter().copied());
            }
        }
        let mut out: Vec<usize> = seen.into_iter().collect();
        out.sort_by_key(|&n| self.rank[n]);
        out
    }

    /// A loop's branch must end before its `done` output is used, and two
    /// loops' branches may only overlap by nesting.
    fn check_loops(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        let loops: Vec<usize> = (0..self.nodes.len())
            .filter(|&i| self.body[i].is_some())
            .collect();
        for &l in &loops {
            let body: HashSet<usize> = self.body[l].iter().flatten().copied().collect();
            let done = self.nodes[l].map.expect("loop").done;
            for after in self.downstream_of(l, done) {
                if body.contains(&after) {
                    errors.push(format!(
                        "`{}` runs for each item of `{}` and also after it is done; connect it to one of the two",
                        self.nodes[after].id, self.nodes[l].id
                    ));
                }
            }
            for &other in &loops {
                if other <= l {
                    continue;
                }
                let theirs: HashSet<usize> = self.body[other].iter().flatten().copied().collect();
                let nested = body.contains(&other) || theirs.contains(&l);
                if !nested && body.intersection(&theirs).next().is_some() {
                    errors.push(format!(
                        "`{}` and `{}` repeat overlapping branches; nest one loop inside the other",
                        self.nodes[l].id, self.nodes[other].id
                    ));
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Nodes of `set` that aren't inside the branch of a loop in `set`.
    pub fn direct(&self, set: &[usize]) -> Vec<usize> {
        let nested: HashSet<usize> = set
            .iter()
            .filter_map(|&n| self.body[n].as_ref())
            .flatten()
            .copied()
            .collect();
        let mut direct: Vec<usize> = set
            .iter()
            .copied()
            .filter(|n| !nested.contains(n) && !self.is_tool[*n])
            .collect();
        direct.sort_by_key(|&n| self.rank[n]);
        direct
    }

    /// What `node` waits for: its sources, and for a loop also whatever
    /// feeds its branch from outside.
    pub fn deps(&self, node: usize) -> Vec<usize> {
        let mut deps: Vec<usize> = self.incoming[node].iter().map(|e| e.source).collect();
        if let Some(body) = &self.body[node] {
            let inside: HashSet<usize> = body.iter().copied().collect();
            for &b in body {
                for e in &self.incoming[b] {
                    if e.source != node && !inside.contains(&e.source) {
                        deps.push(e.source);
                    }
                }
            }
        }
        deps.sort_unstable();
        deps.dedup();
        deps
    }

    /// What a re-run from `start` executes: `start`, everything downstream
    /// of it, and any loop whose branch that touches (a branch node only
    /// runs inside its loop). Starting inside a loop's branch or at an
    /// agent's tool isn't possible: neither runs on its own.
    pub fn rerun_set(&self, start: usize) -> Result<Vec<usize>, String> {
        let name = &self.nodes[start].name;
        if self.is_tool[start] {
            return Err(format!(
                "“{name}” is an agent's tool; re-run from the agent instead"
            ));
        }
        if let Some(l) = (0..self.nodes.len()).find(|&l| {
            self.body[l]
                .as_ref()
                .is_some_and(|body| body.contains(&start))
        }) {
            return Err(format!(
                "“{name}” runs once per item of “{}”; re-run from the loop instead",
                self.nodes[l].name
            ));
        }
        let mut set = HashSet::new();
        let mut queue = VecDeque::from([start]);
        while let Some(n) = queue.pop_front() {
            if !set.insert(n) {
                continue;
            }
            queue.extend(self.outgoing[n].iter().copied());
            for (l, body) in self.body.iter().enumerate() {
                if body.as_ref().is_some_and(|b| b.contains(&n)) {
                    queue.push_back(l);
                }
            }
        }
        let mut out: Vec<usize> = set.into_iter().collect();
        out.sort_by_key(|&n| self.rank[n]);
        Ok(out)
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    /// Branch nodes with no outgoing edges: their values are a loop's
    /// per-item result.
    pub fn leaves(&self, body: &[usize]) -> Vec<usize> {
        body.iter()
            .copied()
            .filter(|&n| self.outgoing[n].is_empty())
            .collect()
    }
}
