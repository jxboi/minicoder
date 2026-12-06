//! The Form trigger's fields: read from its config, checked and typed.
//! The node, the page `flow-trigger` serves at `/forms/<path>` and the
//! Preview form all go by these rules, so an answer means the same thing
//! wherever it was typed.

use async_trait::async_trait;
use serde_json::{Map, Value};

use super::out;
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// The field types a form offers.
pub const FIELD_TYPES: &[&str] = &[
    "text",
    "long_text",
    "number",
    "email",
    "select",
    "checkbox",
    "date",
];

/// One field of a form, as its node's config lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    /// The key its answer has in the run's input.
    pub name: String,
    pub label: String,
    /// One of [`FIELD_TYPES`].
    pub ty: String,
    pub required: bool,
    /// A select's choices.
    pub options: Vec<String>,
    pub placeholder: String,
    pub help: String,
    /// The test value used when the workflow is run by hand.
    pub value: Value,
}

/// `Your name` → `your_name`: a field's key when only its label is set.
pub fn name_from_label(label: &str) -> String {
    let mut name = String::new();
    for c in label.trim().chars() {
        if c.is_alphanumeric() {
            name.extend(c.to_lowercase());
        } else if !name.ends_with('_') && !name.is_empty() {
            name.push('_');
        }
    }
    name.trim_end_matches('_').to_string()
}

fn humanize(name: &str) -> String {
    let spaced = name.replace(['_', '-'], " ");
    let mut chars = spaced.trim().chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The fields in `config["fields"]`, skipping ones with neither a name nor
/// a label, and later fields that reuse a name.
pub fn fields(config: &Value) -> Vec<FormField> {
    let mut seen = std::collections::HashSet::new();
    let mut list = Vec::new();
    for f in config["fields"].as_array().into_iter().flatten() {
        let s = |k: &str| f[k].as_str().unwrap_or("").trim().to_string();
        let label = s("label");
        let name = match s("name") {
            n if n.is_empty() => name_from_label(&label),
            n => n,
        };
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        let ty = match s("type") {
            t if FIELD_TYPES.contains(&t.as_str()) => t,
            t if t == "boolean" => "checkbox".into(),
            _ => "text".into(),
        };
        let options = match &f["options"] {
            Value::Array(a) => a
                .iter()
                .filter_map(|o| o.as_str())
                .map(|o| o.trim().to_string())
                .collect(),
            Value::String(text) => text.lines().map(|o| o.trim().to_string()).collect(),
            _ => Vec::new(),
        };
        list.push(FormField {
            label: if label.is_empty() {
                humanize(&name)
            } else {
                label
            },
            name,
            ty,
            required: crate::template::truthy(&f["required"]),
            options: options.into_iter().filter(|o| !o.is_empty()).collect(),
            placeholder: s("placeholder"),
            help: s("help"),
            value: f.get("value").cloned().unwrap_or(Value::Null),
        });
    }
    list
}

fn is_date(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

fn is_email(s: &str) -> bool {
    let Some((user, domain)) = s.split_once('@') else {
        return false;
    };
    !user.is_empty()
        && !s.contains(char::is_whitespace)
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

fn number(s: &str) -> Option<Value> {
    let f = s.trim().parse::<f64>().ok().filter(|f| f.is_finite())?;
    if f.fract() == 0.0 && f.abs() < 9e15 {
        Some(Value::from(f as i64))
    } else {
        serde_json::Number::from_f64(f).map(Value::Number)
    }
}

/// One answer, typed: `Ok` with its value (null or "" when left empty), or
/// `Err` with what's wrong, in words for the person filling the form.
pub fn check(field: &FormField, raw: Option<&Value>) -> Result<Value, String> {
    if field.ty == "checkbox" {
        let on = raw.is_some_and(crate::template::truthy);
        if field.required && !on {
            return Err("Tick this to continue".into());
        }
        return Ok(Value::Bool(on));
    }
    let text = match raw {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(other) => other.to_string(),
    };
    if text.is_empty() {
        if field.required {
            return Err("Required".into());
        }
        return Ok(match field.ty.as_str() {
            "number" | "date" | "select" => Value::Null,
            _ => Value::String(String::new()),
        });
    }
    match field.ty.as_str() {
        "number" => number(&text).ok_or_else(|| "Enter a number".into()),
        "email" if !is_email(&text) => Err("Enter an email address".into()),
        "date" if !is_date(&text) => Err("Enter a date as YYYY-MM-DD".into()),
        "select" if !field.options.contains(&text) => Err("Choose one of the options".into()),
        _ => Ok(Value::String(text)),
    }
}

/// Every field's answer, typed, or each wrong field with what's wrong.
/// Keys no field names are dropped.
pub fn validate(
    fields: &[FormField],
    answers: &Map<String, Value>,
) -> Result<Map<String, Value>, Vec<(String, String)>> {
    let mut typed = Map::new();
    let mut wrong = Vec::new();
    for f in fields {
        match check(f, answers.get(&f.name)) {
            Ok(v) => {
                typed.insert(f.name.clone(), v);
            }
            Err(e) => wrong.push((f.name.clone(), e)),
        }
    }
    if wrong.is_empty() {
        Ok(typed)
    } else {
        Err(wrong)
    }
}

/// A Form run by hand: each field's test value, overridden by the run's
/// input (the Preview form), typed as a submission would be. Answers that
/// wouldn't pass a submission are kept as given, so a half-filled test
/// still runs.
pub struct Form;

#[async_trait]
impl NodeExecutor for Form {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let given = ctx.run_input.as_object();
        let mut answers = Map::new();
        for f in fields(config) {
            let raw = given
                .and_then(|g| g.get(&f.name))
                .cloned()
                .unwrap_or_else(|| f.value.clone());
            let loose = FormField {
                required: false,
                ..f.clone()
            };
            let v = check(&loose, Some(&raw)).unwrap_or(raw);
            answers.insert(f.name, v);
        }
        Ok(out("out", Value::Object(answers)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    fn sample() -> Vec<FormField> {
        fields(&json!({ "fields": [
            { "label": "Your name", "type": "text", "required": true },
            { "name": "email", "type": "email" },
            { "name": "rating", "type": "select", "options": "Great\nOkay\n\nPoor", "required": true },
            { "name": "count", "type": "number" },
            { "name": "when", "type": "date" },
            { "name": "agree", "type": "checkbox", "required": true },
            { "name": "email", "type": "text" },
            { "name": "", "label": "" },
            { "name": "old", "type": "boolean" }
        ]}))
    }

    #[test]
    fn fields_are_read_with_names_from_labels() {
        let f = sample();
        let names: Vec<_> = f.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "your_name",
                "email",
                "rating",
                "count",
                "when",
                "agree",
                "old"
            ]
        );
        assert_eq!(f[0].label, "Your name");
        assert_eq!(f[1].label, "Email");
        assert_eq!(f[2].options, ["Great", "Okay", "Poor"]);
        assert_eq!(f[6].ty, "checkbox", "Manual's boolean reads as a checkbox");
        assert_eq!(name_from_label("  Rate us (1–5)! "), "rate_us_1_5");
    }

    #[test]
    fn valid_answers_are_typed() {
        let answers = json!({
            "your_name": " Ada ", "email": "ada@example.com", "rating": "Great",
            "count": "3", "when": "2026-12-06", "agree": "on", "extra": "dropped"
        });
        let typed = validate(&sample(), answers.as_object().unwrap()).unwrap();
        assert_eq!(
            Value::Object(typed),
            json!({
                "your_name": "Ada", "email": "ada@example.com", "rating": "Great",
                "count": 3, "when": "2026-12-06", "agree": true, "old": false
            })
        );
    }

    #[test]
    fn wrong_answers_say_what_is_wrong() {
        let answers = json!({
            "email": "not an email", "rating": "Meh", "count": "lots", "when": "6/12/2026"
        });
        let wrong = validate(&sample(), answers.as_object().unwrap()).unwrap_err();
        assert_eq!(
            wrong,
            [
                ("your_name".into(), "Required".into()),
                ("email".into(), "Enter an email address".into()),
                ("rating".into(), "Choose one of the options".into()),
                ("count".into(), "Enter a number".into()),
                ("when".into(), "Enter a date as YYYY-MM-DD".into()),
                ("agree".into(), "Tick this to continue".into()),
            ]
        );
    }

    #[test]
    fn empty_optional_answers_are_null_or_blank() {
        let f = &sample();
        assert_eq!(check(&f[1], None).unwrap(), json!(""));
        assert_eq!(check(&f[3], Some(&json!(""))).unwrap(), Value::Null);
        assert_eq!(check(&f[3], Some(&json!(2.5))).unwrap(), json!(2.5));
    }

    #[tokio::test]
    async fn run_by_hand_uses_test_values_then_the_run_input() {
        let config = json!({ "fields": [
            { "name": "topic", "type": "text", "value": "rust" },
            { "name": "count", "type": "number", "value": "3", "required": true },
            { "name": "deep", "type": "checkbox", "value": "yes" },
            { "name": "email", "type": "email", "value": "draft" }
        ]});
        let ctx = NodeContext::new(
            "r",
            "n",
            json!({ "topic": "tokio" }),
            json!({}),
            CancellationToken::new(),
            Arc::new(|_| {}),
        );
        let ports = Form.execute(Ports::new(), &config, &ctx).await.unwrap();
        assert_eq!(
            ports["out"],
            json!({ "topic": "tokio", "count": 3, "deep": true, "email": "draft" })
        );
    }
}
