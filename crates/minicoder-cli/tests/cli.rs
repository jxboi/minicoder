//! The built binary, run the way CI and scripts run it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/examples/cli")
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_minicoder-cli"))
        .args(args)
        // Never touch the developer's real data folder.
        .env_remove("MINICODER_DATA_DIR")
        .output()
        .expect("the binary runs")
}

fn path(name: &str) -> String {
    examples().join(name).to_string_lossy().into_owned()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The docs example: a workflow that calls another, with input from --set.
#[test]
fn runs_the_example_and_prints_what_it_showed() {
    let out = cli(&[
        "--memory",
        "run",
        &path("greet.json"),
        "--with",
        &path("shout.json"),
        "--set",
        "name=CI",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stdout(&out).trim(), "HELLO, CI!");
    // Progress goes to stderr, one line per node.
    assert!(stderr(&out).contains("✓ Shout it"), "{}", stderr(&out));
}

#[test]
fn json_reports_the_status_and_outputs() {
    let out = cli(&[
        "run",
        "--memory",
        &path("shout.json"),
        "--input",
        r#"{"text":"quiet"}"#,
        "--json",
        "--quiet",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
    let result: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["outputs"][0]["title"], "Shouted");
    assert_eq!(result["outputs"][0]["value"], "QUIET!");
}

#[test]
fn a_failed_run_exits_1_and_says_why_even_when_quiet() {
    // `5` parses as a number, which has no to_upper.
    let out = cli(&[
        "--memory",
        "run",
        &path("shout.json"),
        "--set",
        "text=5",
        "-q",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("failed"), "{}", stderr(&out));
    assert!(stderr(&out).contains("Upper-case"), "{}", stderr(&out));
}

#[test]
fn a_run_that_cannot_start_exits_2() {
    let missing = cli(&["--memory", "run", "no-such-workflow"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(stderr(&missing).contains("no saved workflow"));

    let bad_input = cli(&["--memory", "run", &path("shout.json"), "--input", "{"]);
    assert_eq!(bad_input.status.code(), Some(2));

    // Greet calls Shout, which isn't saved here.
    let unsaved = cli(&["--memory", "run", &path("greet.json"), "-q"]);
    assert_eq!(unsaved.status.code(), Some(1));
    assert!(stderr(&unsaved).contains("no saved workflow “Shout”"));
}

/// Runs land in the data folder's history, and saved workflows run by name.
#[test]
fn a_data_folder_keeps_workflows_and_runs() {
    let dir = std::env::temp_dir().join(format!("minicoder-cli-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.to_string_lossy().into_owned();
    let first = cli(&[
        "--data-dir",
        &data,
        "run",
        &path("greet.json"),
        "--with",
        &path("shout.json"),
        "-q",
    ]);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    assert_eq!(stdout(&first).trim(), "HELLO, WORLD!");

    let by_name = cli(&[
        "--data-dir",
        &data,
        "run",
        "Shout",
        "--set",
        "text=again",
        "-q",
    ]);
    assert_eq!(stdout(&by_name).trim(), "AGAIN!", "{}", stderr(&by_name));

    let list = cli(&["--data-dir", &data, "list"]);
    assert!(stdout(&list).contains("cli-shout"), "{}", stdout(&list));

    let store = flow_store::Store::open(dir.join("minicoder.db")).unwrap();
    assert_eq!(store.list_runs("cli-shout").unwrap().len(), 2);
    assert_eq!(store.list_runs("cli-greet").unwrap().len(), 1);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn serve_with_nothing_on_says_what_to_do() {
    let out = cli(&["--memory", "serve"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("no workflow has its triggers on"));
}
