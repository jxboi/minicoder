//! The Form trigger's fields: read from its config, checked and typed.
//! The node, the page `flow-trigger` serves at `/forms/<path>` and the
//! Preview form all go by these rules, so an answer means the same thing
//! wherever it was typed.

use async_trait::async_trait;
use flow_core::form::field_key;
pub use flow_core::form::{RESERVED_PREFIX, name_from_label};
use serde_json::{Map, Value};

use super::out;
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// The field types a form offers.
pub const FIELD_TYPES: &[&str] = &[
    "text",
    "long_text",
    "number",
    "email",
    "phone",
    "select",
    "checkbox",
    "date",
    "multiple",
    "rating",
    "url",
    "hidden",
];

/// The highest rating a rating field takes (the lowest is 1).
pub const RATING_MAX: i64 = 5;

/// One field of a form, as its node's config lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    /// The key its answer has in the run's input.
    pub name: String,
    pub label: String,
    /// One of [`FIELD_TYPES`].
    pub ty: String,
    pub required: bool,
    pub nonnegative_integer: bool,
    /// A select's or a multiple choice's choices.
    pub options: Vec<String>,
    /// What a page shows for each of `options` (`optionLabels`), when it
    /// isn't the choice itself: a mini app's Event field lists "Gala
    /// Night · Sat 12 Jan · 4 seats left" for the choice "Gala Night".
    pub option_labels: Vec<String>,
    pub placeholder: String,
    pub help: String,
    /// The test value used when the workflow is run by hand.
    pub value: Value,
}

/// The config schema of a field list (the `form_fields` editor), starting
/// with `default`. The Form trigger and Wait for answers share it.
pub fn fields_schema(default: Value) -> Value {
    serde_json::json!({
        "type": "array",
        "title": "Fields",
        "x-widget": "form_fields",
        "items": {
            "type": "object",
            "properties": {
                "label": { "type": "string", "title": "Label" },
                "name": { "type": "string", "title": "Key" },
                "type": { "type": "string", "title": "Type", "enum": FIELD_TYPES, "default": "text" },
                "required": { "type": "boolean", "title": "Required", "default": false },
                "options": { "type": "string", "title": "Options" },
                "placeholder": { "type": "string", "title": "Placeholder" },
                "help": { "type": "string", "title": "Help text" },
                "value": { "type": "string", "title": "Test value" }
            }
        },
        "default": default
    })
}

/// What's wrong with each field, as one line: `Email: Required; …`.
pub fn describe(fields: &[FormField], wrong: &[(String, String)]) -> String {
    wrong
        .iter()
        .map(|(name, e)| {
            let label = fields
                .iter()
                .find(|f| &f.name == name)
                .map_or(name.as_str(), |f| f.label.as_str());
            format!("{label}: {e}")
        })
        .collect::<Vec<_>>()
        .join("; ")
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
        let Some(name) = field_key(f) else { continue };
        if !seen.insert(name.clone()) {
            continue;
        }
        let ty = match s("type") {
            t if FIELD_TYPES.contains(&t.as_str()) => t,
            t if t == "boolean" => "checkbox".into(),
            _ => "text".into(),
        };
        let required = ty != "hidden" && crate::template::truthy(&f["required"]);
        let options = match &f["options"] {
            Value::Array(a) => a
                .iter()
                .filter_map(|o| o.as_str())
                .map(|o| o.trim().to_string())
                .collect(),
            Value::String(text) => text.lines().map(|o| o.trim().to_string()).collect(),
            _ => Vec::new(),
        };
        let labels = f["optionLabels"].as_array();
        let (options, option_labels): (Vec<String>, Vec<String>) = options
            .into_iter()
            .enumerate()
            .map(|(i, o)| {
                let shown = labels
                    .and_then(|l| l.get(i))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .unwrap_or(&o)
                    .to_string();
                (o, shown)
            })
            .filter(|(o, _)| !o.is_empty())
            .unzip();
        let option_labels = if labels.is_some() {
            option_labels
        } else {
            Vec::new()
        };
        list.push(FormField {
            option_labels,
            label: if label.is_empty() {
                humanize(&name)
            } else {
                label
            },
            name,
            ty,
            // No one can fill in a hidden field, so it can't be required.
            required,
            nonnegative_integer: f["nonnegativeInteger"].as_bool().unwrap_or(false),
            options,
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

/// A phone number: digits with the spaces, dots, dashes and brackets
/// people type, an optional leading `+`, and 7 to 15 digits (the most a
/// number has, with its country code).
fn is_phone(s: &str) -> bool {
    let rest = s.strip_prefix('+').unwrap_or(s);
    let digits = rest.chars().filter(char::is_ascii_digit).count();
    rest.chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '.' | '(' | ')'))
        && (7..=15).contains(&digits)
}

/// An `http://` or `https://` address with a host and no spaces.
fn is_url(s: &str) -> bool {
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !s.contains(char::is_whitespace)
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
    if field.ty == "multiple" {
        let picked: Vec<String> = match raw {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a.iter().map(as_text).collect(),
            // A test value lists one choice per line.
            Some(other) => as_text(other).lines().map(str::to_string).collect(),
        };
        let mut chosen = Vec::new();
        for p in picked.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
            if !field.options.iter().any(|o| o == p) {
                return Err("Choose from the options".into());
            }
            if !chosen.iter().any(|c: &Value| c == p) {
                chosen.push(Value::String(p.to_string()));
            }
        }
        if field.required && chosen.is_empty() {
            return Err("Choose at least one".into());
        }
        return Ok(Value::Array(chosen));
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
            "number" | "date" | "select" | "rating" => Value::Null,
            _ => Value::String(String::new()),
        });
    }
    match field.ty.as_str() {
        "number" if field.nonnegative_integer => {
            match number(&text).and_then(|value| value.as_f64()) {
                Some(n) if (0.0..9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0 => {
                    Ok(Value::from(n as i64))
                }
                _ => Err("Enter a whole number of zero or more".into()),
            }
        }
        "number" => number(&text).ok_or_else(|| "Enter a number".into()),
        "email" if !is_email(&text) => Err("Enter an email address".into()),
        "phone" if !is_phone(&text) => Err("Enter a phone number".into()),
        "date" if !is_date(&text) => Err("Enter a date as YYYY-MM-DD".into()),
        "select" if !field.options.contains(&text) => Err("Choose one of the options".into()),
        "rating" => match text.parse::<i64>() {
            Ok(n) if (1..=RATING_MAX).contains(&n) => Ok(Value::from(n)),
            _ => Err(format!("Choose a rating from 1 to {RATING_MAX}")),
        },
        "url" if !is_url(&text) => {
            Err("Enter a web address starting with http:// or https://".into())
        }
        _ => Ok(Value::String(text)),
    }
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The starting values a link gives (`/forms/<path>?email=a@b.c`): each
/// field's value from `given` that passes its rule. A wrong value, an empty
/// one or a key no field names is dropped, never shown as an error.
pub fn prefill(fields: &[FormField], given: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for f in fields {
        let Some(mut raw) = given.get(&f.name) else {
            continue;
        };
        // A key repeated in the link lists every value; only a multiple
        // choice takes them all, any other field its last.
        if f.ty != "multiple"
            && let Value::Array(a) = raw
            && let Some(last) = a.last()
        {
            raw = last;
        }
        let loose = FormField {
            required: false,
            ..f.clone()
        };
        let empty = match raw {
            Value::String(s) => s.trim().is_empty(),
            Value::Array(a) => a.is_empty(),
            Value::Null => true,
            _ => false,
        };
        if empty {
            continue;
        }
        if let Ok(v) = check(&loose, Some(raw)) {
            out.insert(f.name.clone(), v);
        }
    }
    out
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

    /// The cases `ui/tests/form-fields.test.mjs` checks too, so the page
    /// and Preview agree on every rule.
    #[test]
    fn shared_cases_pass() {
        let file: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/form-cases.json")).unwrap();
        for case in file["cases"].as_array().unwrap() {
            let field = fields(&json!({ "fields": [case["field"].clone()] })).remove(0);
            let given = (!case["given"].is_null()).then(|| &case["given"]);
            let got = check(&field, given);
            match case.get("ok") {
                Some(ok) => assert_eq!(got.as_ref(), Ok(ok), "{case}"),
                None => assert_eq!(
                    got.as_ref().map_err(String::as_str),
                    Err(case["error"].as_str().unwrap()),
                    "{case}"
                ),
            }
        }
    }

    #[test]
    fn links_prefill_only_values_that_pass() {
        let f = fields(&json!({ "fields": [
            { "name": "email", "type": "email", "required": true },
            { "name": "plan", "type": "select", "options": "free\npro" },
            { "name": "source", "type": "hidden" },
            { "name": "days", "type": "multiple", "options": "Mon\nTue" },
            { "name": "_mc_code", "type": "text" }
        ]}));
        assert_eq!(f.len(), 4, "reserved names are skipped");
        let given = json!({ "email": "a@b.c", "plan": "gold", "source": "newsletter", "days": "Tue", "other": "x" });
        assert_eq!(
            Value::Object(prefill(&f, given.as_object().unwrap())),
            json!({ "email": "a@b.c", "source": "newsletter", "days": ["Tue"] })
        );
        let repeated = json!({ "days": ["Mon", "Tue"], "plan": ["free", "pro"] });
        assert_eq!(
            Value::Object(prefill(&f, repeated.as_object().unwrap())),
            json!({ "days": ["Mon", "Tue"], "plan": "pro" }),
            "a repeated key ticks each choice; other fields keep the last"
        );
        let bad = json!({ "email": "nope" });
        assert!(prefill(&f, bad.as_object().unwrap()).is_empty());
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
