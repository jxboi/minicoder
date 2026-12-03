use std::time::{Duration, Instant};

use async_trait::async_trait;
use rhai::{Dynamic, Engine, EvalAltResult, Scope};
use serde_json::Value;

use super::{input, out, text};
use crate::{NodeContext, NodeError, NodeExecutor, Ports};

/// Hard limits for a script, so a bad loop can't hang or exhaust the app.
#[derive(Debug, Clone, Copy)]
pub struct CodeLimits {
    pub max_operations: u64,
    pub max_duration: Duration,
    pub max_string: usize,
    pub max_collection: usize,
}

impl Default for CodeLimits {
    fn default() -> Self {
        Self {
            max_operations: 5_000_000,
            max_duration: Duration::from_secs(5),
            max_string: 4 << 20,
            max_collection: 100_000,
        }
    }
}

/// Runs a sandboxed Rhai script: no file system, no imports, bounded
/// operations, time, memory and recursion. `input` and `nodes` are in scope;
/// the value of the last expression is the output.
///
/// It has no host I/O, which is why published routines may run it
/// unattended (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 4): Rhai's standard
/// packages have no file, network, process or environment functions; the
/// module resolver is a dummy, so `import` finds nothing; `print` and
/// `debug` go to the node's log; and no host function is registered. A
/// script's only effects are its output and its log lines.
#[derive(Default)]
pub struct Code {
    pub limits: CodeLimits,
}

fn engine(limits: CodeLimits, deadline: Instant, ctx: &NodeContext) -> Engine {
    let mut engine = Engine::new();
    engine.set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new());
    engine.set_max_operations(limits.max_operations);
    engine.set_max_call_levels(64);
    engine.set_max_expr_depths(64, 32);
    engine.set_max_string_size(limits.max_string);
    engine.set_max_array_size(limits.max_collection);
    engine.set_max_map_size(limits.max_collection);
    let cancel = ctx.cancel.clone();
    engine.on_progress(move |_| {
        if cancel.is_cancelled() {
            Some("cancelled".into())
        } else if Instant::now() > deadline {
            Some("time".into())
        } else {
            None
        }
    });
    let log = ctx.clone();
    engine.on_print(move |line| log.log(line));
    let log = ctx.clone();
    engine.on_debug(move |line, _, _| log.log(line));
    engine
}

fn describe(err: &EvalAltResult, limits: &CodeLimits) -> String {
    match err {
        EvalAltResult::ErrorTooManyOperations(_) => format!(
            "script stopped after {} operations (limit)",
            limits.max_operations
        ),
        EvalAltResult::ErrorTerminated(reason, _) if reason.to_string() == "time" => format!(
            "script stopped after {:?} (time limit)",
            limits.max_duration
        ),
        EvalAltResult::ErrorTerminated(..) => "cancelled".into(),
        other => format!("script error: {other}"),
    }
}

#[async_trait]
impl NodeExecutor for Code {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let script = text(config, "script", "input").to_owned();
        let input = input(&inputs);
        let nodes = ctx.scope.get("nodes").cloned().unwrap_or(Value::Null);
        let limits = self.limits;
        let ctx = ctx.clone();
        let result = tokio::task::spawn_blocking(move || {
            let engine = engine(limits, Instant::now() + limits.max_duration, &ctx);
            let to_dynamic = |v: &Value| {
                rhai::serde::to_dynamic(v).map_err(|e| NodeError(format!("script input: {e}")))
            };
            let mut scope = Scope::new();
            scope.push_dynamic("input", to_dynamic(&input)?);
            scope.push_dynamic("nodes", to_dynamic(&nodes)?);
            let value: Dynamic = engine
                .eval_with_scope(&mut scope, &script)
                .map_err(|e| NodeError(describe(&e, &limits)))?;
            rhai::serde::from_dynamic::<Value>(&value)
                .map_err(|e| NodeError(format!("script output: {e}")))
        })
        .await
        .map_err(|e| NodeError(format!("script crashed: {e}")))??;
        Ok(out("out", result))
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![Builtin::runs(
        cfg(
            io(
                def(
                    "logic.code",
                    "Code",
                    Logic,
                    "Run a sandboxed Rhai script",
                    "code",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Output", Any)],
            ),
            vec![(
                "script",
                about(
                    text(
                        "Script",
                        "// `input` holds the incoming value\ninput",
                        Some("code"),
                    ),
                    "Rhai. The last expression is the output; `input` and `nodes` are in scope.",
                ),
            )],
        ),
        |_| Arc::new(Code::default()),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn run(code: &Code, script: &str, input: Value) -> Result<Value, NodeError> {
        let ctx = NodeContext::detached(json!({ "nodes": { "a": { "output": { "out": 10 } } } }));
        let ports = code
            .execute(out("in", input), &json!({ "script": script }), &ctx)
            .await?;
        Ok(ports["out"].clone())
    }

    #[tokio::test]
    async fn runs_scripts_over_input_and_nodes() {
        let code = Code::default();
        let got = run(
            &code,
            "let total = 0; for x in input.items { total += x; } #{ total: total, plus: nodes.a.output.out + 1 }",
            json!({ "items": [1, 2, 3] }),
        )
        .await
        .unwrap();
        assert_eq!(got, json!({ "total": 6, "plus": 11 }));
        assert_eq!(
            run(&code, "input.to_upper()", json!("hi")).await.unwrap(),
            json!("HI")
        );
    }

    #[tokio::test]
    async fn reports_script_errors() {
        let err = run(&Code::default(), "let x = ;", json!(null))
            .await
            .unwrap_err();
        assert!(err.0.starts_with("script error:"), "{err}");
        let err = run(&Code::default(), "import \"fs\" as fs; 1", json!(null))
            .await
            .unwrap_err();
        assert!(
            err.0.starts_with("script error:"),
            "imports are disabled: {err}"
        );
    }

    /// Phase 4 allows this node in published routines: a script can't
    /// reach the host. Each of these fails as an unknown function or
    /// module, and printing only logs.
    #[tokio::test]
    async fn scripts_have_no_host_io() {
        let code = Code::default();
        for script in [
            "open_file(\"/etc/passwd\")",
            "read_file(\"/etc/passwd\")",
            "write_file(\"/tmp/x\", \"y\")",
            "File::open(\"/etc/passwd\")",
            "system(\"ls\")",
            "exec(\"ls\")",
            "env(\"HOME\")",
            "http_get(\"https://example.com\")",
            "import \"std::fs\" as fs; fs::read(\"/etc/passwd\")",
        ] {
            let err = run(&code, script, json!(null)).await.unwrap_err();
            assert!(err.0.starts_with("script error:"), "{script}: {err}");
        }
        assert_eq!(
            run(&code, "print(\"hi\"); debug(1); 2", json!(null))
                .await
                .unwrap(),
            json!(2)
        );
    }

    #[tokio::test]
    async fn stops_runaway_scripts_by_operation_count() {
        let code = Code {
            limits: CodeLimits {
                max_operations: 10_000,
                max_duration: Duration::from_secs(30),
                ..Default::default()
            },
        };
        let err = run(&code, "loop {}", json!(null)).await.unwrap_err();
        assert_eq!(err.0, "script stopped after 10000 operations (limit)");
    }

    #[tokio::test]
    async fn stops_runaway_scripts_by_time() {
        let code = Code {
            limits: CodeLimits {
                max_operations: u64::MAX,
                max_duration: Duration::from_millis(50),
                ..Default::default()
            },
        };
        let started = Instant::now();
        let err = run(&code, "let i = 0; loop { i += 1; }", json!(null))
            .await
            .unwrap_err();
        assert!(err.0.contains("time limit"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn caps_memory_and_recursion() {
        let code = Code::default();
        let err = run(&code, "let s = \"xxxxxxxx\"; loop { s += s; }", json!(null))
            .await
            .unwrap_err();
        assert!(err.0.contains("script error"), "{err}");
        let err = run(&code, "fn f(n) { f(n + 1) } f(0)", json!(null))
            .await
            .unwrap_err();
        assert!(err.0.contains("script error"), "{err}");
    }
}
