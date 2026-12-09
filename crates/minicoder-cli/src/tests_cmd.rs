//! `minicoder-cli test`: saved workflow tests (docs/PUBLISHED-ROUTINES-PLAN.md,
//! Phase 6). Runs a workflow's saved tests against its draft, lists them,
//! saves a History run as one, or deletes one. The logic is
//! `flow_app::cases`; this only maps arguments and prints.

use clap::Args;
use flow_app::AppServices;
use flow_app::cases::{CaseResult, Expectation, NewCase, TestCase};
use serde_json::Value;

use crate::print;
use crate::{Exit, Fail};

#[derive(Args)]
pub struct TestArgs {
    /// A saved workflow's id or name, or a workflow JSON file (saved
    /// first, as its draft).
    workflow: String,
    /// List the saved tests instead of running them.
    #[arg(long, conflicts_with_all = ["save", "delete"])]
    list: bool,
    /// Save this History run as a test. Values that look sensitive
    /// (request headers, keys named like secrets) are redacted.
    #[arg(long, value_name = "RUN_ID", conflicts_with = "delete")]
    save: Option<String>,
    /// With --save: the test's name (default: made from the input).
    #[arg(long, requires = "save")]
    name: Option<String>,
    /// With --save: also redact the input value at this JSON pointer
    /// (e.g. /body/customer). Repeatable.
    #[arg(long, value_name = "POINTER", requires = "save")]
    redact: Vec<String>,
    /// Delete the saved test with this id.
    #[arg(long, value_name = "TEST_ID")]
    delete: Option<String>,
    /// Run only the tests with these ids (or id prefixes). Repeatable.
    #[arg(long, value_name = "TEST_ID")]
    only: Vec<String>,
    /// Print the report as JSON.
    #[arg(long)]
    json: bool,
}

pub async fn test(services: &AppServices, args: TestArgs) -> Result<Exit, Fail> {
    let wf = crate::run::resolve(services, &args.workflow).await?;
    if std::path::Path::new(&args.workflow).is_file() {
        let draft = wf.clone();
        services.db.call(move |s| s.import(&draft)).await?;
    }
    let routines = &services.routines;
    if let Some(run_id) = &args.save {
        let draft = routines.capture_test(run_id).await.map_err(Fail::usage)?;
        if draft.workflow_id != wf.id {
            return Err(Fail::usage(format!(
                "run {} belongs to another workflow",
                print::short(run_id)
            )));
        }
        let mut redact: Vec<String> = draft
            .fields
            .iter()
            .filter(|f| f.suggest_redact)
            .map(|f| f.path.clone())
            .collect();
        redact.extend(args.redact.iter().cloned());
        let saved = routines
            .save_test(NewCase {
                id: None,
                workflow_id: wf.id.clone(),
                name: args.name.clone().unwrap_or(draft.name),
                trigger_node: draft.trigger_node,
                input: draft.input,
                redact,
                expectations: draft.expectations,
                source_run_id: Some(run_id.clone()),
                recorded: Some(draft.recorded),
            })
            .await
            .map_err(Fail::usage)?;
        eprintln!(
            "Saved test “{}” ({}) on “{}”.",
            saved.name,
            print::short(&saved.id),
            wf.name
        );
        print_case(&saved);
        return Ok(Exit::Ok);
    }
    if let Some(id) = &args.delete {
        let id = resolve(&routines.tests(&wf.id).await?, id)?;
        routines.delete_test(&id).await.map_err(Fail::usage)?;
        eprintln!("Deleted test {}.", print::short(&id));
        return Ok(Exit::Ok);
    }
    let tests = routines.tests(&wf.id).await?;
    if args.list {
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&tests).map_err(|e| e.to_string())?
            );
        } else if tests.is_empty() {
            eprintln!("“{}” has no saved tests.", wf.name);
        }
        if !args.json {
            for t in &tests {
                print_case(t);
            }
        }
        return Ok(Exit::Ok);
    }
    if tests.is_empty() {
        eprintln!(
            "“{}” has no saved tests: save one from History, or with `minicoder-cli test {} --save <run-id>`.",
            wf.name, wf.id
        );
        return Ok(Exit::Ok);
    }
    let only = if args.only.is_empty() {
        None
    } else {
        Some(
            args.only
                .iter()
                .map(|o| resolve(&tests, o))
                .collect::<Result<Vec<_>, _>>()?,
        )
    };
    let report = routines.run_tests(&wf.id, only.as_deref()).await?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        for case in &report.cases {
            print_result(case);
        }
        println!(
            "{} passed, {} failed (against the draft of “{}”; nothing saved to History)",
            report.passed, report.failed, wf.name
        );
    }
    Ok(if report.ok() { Exit::Ok } else { Exit::Failed })
}

/// A test's id from its id or a prefix of it.
fn resolve(tests: &[TestCase], key: &str) -> Result<String, Fail> {
    let found: Vec<&TestCase> = tests.iter().filter(|t| t.id.starts_with(key)).collect();
    match found.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(Fail::usage(format!("no saved test `{key}`"))),
        _ => Err(Fail::usage(format!("`{key}` matches several tests"))),
    }
}

fn brief(v: &Value) -> String {
    let text = match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if text.chars().count() > 80 {
        format!("{}…", text.chars().take(79).collect::<String>())
    } else {
        text
    }
}

fn print_case(t: &TestCase) {
    println!(
        "{}  {}  (from {})",
        print::short(&t.id),
        t.name,
        t.trigger_node
    );
    for e in &t.expectations {
        match e {
            Expectation::Branch { node, port } => println!("    {node} takes “{port}”"),
            Expectation::Shown { node, value, .. } => println!("    {node} shows {}", brief(value)),
        }
    }
    if !t.redacted.is_empty() {
        println!("    redacted: {}", t.redacted.join(", "));
    }
    if !t.deleted_nodes.is_empty() {
        println!(
            "    ! names nodes the draft no longer has: {}",
            t.deleted_nodes.join(", ")
        );
    }
}

/// One case's outcome, with each failed check (also `publish`'s).
pub(crate) fn print_result(c: &CaseResult) {
    println!(
        "{} {}  ({})",
        if c.passed { "PASS" } else { "FAIL" },
        c.name,
        print::ms(c.duration_ms)
    );
    if let Some(e) = &c.error {
        println!("    {e}");
    }
    for a in c.assertions.iter().filter(|a| !a.passed) {
        println!("    {}", a.message);
        if !a.node_deleted {
            println!("      expected: {}", brief(&a.expected));
            match &a.actual {
                Value::Null => println!("      actual:   (nothing: it didn't run)"),
                actual => println!("      actual:   {}", brief(actual)),
            }
        }
    }
}
