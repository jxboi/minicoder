//! A plugin whose descriptor the host must reject: its node's config
//! schema isn't an object schema, and a field has no default.

wit_bindgen::generate!({ path: "../../../wit", world: "node-plugin" });

use minicoder::plugin::types::{Category, Node};

struct Bad;

impl Guest for Bad {
    fn describe() -> Descriptor {
        Descriptor {
            id: "bad-descriptor".into(),
            name: "Bad descriptor".into(),
            version: "0.0.1".into(),
            description: "Test fixture.".into(),
            nodes: vec![Node {
                kind: "broken".into(),
                label: "Broken".into(),
                description: String::new(),
                icon: String::new(),
                category: Category::Data,
                inputs: vec![],
                outputs: vec![],
                config_schema: r#"{"type":"array","properties":{"x":{"type":"string"}}}"#.into(),
            }],
        }
    }

    fn execute(_: String, _: String, _: Vec<PortValue>) -> Result<Vec<PortValue>, String> {
        Err("never runs".into())
    }
}

export!(Bad);
