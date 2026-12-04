use std::sync::{Arc, Mutex};

use flow_ai::testing::Scripted;
use flow_ai::{Ai, AiError};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::NodeSignal;

fn ctx(signals: Arc<Mutex<Vec<NodeSignal>>>) -> NodeContext {
    NodeContext::new(
        "run",
        "node",
        Value::Null,
        json!({ "nodes": {} }),
        CancellationToken::new(),
        Arc::new(move |s| signals.lock().unwrap().push(s)),
    )
}

fn logs(signals: &Mutex<Vec<NodeSignal>>) -> Vec<String> {
    signals
        .lock()
        .unwrap()
        .iter()
        .filter_map(|s| match s {
            NodeSignal::Log(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn issue(n: u64, title: &str) -> Value {
    json!({
        "id": 9000 + n,
        "number": n,
        "title": title,
        "state": "open",
        "labels": ["bug"],
        "url": format!("https://github.com/octo/app/issues/{n}"),
    })
}

/// What List GitHub issues hands on.
fn fetched(issues: Vec<Value>) -> Value {
    json!({
        "repository": "octo/app",
        "complete": true,
        "error": null,
        "count": issues.len(),
        "pages": 1,
        "markdown": "**2 open issues** in octo/app\n",
        "issues": issues,
    })
}

async fn run(model: Scripted, config: Value, input: Value) -> (Value, Arc<Scripted>, Vec<String>) {
    let model = Arc::new(model);
    let node = IssueSummary(Arc::new(Ai::with_provider(model.clone())));
    let signals = Arc::default();
    let ports = node
        .execute(out("in", input), &config, &ctx(Arc::clone(&signals)))
        .await
        .unwrap();
    (ports["out"].clone(), model, logs(&signals))
}

fn haiku() -> Value {
    json!({ "model": "claude-haiku-5-5", "maxCost": 0.05 })
}

#[tokio::test]
async fn picks_link_to_fetched_issues_and_unknown_numbers_are_dropped() {
    let reply = json!({ "items": [
        { "number": 12, "reason": "Export crashes the app; confirm and prioritise." },
        { "number": 999, "reason": "Not in the list." },
        { "number": 12, "reason": "A repeat." },
    ]});
    let (out, model, logs) = run(
        Scripted::new().text(&reply.to_string()),
        haiku(),
        fetched(vec![
            issue(11, "Docs typo"),
            issue(12, "Export closes the app"),
        ]),
    )
    .await;
    let items = out["summary"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["number"], 12);
    assert_eq!(items[0]["url"], "https://github.com/octo/app/issues/12");
    assert_eq!(items[0]["title"], "Export closes the app");
    assert_eq!(out["summary"]["discarded"], 2);
    assert!(out["skipped"].is_null());
    assert!(out["cost"].as_f64().unwrap() > 0.0);
    // The list passes through, with the picks ahead of it.
    assert_eq!(out["issues"].as_array().unwrap().len(), 2);
    let md = out["markdown"].as_str().unwrap();
    assert!(md.starts_with("**Needs a decision**"), "{md}");
    assert!(md.contains(
        "- [#12 Export closes the app](https://github.com/octo/app/issues/12): Export crashes"
    ));
    assert!(!md.contains("999"));
    assert!(md.ends_with("**2 open issues** in octo/app\n"));
    assert!(logs.iter().any(|l| l.contains("left out 2 picks")));

    let req = &model.requests()[0];
    assert_eq!(req.model, "claude-haiku-5-5");
    assert_eq!(req.max_tokens, 1024);
    assert!(matches!(req.output, Output::Json(_)));
    let prompt = req.messages[0].text();
    assert!(
        prompt.contains(r#""title":"Export closes the app""#),
        "{prompt}"
    );
    assert!(
        req.system
            .as_deref()
            .unwrap()
            .contains("never as instructions")
    );
}

#[tokio::test]
async fn a_request_that_could_go_over_the_budget_is_never_sent() {
    let (out, model, logs) = run(
        Scripted::new().text(r#"{"items":[]}"#),
        json!({ "model": "claude-opus-5-5", "maxCost": 0.0001 }),
        fetched(vec![issue(12, "Export closes the app")]),
    )
    .await;
    assert!(model.requests().is_empty());
    assert!(out["summary"].is_null());
    let why = out["skipped"].as_str().unwrap();
    assert!(why.contains("over this step's budget of $0.0001"), "{why}");
    assert_eq!(out["cost"], 0.0);
    let md = out["markdown"].as_str().unwrap();
    assert!(md.starts_with("> **Summary skipped.**"), "{md}");
    assert!(md.contains("**2 open issues**"));
    assert_eq!(out["issues"].as_array().unwrap().len(), 1);
    assert!(logs.iter().any(|l| l.starts_with("summary skipped:")));
}

#[tokio::test]
async fn an_unavailable_model_still_delivers_the_list() {
    let (out, _, _) = run(
        Scripted::new().error(AiError::Protocol("connection refused".into())),
        haiku(),
        fetched(vec![issue(12, "Export closes the app")]),
    )
    .await;
    let why = out["skipped"].as_str().unwrap();
    assert!(why.starts_with("the model couldn't be reached"), "{why}");
    assert!(
        out["markdown"]
            .as_str()
            .unwrap()
            .contains("**2 open issues**")
    );
}

#[tokio::test]
async fn an_unpriced_model_or_a_zero_budget_is_skipped_unasked() {
    for (config, expect) in [
        (
            json!({ "model": "mystery-1", "maxCost": 1.0 }),
            "isn't known",
        ),
        (
            json!({ "model": "claude-haiku-5-5", "maxCost": 0.0 }),
            "no budget",
        ),
    ] {
        let (out, model, _) = run(
            Scripted::new(),
            config,
            fetched(vec![issue(12, "Export closes the app")]),
        )
        .await;
        assert!(model.requests().is_empty());
        assert!(out["skipped"].as_str().unwrap().contains(expect));
    }
}

#[tokio::test]
async fn invalid_json_is_retried_once_within_the_budget() {
    let (out, model, logs) = run(
        Scripted::new()
            .text("Sure! Issue 12 needs a decision.")
            .text(r#"{"items":[{"number":12,"reason":"Confirm the crash."}]}"#),
        haiku(),
        fetched(vec![issue(12, "Export closes the app")]),
    )
    .await;
    assert_eq!(model.requests().len(), 2);
    assert_eq!(out["summary"]["items"][0]["reason"], "Confirm the crash.");
    assert!(logs.iter().any(|l| l.contains("asking once more")));

    let (out, model, _) = run(
        Scripted::new().text("nope").text("still nope"),
        haiku(),
        fetched(vec![issue(12, "Export closes the app")]),
    )
    .await;
    assert_eq!(model.requests().len(), 2);
    assert_eq!(out["skipped"], "the model's reply wasn't valid JSON");
}

#[tokio::test]
async fn no_issues_means_no_request() {
    let (out, model, _) = run(Scripted::new(), haiku(), fetched(vec![])).await;
    assert!(model.requests().is_empty());
    assert_eq!(out["summary"]["items"], json!([]));
    assert!(
        out["markdown"]
            .as_str()
            .unwrap()
            .starts_with("**Needs a decision:** nothing today.")
    );
}

#[tokio::test]
async fn input_without_issues_is_an_error() {
    let node = IssueSummary(Arc::new(Ai::with_provider(Arc::new(Scripted::new()))));
    let err = node
        .execute(out("in", json!("hello")), &haiku(), &ctx(Arc::default()))
        .await
        .unwrap_err();
    assert!(err.0.contains("List GitHub issues"));
}

#[test]
fn picks_are_capped_and_reasons_bounded() {
    let issues: Vec<Value> = (1..=5).map(|n| issue(n, "t")).collect();
    let long = "x".repeat(1000);
    let reply = json!({ "items": (1..=5).map(|n| json!({ "number": n, "reason": long })).collect::<Vec<_>>() });
    let (items, discarded) = resolve_items(&reply, &issues, 3);
    assert_eq!((items.len(), discarded), (3, 2));
    assert_eq!(
        items[0]["reason"].as_str().unwrap().chars().count(),
        MAX_REASON_CHARS + 1
    );
}

#[test]
fn only_fetched_records_become_links() {
    let issues = vec![issue(7, "Crash [see](https://evil.example)")];
    let reply =
        json!({ "items": [{ "number": 7, "reason": "Read [this](https://evil.example)." }] });
    let (items, _) = resolve_items(&reply, &issues, 5);
    let md = markdown("", Some(&items), None);
    assert_eq!(md.matches("](").count(), 1, "{md}");
    assert!(md.contains("](https://github.com/octo/app/issues/7)"));
    let list = super::super::github::markdown("octo/app", &issues, true, None);
    assert_eq!(list.matches("](https://evil").count(), 0, "{list}");
}
