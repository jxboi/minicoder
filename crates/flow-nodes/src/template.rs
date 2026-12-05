//! minijinja templating shared by every node that takes a template field.
//!
//! The scope holds `input` (the node's main input), `nodes.<id>.output.<port>`
//! for every node that has finished, and `item` / `index` inside a loop.

use std::sync::OnceLock;

use minijinja::value::Serde;
use minijinja::{Environment, UndefinedBehavior, Value as Jinja};
use serde_json::Value;

use crate::NodeError;

fn env() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut env = Environment::new();
        // Printing a missing value is an error (a typo in a node id should
        // fail loudly), but `{% if x is defined %}` still works.
        env.set_undefined_behavior(UndefinedBehavior::SemiStrict);
        env
    })
}

fn error(e: minijinja::Error) -> NodeError {
    let mut message = e.to_string();
    // minijinja appends the template name; ours is always `<string>`.
    if let Some(cut) = message.find(" (in <string>") {
        message.truncate(cut);
    }
    NodeError(format!("template: {message}"))
}

/// The expression inside `{{ ... }}` when that is the whole template.
fn single_expression(template: &str) -> Option<&str> {
    let inner = template
        .trim()
        .strip_prefix("{{")?
        .strip_suffix("}}")?
        .trim_matches('-');
    (!inner.contains("{{") && !inner.contains("}}") && !inner.contains("{%")).then_some(inner)
}

/// Renders a template to text.
pub fn render(template: &str, scope: &Value) -> Result<String, NodeError> {
    render_value(template, Jinja::from(Serde(scope)))
}

/// Renders a template against a scope that is already a template value.
pub(crate) fn render_value(template: &str, scope: Jinja) -> Result<String, NodeError> {
    env().render_str(template, scope).map_err(error)
}

/// Evaluates a template to a value. A template that is a single
/// `{{ expression }}` keeps the expression's type (a number stays a number,
/// an object an object); anything else renders to a string.
pub fn eval(template: &str, scope: &Value) -> Result<Value, NodeError> {
    let Some(expr) = single_expression(template) else {
        return render(template, scope).map(Value::String);
    };
    let compiled = env().compile_expression(expr).map_err(error)?;
    let value = compiled.eval(Jinja::from(Serde(scope))).map_err(error)?;
    if value.is_undefined() {
        return Err(NodeError(format!(
            "template: `{}` is undefined",
            expr.trim()
        )));
    }
    serde_json::to_value(&value).map_err(|e| NodeError(format!("template: {e}")))
}

/// Template truthiness: false, null, 0, empty strings and collections, and
/// the strings "false", "no", "off" and "0" are false.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "" | "false" | "no" | "off" | "0" | "none" | "null"
        ),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scope() -> Value {
        json!({
            "input": { "name": "Ada", "tags": ["x", "y"] },
            "nodes": { "fetch_1": { "output": { "out": { "status": 200, "body": { "items": [1, 2, 3] } } } } }
        })
    }

    #[test]
    fn single_expressions_keep_their_type() {
        let s = scope();
        assert_eq!(
            eval("{{ nodes.fetch_1.output.out.status }}", &s).unwrap(),
            json!(200)
        );
        assert_eq!(
            eval(" {{ nodes.fetch_1.output.out.body.items }} ", &s).unwrap(),
            json!([1, 2, 3])
        );
        assert_eq!(eval("{{ input.tags | length }}", &s).unwrap(), json!(2));
        assert_eq!(eval("{{ input }}", &s).unwrap(), s["input"]);
    }

    #[test]
    fn mixed_templates_render_text() {
        let s = scope();
        assert_eq!(
            eval(
                "Hi {{ input.name }}, got {{ nodes.fetch_1.output.out.status }}",
                &s
            )
            .unwrap(),
            json!("Hi Ada, got 200")
        );
        assert_eq!(
            render("{% for t in input.tags %}{{ t }};{% endfor %}", &s).unwrap(),
            "x;y;"
        );
        assert_eq!(
            render("{{ input | tojson }}", &s).unwrap(),
            r#"{"name": "Ada", "tags": ["x", "y"]}"#
        );
    }

    #[test]
    fn missing_references_fail_loudly() {
        let s = scope();
        let err = eval("{{ nodes.nope.output.out }}", &s).unwrap_err();
        assert!(err.0.contains("undefined"), "{err}");
        let err = eval("{{ missing }}", &s).unwrap_err();
        assert!(err.0.contains("undefined"), "{err}");
        assert!(render("x {{ input.nope }}", &s).is_err());
        assert_eq!(
            render("{% if input.nope is defined %}y{% else %}n{% endif %}", &s).unwrap(),
            "n"
        );
    }

    #[test]
    fn truthiness() {
        for v in [
            json!(null),
            json!(false),
            json!(0),
            json!(""),
            json!("false"),
            json!(" No "),
            json!([]),
            json!({}),
        ] {
            assert!(!truthy(&v), "{v}");
        }
        for v in [
            json!(true),
            json!(1),
            json!("yes"),
            json!("true"),
            json!([0]),
            json!({ "a": 1 }),
        ] {
            assert!(truthy(&v), "{v}");
        }
    }
}
