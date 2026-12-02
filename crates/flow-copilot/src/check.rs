//! Checks a workflow against the node catalog: structure, ports, and each
//! node's config against its JSON Schema. In repair mode, small unambiguous
//! mistakes are fixed in place (and noted); anything else becomes an issue
//! that the model is asked to correct.

use std::collections::{HashMap, HashSet};

pub(crate) use flow_core::check::{Report, check_config};
use flow_core::{NodeDescriptor, Workflow};

/// The catalog, indexed by kind.
pub(crate) struct Catalog {
    pub list: Vec<NodeDescriptor>,
    by_kind: HashMap<String, usize>,
}

impl Catalog {
    pub fn new(list: Vec<NodeDescriptor>) -> Self {
        let by_kind = list
            .iter()
            .enumerate()
            .map(|(i, d)| (d.kind.clone(), i))
            .collect();
        Self { list, by_kind }
    }

    pub fn get(&self, kind: &str) -> Option<&NodeDescriptor> {
        self.by_kind.get(kind).map(|&i| &self.list[i])
    }
}

/// Template expressions read `nodes.<id>`, so ids must be identifiers.
pub(crate) fn clean_id(raw: &str) -> String {
    let mut id: String = raw
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if id.is_empty() || id.starts_with(|c: char| c.is_ascii_digit()) {
        id.insert(0, 'n');
    }
    id
}

/// Fixes edges whose port doesn't exist when the node has exactly one port
/// on that side (models often write `out`/`in` for every port).
fn repair_ports(wf: &mut Workflow, catalog: &Catalog, report: &mut Report) {
    let kinds: HashMap<String, (String, serde_json::Value)> = wf
        .nodes
        .iter()
        .map(|n| (n.id.clone(), (n.kind.clone(), n.config.clone())))
        .collect();
    for e in &mut wf.edges {
        let src = kinds
            .get(&e.source)
            .and_then(|(k, config)| Some((catalog.get(k)?, config)));
        let dst = kinds.get(&e.target).and_then(|(k, _)| catalog.get(k));
        if let Some((d, config)) = src {
            let outputs = d.outputs_for(config);
            if d.output_for(config, &e.source_port).is_none() && outputs.len() == 1 {
                report.notes.push(format!(
                    "edge `{}`: used `{}`'s only output port `{}`",
                    e.id, e.source, outputs[0].id
                ));
                e.source_port = outputs[0].id.clone();
            }
        }
        if let Some(d) = dst {
            if d.input(&e.target_port).is_none() && d.inputs.len() == 1 {
                report.notes.push(format!(
                    "edge `{}`: used `{}`'s only input port `{}`",
                    e.id, e.target, d.inputs[0].id
                ));
                e.target_port = d.inputs[0].id.clone();
            }
        }
    }
    // The same connection twice is a no-op; keep the first.
    let mut seen = HashSet::new();
    wf.edges.retain(|e| {
        seen.insert((
            e.source.clone(),
            e.source_port.clone(),
            e.target.clone(),
            e.target_port.clone(),
        ))
    });
}

/// Everything wrong with `wf`. With `repair`, ports and the configs of
/// `touched` nodes (all nodes when `None`) are fixed first where possible.
pub(crate) fn check_workflow(
    wf: &mut Workflow,
    catalog: &Catalog,
    repair: bool,
    touched: Option<&HashSet<String>>,
) -> Report {
    // Configs first: which output ports a node has can depend on them
    // (Switch cases, the error output).
    let mut configs = Report::default();
    for node in &mut wf.nodes {
        if touched.is_some_and(|t| !t.contains(&node.id)) {
            continue;
        }
        if let Some(d) = catalog.get(&node.kind) {
            let who = format!("node `{}`", node.id);
            configs.merge(check_config(d, &mut node.config, &who, repair));
        }
    }
    let mut report = Report::default();
    if repair {
        repair_ports(wf, catalog, &mut report);
    }
    report.issues.extend(
        wf.validate()
            .into_iter()
            .chain(wf.validate_ports(|k| catalog.get(k)))
            .map(|e| e.to_string()),
    );
    report.merge(configs);
    report
}
