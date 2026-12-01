use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub kind: String,
    pub position: Position,
    #[serde(default)]
    pub config: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub id: String,
    pub source: String,
    pub source_port: String,
    pub target: String,
    pub target_port: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ValidationError {
    #[error("duplicate node id `{id}`")]
    DuplicateNode { id: String },
    #[error("edge `{edge}` references missing node `{node}`")]
    MissingNode { edge: String, node: String },
    #[error("edge `{edge}` connects node `{node}` to itself")]
    SelfLoop { edge: String, node: String },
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
            position: Position::default(),
            config: Value::Null,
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

    #[test]
    fn serializes_camel_case_and_round_trips() {
        let wf = Workflow {
            id: "wf".into(),
            name: "Test".into(),
            nodes: vec![node("a"), node("b")],
            edges: vec![edge("e", "a", "b")],
        };
        let value = serde_json::to_value(&wf).unwrap();
        assert_eq!(value["edges"][0]["sourcePort"], json!("out"));
        let back: Workflow = serde_json::from_value(value).unwrap();
        assert_eq!(back, wf);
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
