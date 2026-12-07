use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::NodeDescriptor;

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Node {
    pub id: String,
    pub kind: String,
    /// A user-chosen name; the UI falls back to the descriptor's label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    pub position: Position,
    #[serde(default)]
    pub config: Value,
    /// Mock outputs by port. When set, runs use these values instead of
    /// executing the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pinned: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Edge {
    pub id: String,
    pub source: String,
    pub source_port: String,
    pub target: String,
    pub target_port: String,
}

/// A titled, colored box on the canvas that groups the nodes inside it.
/// Purely visual: the engine ignores frames, and which nodes belong to one
/// is decided by position (a node fully inside moves with it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Frame {
    pub id: String,
    pub title: String,
    /// A palette name the UI knows (`gray`, `blue`, `green`, …).
    #[serde(default = "Frame::default_color")]
    pub color: String,
    /// Top-left corner, in canvas coordinates.
    pub position: Position,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    fn default_color() -> String {
        "gray".into()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    /// Canvas group boxes. Older workflows have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<Frame>>", optional)]
    pub frames: Vec<Frame>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(export)]
pub enum ValidationError {
    #[error("duplicate node id `{id}`")]
    DuplicateNode { id: String },
    #[error("edge `{edge}` references missing node `{node}`")]
    MissingNode { edge: String, node: String },
    #[error("edge `{edge}` connects node `{node}` to itself")]
    SelfLoop { edge: String, node: String },
    #[error("node `{node}` has unknown kind `{kind}`")]
    UnknownKind { node: String, kind: String },
    #[error("edge `{edge}` uses missing port `{port}` on node `{node}`")]
    MissingPort {
        edge: String,
        node: String,
        port: String,
    },
    #[error("edge `{edge}` connects incompatible port types")]
    IncompatiblePorts { edge: String },
    #[error("input `{port}` on node `{node}` takes one edge but has several")]
    InputOverfilled { node: String, port: String },
    #[error("these nodes form a cycle: {}", nodes.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "))]
    Cycle { nodes: Vec<String> },
}

impl Workflow {
    /// Structural checks that don't depend on node types. Returns every
    /// problem found rather than stopping at the first.
    pub fn validate(&self) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        let mut ids = HashSet::with_capacity(self.nodes.len());
        for node in &self.nodes {
            if !ids.insert(node.id.as_str()) {
                errors.push(ValidationError::DuplicateNode {
                    id: node.id.clone(),
                });
            }
        }
        for edge in &self.edges {
            for end in [&edge.source, &edge.target] {
                if !ids.contains(end.as_str()) {
                    errors.push(ValidationError::MissingNode {
                        edge: edge.id.clone(),
                        node: end.clone(),
                    });
                }
            }
            if edge.source == edge.target {
                errors.push(ValidationError::SelfLoop {
                    edge: edge.id.clone(),
                    node: edge.source.clone(),
                });
            }
        }
        if errors.is_empty() {
            let cyclic = self.cyclic_nodes();
            if !cyclic.is_empty() {
                errors.push(ValidationError::Cycle { nodes: cyclic });
            }
        }
        errors
    }

    /// Node ids in topological order (sources first, ties in node order),
    /// or `None` if the graph has a cycle. Assumes `validate` passed.
    pub fn topo_order(&self) -> Option<Vec<&str>> {
        let order = self.kahn();
        (order.len() == self.nodes.len()).then_some(order)
    }

    /// Nodes on or downstream of a cycle, which can never be scheduled.
    fn cyclic_nodes(&self) -> Vec<String> {
        let order = self.kahn();
        let done: HashSet<&str> = order.into_iter().collect();
        self.nodes
            .iter()
            .filter(|n| !done.contains(n.id.as_str()))
            .map(|n| n.id.clone())
            .collect()
    }

    fn kahn(&self) -> Vec<&str> {
        let mut remaining: HashMap<&str, usize> =
            self.nodes.iter().map(|n| (n.id.as_str(), 0)).collect();
        let mut out: HashMap<&str, Vec<&str>> = HashMap::new();
        for e in &self.edges {
            if let Some(d) = remaining.get_mut(e.target.as_str()) {
                *d += 1;
                out.entry(e.source.as_str()).or_default().push(&e.target);
            }
        }
        let mut ready: std::collections::VecDeque<&str> = self
            .nodes
            .iter()
            .map(|n| n.id.as_str())
            .filter(|id| remaining[id] == 0)
            .collect();
        let mut order = Vec::with_capacity(self.nodes.len());
        while let Some(id) = ready.pop_front() {
            order.push(id);
            for &next in out.get(id).map(Vec::as_slice).unwrap_or_default() {
                let d = remaining.get_mut(next).expect("edge target is a node");
                *d -= 1;
                if *d == 0 {
                    ready.push_back(next);
                }
            }
        }
        order
    }

    /// Checks that depend on node types: kinds exist, edges use real ports
    /// of compatible types, and single inputs have at most one edge.
    pub fn validate_ports<'a>(
        &self,
        describe: impl Fn(&str) -> Option<&'a NodeDescriptor>,
    ) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        let mut kinds = HashMap::with_capacity(self.nodes.len());
        for node in &self.nodes {
            match describe(&node.kind) {
                Some(d) => {
                    kinds.insert(node.id.as_str(), (d, &node.config));
                }
                None => errors.push(ValidationError::UnknownKind {
                    node: node.id.clone(),
                    kind: node.kind.clone(),
                }),
            }
        }
        let mut fed: HashMap<(&str, &str), usize> = HashMap::new();
        for edge in &self.edges {
            let (Some(src), Some(dst)) = (
                kinds.get(edge.source.as_str()),
                kinds.get(edge.target.as_str()),
            ) else {
                continue; // reported by `validate` or as an unknown kind
            };
            let out = src.0.output_for(src.1, &edge.source_port);
            let inp = dst.0.input_for(dst.1, &edge.target_port);
            if out.is_none() {
                errors.push(ValidationError::MissingPort {
                    edge: edge.id.clone(),
                    node: edge.source.clone(),
                    port: edge.source_port.clone(),
                });
            }
            if inp.is_none() {
                errors.push(ValidationError::MissingPort {
                    edge: edge.id.clone(),
                    node: edge.target.clone(),
                    port: edge.target_port.clone(),
                });
            }
            let (Some(out), Some(inp)) = (out, inp) else {
                continue;
            };
            if !inp.ty.accepts(out.ty) {
                errors.push(ValidationError::IncompatiblePorts {
                    edge: edge.id.clone(),
                });
            }
            let count = fed
                .entry((edge.target.as_str(), edge.target_port.as_str()))
                .or_default();
            *count += 1;
            if *count == 2 && !inp.multiple {
                errors.push(ValidationError::InputOverfilled {
                    node: edge.target.clone(),
                    port: edge.target_port.clone(),
                });
            }
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str) -> Node {
        Node {
            id: id.into(),
            kind: "logic.if".into(),
            label: None,
            position: Position::default(),
            config: Value::Null,
            pinned: None,
        }
    }

    fn edge(id: &str, source: &str, target: &str) -> Edge {
        Edge {
            id: id.into(),
            source: source.into(),
            source_port: "out".into(),
            target: target.into(),
            target_port: "in".into(),
        }
    }

    fn descriptors() -> Vec<NodeDescriptor> {
        use crate::{NodeCategory, PortSpec, PortType};
        let d = |kind: &str, inputs, outputs| NodeDescriptor {
            kind: kind.into(),
            label: kind.into(),
            category: NodeCategory::Data,
            description: String::new(),
            icon: "box".into(),
            inputs,
            outputs,
            outputs_from: None,
            inputs_from: None,
            config_schema: json!({ "type": "object", "properties": {} }),
        };
        vec![
            d(
                "text.src",
                vec![],
                vec![PortSpec::new("out", "Out", PortType::Text)],
            ),
            d(
                "num.sink",
                vec![PortSpec::new("in", "In", PortType::Number)],
                vec![],
            ),
            d(
                "text.sink",
                vec![PortSpec::new("in", "In", PortType::Text)],
                vec![],
            ),
            d(
                "merge",
                vec![PortSpec::new("in", "In", PortType::Any).multiple()],
                vec![],
            ),
        ]
    }

    fn typed(id: &str, kind: &str) -> Node {
        Node {
            kind: kind.into(),
            ..node(id)
        }
    }

    fn port_errors(wf: &Workflow) -> Vec<ValidationError> {
        let ds = descriptors();
        wf.validate_ports(|k| ds.iter().find(|d| d.kind == k))
    }

    #[test]
    fn compatible_ports_validate() {
        let wf = Workflow {
            nodes: vec![
                typed("a", "text.src"),
                typed("b", "text.src"),
                typed("t", "text.sink"),
                typed("m", "merge"),
            ],
            edges: vec![
                edge("e1", "a", "t"),
                edge("e2", "a", "m"),
                edge("e3", "b", "m"),
            ],
            ..Default::default()
        };
        assert_eq!(port_errors(&wf), vec![]);
    }

    #[test]
    fn reports_port_errors() {
        let mut bad_port = edge("e3", "a", "t");
        bad_port.source_port = "nope".into();
        let wf = Workflow {
            nodes: vec![
                typed("a", "text.src"),
                typed("b", "text.src"),
                typed("n", "num.sink"),
                typed("t", "text.sink"),
                typed("x", "ghost.kind"),
            ],
            edges: vec![
                edge("e1", "a", "n"),
                edge("e2", "a", "t"),
                bad_port,
                edge("e4", "b", "t"),
                edge("e5", "a", "x"),
            ],
            ..Default::default()
        };
        assert_eq!(
            port_errors(&wf),
            vec![
                ValidationError::UnknownKind {
                    node: "x".into(),
                    kind: "ghost.kind".into()
                },
                ValidationError::IncompatiblePorts { edge: "e1".into() },
                ValidationError::MissingPort {
                    edge: "e3".into(),
                    node: "a".into(),
                    port: "nope".into()
                },
                ValidationError::InputOverfilled {
                    node: "t".into(),
                    port: "in".into()
                },
            ]
        );
    }

    #[test]
    fn label_is_optional_on_the_wire() {
        let value = serde_json::to_value(node("a")).unwrap();
        assert!(value.get("label").is_none());
        let named: Node = serde_json::from_value(json!({
            "id": "a", "kind": "k", "label": "Mine", "position": { "x": 1, "y": 2 }
        }))
        .unwrap();
        assert_eq!(named.label.as_deref(), Some("Mine"));
        assert_eq!(named.config, Value::Null);
    }

    #[test]
    fn serializes_camel_case_and_round_trips() {
        let wf = Workflow {
            id: "wf".into(),
            name: "Test".into(),
            nodes: vec![node("a"), node("b")],
            edges: vec![edge("e", "a", "b")],
            frames: vec![],
        };
        let value = serde_json::to_value(&wf).unwrap();
        assert_eq!(value["edges"][0]["sourcePort"], json!("out"));
        let back: Workflow = serde_json::from_value(value).unwrap();
        assert_eq!(back, wf);
    }

    #[test]
    fn frames_are_optional_and_round_trip() {
        // A workflow saved before frames existed still loads.
        let old: Workflow = serde_json::from_value(json!({
            "id": "wf", "name": "Old", "nodes": [], "edges": []
        }))
        .unwrap();
        assert!(old.frames.is_empty());
        assert!(serde_json::to_value(&old).unwrap().get("frames").is_none());

        let wf = Workflow {
            frames: vec![Frame {
                id: "f".into(),
                title: "Ingest".into(),
                color: "blue".into(),
                position: Position { x: -20.0, y: 40.0 },
                width: 480.0,
                height: 260.0,
            }],
            ..old
        };
        let value = serde_json::to_value(&wf).unwrap();
        assert_eq!(value["frames"][0]["color"], json!("blue"));
        assert_eq!(serde_json::from_value::<Workflow>(value).unwrap(), wf);
        let no_color: Frame = serde_json::from_value(json!({
            "id": "f", "title": "", "position": { "x": 0, "y": 0 }, "width": 1, "height": 1
        }))
        .unwrap();
        assert_eq!(no_color.color, "gray");
    }

    #[test]
    fn detects_cycles_and_orders_dags() {
        let mut wf = Workflow {
            nodes: vec![node("a"), node("b"), node("c"), node("d")],
            edges: vec![edge("e1", "c", "b"), edge("e2", "a", "c")],
            ..Default::default()
        };
        assert_eq!(wf.topo_order().unwrap(), vec!["a", "d", "c", "b"]);
        wf.edges.push(edge("e3", "b", "c"));
        assert_eq!(wf.topo_order(), None);
        assert_eq!(
            wf.validate(),
            vec![ValidationError::Cycle {
                nodes: vec!["b".into(), "c".into()]
            }]
        );
    }

    #[test]
    fn valid_workflow_has_no_errors() {
        let wf = Workflow {
            nodes: vec![node("a"), node("b")],
            edges: vec![edge("e", "a", "b")],
            ..Default::default()
        };
        assert!(wf.validate().is_empty());
    }

    #[test]
    fn reports_every_structural_error() {
        let wf = Workflow {
            nodes: vec![node("a"), node("a")],
            edges: vec![edge("e1", "a", "ghost"), edge("e2", "a", "a")],
            ..Default::default()
        };
        assert_eq!(
            wf.validate(),
            vec![
                ValidationError::DuplicateNode { id: "a".into() },
                ValidationError::MissingNode {
                    edge: "e1".into(),
                    node: "ghost".into()
                },
                ValidationError::SelfLoop {
                    edge: "e2".into(),
                    node: "a".into()
                },
            ]
        );
    }
}
