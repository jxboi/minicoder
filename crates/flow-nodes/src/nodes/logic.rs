use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::{input, out, scope_with_input, text};
use crate::template;
use crate::{Collect, Join, MapSpec, NodeContext, NodeError, NodeExecutor, Ports, RunPolicy};

/// Sends its input to `true` or `false`. Only the taken port gets a value,
/// so the other branch is skipped.
pub struct If;

#[async_trait]
impl NodeExecutor for If {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let scope = scope_with_input(&ctx.scope, &inputs);
        let verdict = template::eval(text(config, "condition", "{{ input }}"), &scope)?;
        let port = if template::truthy(&verdict) {
            "true"
        } else {
            "false"
        };
        Ok(out(port, input(&inputs)))
    }
}

/// Sends its input to the port of the first case equal to the templated
/// `value`, or to `default`. Case ports are `case:<case>`, one per entry of
/// `cases` (see [`SWITCH_PORT_PREFIX`]).
pub struct Switch;

/// Prefix of Switch's per-case output ports.
pub const SWITCH_PORT_PREFIX: &str = "case:";

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SwitchConfig {
    pub value: String,
    pub cases: Vec<String>,
}

impl Default for SwitchConfig {
    fn default() -> Self {
        Self {
            value: "{{ input.type }}".into(),
            cases: vec!["a".into(), "b".into()],
        }
    }
}

#[async_trait]
impl NodeExecutor for Switch {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let SwitchConfig { value, cases } = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let value = match template::eval(&value, &scope)? {
            Value::String(s) => s,
            Value::Null => String::new(),
            other => other.to_string(),
        };
        let value = value.trim();
        let port = cases
            .iter()
            .find(|c| !c.trim().is_empty() && c.trim() == value)
            .map(|c| format!("{SWITCH_PORT_PREFIX}{c}"))
            .unwrap_or_else(|| "default".into());
        Ok(out(&port, input(&inputs)))
    }
}

/// Emits each item of a list on `item`; the engine runs that branch once per
/// item (or batch) and collects the results on `done`.
pub struct Loop;

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LoopConfig {
    pub concurrency: i64,
    pub batch_size: i64,
    pub collect: String,
    pub continue_on_error: bool,
}

impl Default for LoopConfig {
    fn default() -> Self {
        Self {
            concurrency: 4,
            batch_size: 1,
            collect: COLLECT_RESULTS.into(),
            continue_on_error: false,
        }
    }
}

const COLLECT_RESULTS: &str = "each result";
const COLLECT_FLAT: &str = "flattened results";
const COLLECT_ITEMS: &str = "the input items";

#[async_trait]
impl NodeExecutor for Loop {
    async fn execute(
        &self,
        inputs: Ports,
        _config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        match input(&inputs) {
            items @ Value::Array(_) => Ok(out("item", items)),
            Value::Null => Ok(out("item", Value::Array(vec![]))),
            other => Err(NodeError(format!(
                "Loop needs a list, got {}",
                type_name(&other)
            ))),
        }
    }

    fn map(&self, config: &Value) -> Option<MapSpec> {
        // Bad settings fall back to the defaults; the checker reports them.
        let c: LoopConfig = crate::config::parse(config).unwrap_or_default();
        Some(MapSpec {
            concurrency: c.concurrency.clamp(1, 32) as usize,
            batch_size: c.batch_size.clamp(1, 1000) as usize,
            collect: match c.collect.as_str() {
                COLLECT_FLAT => Collect::Flattened,
                COLLECT_ITEMS => Collect::Items,
                _ => Collect::Results,
            },
            keep_going: c.continue_on_error,
            ..MapSpec::new("item", "done", 4)
        })
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Combines its branches into a list: every value that arrived, in edge
/// order, or only the first one in "first to finish" mode.
pub struct Merge;

fn first_mode(config: &Value) -> bool {
    text(config, "mode", "wait for all") == "first to finish"
}

#[async_trait]
impl NodeExecutor for Merge {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let mut values = match input(&inputs) {
            Value::Array(values) => values,
            Value::Null => vec![],
            one => vec![one],
        };
        if first_mode(config) {
            values.truncate(1);
        }
        Ok(out("out", Value::Array(values)))
    }

    fn join(&self, config: &Value) -> Join {
        if first_mode(config) {
            Join::Any
        } else {
            Join::All
        }
    }
}

/// Waits, then passes its input through.
pub struct Delay;

const MAX_DELAY_SECONDS: f64 = 86_400.0;

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DelayConfig {
    pub seconds: f64,
}

impl Default for DelayConfig {
    fn default() -> Self {
        Self { seconds: 1.0 }
    }
}

#[async_trait]
impl NodeExecutor for Delay {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let DelayConfig { seconds } = crate::config::parse(config)?;
        let seconds = seconds.clamp(0.0, MAX_DELAY_SECONDS);
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs_f64(seconds)) => Ok(out("out", input(&inputs))),
            _ = ctx.cancel.cancelled() => Err(NodeError::new("cancelled")),
        }
    }

    /// The wait is the point, so the default timeout doesn't apply.
    fn policy(&self, config: &Value) -> RunPolicy {
        RunPolicy {
            timeout: None,
            ..RunPolicy::from_config(config)
        }
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        "logic.if",
                        "If",
                        Logic,
                        "Branch on a condition",
                        "git-branch",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("true", "True", Any), port("false", "False", Any)],
                ),
                vec![(
                    "condition",
                    about(
                        text("Condition", "{{ input != \"\" }}", Some("template")),
                        "An expression that yields true or false, e.g. {{ input.status == 200 }}.",
                    ),
                )],
            ),
            |_| Arc::new(If),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "logic.switch",
                        "Switch",
                        Logic,
                        "Route to one of many branches",
                        "split",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("default", "Default", Any)],
                ),
                vec![
                    (
                        "value",
                        about(
                            text("Value", "{{ input.type }}", Some("template")),
                            "Compared, as text, with each case in turn.",
                        ),
                    ),
                    (
                        "cases",
                        about(
                            string_list("Cases", &["a", "b"]),
                            "Each case gets its own output; anything else goes to Default.",
                        ),
                    ),
                ],
            )
            .outputs_from("cases", SWITCH_PORT_PREFIX, Any),
            |_| Arc::new(Switch),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "logic.loop",
                        "Loop",
                        Logic,
                        "Run a branch for each item in a list",
                        "repeat",
                    ),
                    vec![port("in", "Items", List)],
                    vec![port("item", "Each item", Any), port("done", "Done", List)],
                ),
                vec![
                    ("concurrency", integer("Concurrency", 1, 32, 4)),
                    (
                        "batchSize",
                        about(
                            integer("Batch size", 1, 1000, 1),
                            "Items per run of the branch. Above 1, `item` is a list of up to this many items.",
                        ),
                    ),
                    (
                        "collect",
                        about(
                            choice(
                                "Done emits",
                                &[COLLECT_RESULTS, COLLECT_FLAT, COLLECT_ITEMS],
                                COLLECT_RESULTS,
                            ),
                            "Flattened splices list results into one list, e.g. per-batch results.",
                        ),
                    ),
                    (
                        "continueOnError",
                        about(
                            boolean("Continue on item failure", false),
                            "A failed item's result becomes { error, item } and the loop goes on.",
                        ),
                    ),
                ],
            ),
            |_| Arc::new(Loop),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "logic.merge",
                        "Merge",
                        Logic,
                        "Wait for branches and combine them",
                        "merge",
                    ),
                    vec![port("in", "Inputs", Any).multiple()],
                    vec![port("out", "Merged", List)],
                ),
                vec![(
                    "mode",
                    choice("Mode", &["wait for all", "first to finish"], "wait for all"),
                )],
            ),
            |_| Arc::new(Merge),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "logic.delay",
                        "Delay",
                        Logic,
                        "Pause for a set time",
                        "timer",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("out", "Output", Any)],
                ),
                vec![("seconds", number("Seconds", 0.0, 86400.0, 1.0))],
            ),
            |_| Arc::new(Delay),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn run_if(condition: &str, value: Value) -> Ports {
        let ctx = NodeContext::detached(json!({ "nodes": { "a": { "output": { "out": 7 } } } }));
        If.execute(out("in", value), &json!({ "condition": condition }), &ctx)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn if_routes_to_one_port() {
        let taken = run_if("{{ input.status == 200 }}", json!({ "status": 200 })).await;
        assert_eq!(taken.keys().collect::<Vec<_>>(), ["true"]);
        assert_eq!(taken["true"], json!({ "status": 200 }));

        let taken = run_if("{{ input.status == 200 }}", json!({ "status": 500 })).await;
        assert_eq!(taken.keys().collect::<Vec<_>>(), ["false"]);

        // Rendered text is judged by truthiness; other nodes are in scope.
        assert!(run_if("{{ input }}", json!("")).await.contains_key("false"));
        assert!(
            run_if("{{ nodes.a.output.out > 5 }}", json!(null))
                .await
                .contains_key("true")
        );
        assert!(
            run_if("{% if input %}no{% endif %}", json!(1))
                .await
                .contains_key("false")
        );
    }

    #[tokio::test]
    async fn if_reports_bad_conditions() {
        let ctx = NodeContext::detached(json!({}));
        let err = If
            .execute(
                out("in", json!(1)),
                &json!({ "condition": "{{ input. }}" }),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(err.0.starts_with("template:"), "{err}");
    }

    #[tokio::test]
    async fn switch_routes_to_the_matching_case_or_default() {
        let config = json!({ "value": "{{ input.kind }}", "cases": ["bug", "feature", " 42 "] });
        let ctx = NodeContext::detached(json!({}));
        let run = |v: Value| Switch.execute(out("in", v), &config, &ctx);
        let got = run(json!({ "kind": "feature" })).await.unwrap();
        assert_eq!(got.keys().collect::<Vec<_>>(), ["case:feature"]);
        assert_eq!(got["case:feature"], json!({ "kind": "feature" }));
        // Non-string values compare as text; cases are trimmed.
        let got = run(json!({ "kind": 42 })).await.unwrap();
        assert!(got.contains_key("case: 42 "), "{got:?}");
        let got = run(json!({ "kind": "question" })).await.unwrap();
        assert_eq!(got.keys().collect::<Vec<_>>(), ["default"]);
        let got = run(json!({ "kind": null })).await.unwrap();
        assert!(got.contains_key("default"));

        let bad = json!({ "cases": "a" });
        let err = Switch.execute(Ports::new(), &bad, &ctx).await.unwrap_err();
        assert!(err.0.starts_with("invalid settings"), "{err}");
    }

    #[test]
    fn switch_ports_follow_its_cases() {
        let d = crate::catalog()
            .into_iter()
            .find(|d| d.kind == "logic.switch")
            .unwrap();
        let ids: Vec<_> = d
            .outputs_for(&d.default_config())
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, ["case:a", "case:b", "default"]);
    }

    #[tokio::test]
    async fn loop_emits_items_and_declares_its_ports() {
        let ctx = NodeContext::detached(json!({}));
        let config = json!({ "concurrency": 2 });
        let ports = Loop
            .execute(out("in", json!([1, 2])), &config, &ctx)
            .await
            .unwrap();
        assert_eq!(ports["item"], json!([1, 2]));
        assert_eq!(Loop.map(&config), Some(MapSpec::new("item", "done", 2)));
        let tuned =
            json!({ "batchSize": 10, "collect": "flattened results", "continueOnError": true });
        let spec = Loop.map(&tuned).unwrap();
        assert_eq!(
            (
                spec.batch_size,
                spec.collect,
                spec.keep_going,
                spec.concurrency
            ),
            (10, Collect::Flattened, true, 4)
        );
        let err = Loop
            .execute(out("in", json!({ "a": 1 })), &config, &ctx)
            .await
            .unwrap_err();
        assert_eq!(err.0, "Loop needs a list, got an object");
    }

    #[tokio::test]
    async fn merge_modes() {
        let ctx = NodeContext::detached(json!({}));
        let all = json!({ "mode": "wait for all" });
        let first = json!({ "mode": "first to finish" });
        let got = Merge
            .execute(out("in", json!([1, 2])), &all, &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"], json!([1, 2]));
        let got = Merge
            .execute(out("in", json!([2])), &first, &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"], json!([2]));
        assert_eq!(Merge.join(&all), Join::All);
        assert_eq!(Merge.join(&first), Join::Any);
    }

    #[tokio::test(start_paused = true)]
    async fn delay_waits_and_can_be_cancelled() {
        let ctx = NodeContext::detached(json!({}));
        let started = tokio::time::Instant::now();
        let got = Delay
            .execute(out("in", json!("x")), &json!({ "seconds": 2 }), &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"], json!("x"));
        assert!(started.elapsed() >= Duration::from_secs(2));
        ctx.cancel.cancel();
        assert!(
            Delay
                .execute(Ports::new(), &json!({ "seconds": 60 }), &ctx)
                .await
                .is_err()
        );
        assert_eq!(Delay.policy(&json!({})).timeout, None);
    }
}
