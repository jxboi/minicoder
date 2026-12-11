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
        .env_remove("MINICODER_PLUGINS_DIR")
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

fn plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/examples/plugins")
}

/// The plugin example (docs/PHASE-7-PLUGINS.md): a workflow using the
/// text-tools plugin's node, loaded from a plugins folder.
#[test]
fn runs_the_plugin_example() {
    let dir = plugins().to_string_lossy().into_owned();
    let workflow = plugins()
        .join("headline.json")
        .to_string_lossy()
        .into_owned();
    let out = cli(&[
        "--memory",
        "--plugins-dir",
        &dir,
        "run",
        &workflow,
        "--set",
        "title=Hello, Plugin World!",
        "--json",
        "-q",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let result: Value = serde_json::from_str(&stdout(&out)).unwrap();
    let shown: Vec<(&str, &Value)> = result["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| (o["title"].as_str().unwrap(), &o["value"]))
        .collect();
    assert!(
        shown.contains(&("Slug", &Value::from("/posts/hello-plugin-world"))),
        "{shown:?}"
    );
    assert!(shown.contains(&("Words", &Value::from(3))), "{shown:?}");

    // Without the plugin, the workflow can't start.
    let missing = cli(&["--memory", "run", &workflow, "-q"]);
    assert_eq!(missing.status.code(), Some(2), "{}", stderr(&missing));
    assert!(
        stderr(&missing).contains("plugin.text-tools.transform"),
        "{}",
        stderr(&missing)
    );
}

#[test]
fn plugins_install_list_and_remove() {
    let dir = std::env::temp_dir().join(format!("minicoder-cli-plugins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.to_string_lossy().into_owned();
    let wasm = plugins()
        .join("text-tools.wasm")
        .to_string_lossy()
        .into_owned();
    let with = |args: &[&str]| {
        let mut all = vec!["--data-dir", data.as_str(), "--no-keychain"];
        all.extend_from_slice(args);
        cli(&all)
    };
    let out = with(&["plugins", "list"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        stderr(&out).contains("No plugins installed"),
        "{}",
        stderr(&out)
    );

    let out = with(&["plugins", "install", &wasm]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(dir.join("plugins/text-tools.wasm").exists());
    let out = with(&["plugins", "list"]);
    assert!(
        stdout(&out).contains("plugin.text-tools.transform  Transform text"),
        "{}",
        stdout(&out)
    );

    let bad = with(&["plugins", "install", &path("greet.json")]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(
        stderr(&bad).contains("not a Minicoder plugin"),
        "{}",
        stderr(&bad)
    );

    let out = with(&["plugins", "remove", "text-tools"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(!dir.join("plugins/text-tools.wasm").exists());
    let _ = std::fs::remove_dir_all(&dir);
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
        "--no-keychain",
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
        "--no-keychain",
        "run",
        "Shout",
        "--set",
        "text=again",
        "-q",
    ]);
    assert_eq!(stdout(&by_name).trim(), "AGAIN!", "{}", stderr(&by_name));

    let list = cli(&["--no-keychain", "--data-dir", &data, "list"]);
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

/// A run that pauses for approval exits 3 with its checkpoint saved; `serve`
/// picks it up, prints its approval link, and answering the link finishes it.
#[test]
fn a_paused_run_is_picked_up_and_answered_through_serve() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = std::env::temp_dir().join(format!("minicoder-cli-approve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.to_string_lossy().into_owned();

    let paused = cli(&[
        "--no-keychain",
        "--data-dir",
        &data,
        "run",
        &path("approve.json"),
        "--json",
    ]);
    assert_eq!(paused.status.code(), Some(3), "{}", stderr(&paused));
    assert!(
        stderr(&paused).contains("paused at “Approve note”"),
        "{}",
        stderr(&paused)
    );
    let result: Value = serde_json::from_str(&stdout(&paused)).unwrap();
    assert_eq!(result["status"], "waiting");
    assert_eq!(result["waits"][0]["kind"], "approval");
    let run_id = result["runId"].as_str().unwrap().to_string();

    let mut serve = Command::new(env!("CARGO_BIN_EXE_minicoder-cli"))
        .args(["--no-keychain", "--data-dir", &data, "serve", "--port", "0"])
        .env_remove("MINICODER_DATA_DIR")
        .env_remove("MINICODER_PLUGINS_DIR")
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let err = serve.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let mut seen = Vec::new();
    let mut next = |want: &dyn Fn(&str) -> bool| -> String {
        loop {
            let line = rx
                .recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|_| panic!("serve said: {seen:#?}"));
            seen.push(line.clone());
            if want(&line) {
                return line;
            }
        }
    };
    let link = next(&|l: &str| l.trim_start().starts_with("http://127.0.0.1:"));
    let link = link.trim();
    assert!(link.contains(&format!("/approve/{run_id}/")), "{link}");

    // Answer the link as its page's Approve button does.
    let rest = link.strip_prefix("http://").unwrap();
    let (host, target) = rest.split_at(rest.find('/').unwrap());
    let body = "choice=Approve";
    let mut stream = std::net::TcpStream::connect(host).unwrap();
    write!(
        stream,
        "POST {target} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");

    let done = next(&|l: &str| l.contains("Review a note") && l.contains("succeeded"));
    assert!(done.contains(&run_id[..8]), "{done}");
    let _ = serve.kill();
    let _ = serve.wait();

    let store = flow_store::Store::open(dir.join("minicoder.db")).unwrap();
    let record = store.load_run(&run_id).unwrap();
    assert_eq!(record.status, flow_core::run::RunStatus::Succeeded);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_paused_run_in_memory_says_it_ends_there() {
    let out = cli(&["--memory", "run", &path("approve.json")]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("--memory keeps nothing"),
        "{}",
        stderr(&out)
    );
}

/// `export` from one data folder, `import` into another: Greet and the
/// Shout it calls arrive under new ids and run there by name.
#[test]
fn exports_and_imports_a_bundle() {
    let dir = std::env::temp_dir().join(format!("minicoder-cli-bundle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (
        dir.join("a").to_string_lossy().into_owned(),
        dir.join("b").to_string_lossy().into_owned(),
    );
    let file = dir.join("greet.minicoder").to_string_lossy().into_owned();
    let saved = cli(&[
        "--no-keychain",
        "--data-dir",
        &a,
        "run",
        &path("greet.json"),
        "--with",
        &path("shout.json"),
        "--with",
        &path("greet.json"),
        "-q",
    ]);
    assert_eq!(saved.status.code(), Some(0), "{}", stderr(&saved));

    let export = cli(&[
        "--no-keychain",
        "--data-dir",
        &a,
        "export",
        "Greet",
        "-o",
        &file,
    ]);
    assert_eq!(export.status.code(), Some(0), "{}", stderr(&export));
    assert!(
        stderr(&export).contains("and the workflow it calls"),
        "{}",
        stderr(&export)
    );
    let bundle: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(bundle["format"], "minicoder-bundle");
    assert_eq!(bundle["workflows"][0]["name"], "Shout");

    let import = cli(&["--no-keychain", "--data-dir", &b, "import", &file]);
    assert_eq!(import.status.code(), Some(0), "{}", stderr(&import));
    assert!(
        stdout(&import).contains("Imported “Greet”"),
        "{}",
        stdout(&import)
    );
    assert!(
        stdout(&import).contains("with “Shout”"),
        "{}",
        stdout(&import)
    );
    let run = cli(&[
        "--no-keychain",
        "--data-dir",
        &b,
        "run",
        "Greet",
        "--set",
        "name=b",
        "-q",
    ]);
    assert_eq!(stdout(&run).trim(), "HELLO, B!", "{}", stderr(&run));
    // New ids: the example's own id isn't there.
    let list = cli(&["--no-keychain", "--data-dir", &b, "list"]);
    assert!(!stdout(&list).contains("cli-greet"), "{}", stdout(&list));

    let bad = cli(&["--memory", "import", &path("greet.json")]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(
        stderr(&bad).contains("isn't a Minicoder bundle"),
        "{}",
        stderr(&bad)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lists_and_imports_templates() {
    let list = cli(&["templates"]);
    assert!(
        stdout(&list).contains("github-issues-digest"),
        "{}",
        stdout(&list)
    );
    assert!(
        stdout(&list).contains("needs connection `github`"),
        "{}",
        stdout(&list)
    );
    let import = cli(&[
        "--memory",
        "import",
        "--template",
        "github-issues-digest",
        "--json",
    ]);
    assert_eq!(import.status.code(), Some(0), "{}", stderr(&import));
    let report: Value = serde_json::from_slice(&import.stdout).unwrap();
    assert_eq!(report["missingConnections"][0]["name"], "github");
}

/// Saved workflow tests (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 6): a run
/// saved with `test --save`, passing against the draft, then failing with
/// exit code 1 and the route it took once the draft's threshold is 21 kg.
/// Test runs leave History alone.
#[test]
fn saved_tests_pass_then_catch_a_changed_threshold() {
    let dir = std::env::temp_dir().join(format!("minicoder-cli-tests-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let data = dir.join("data").to_string_lossy().into_owned();
    let with = |args: &[&str]| {
        let mut all = vec!["--no-keychain", "--data-dir", data.as_str()];
        all.extend_from_slice(args);
        cli(&all)
    };
    let workflow = path("shipment-intake.json");
    let run = with(&["run", &workflow, "--json", "-q"]);
    let run_id = serde_json::from_str::<serde_json::Value>(&stdout(&run)).unwrap()["runId"]
        .as_str()
        .unwrap()
        .to_string();

    let saved = with(&[
        "test", &workflow, "--save", &run_id, "--name", "20 kg", "--redact", "/body/id",
    ]);
    assert_eq!(saved.status.code(), Some(0), "{}", stderr(&saved));
    assert!(
        stdout(&saved).contains("threshold takes “true”"),
        "{}",
        stdout(&saved)
    );
    assert!(
        stdout(&saved).contains("redacted: /body/id"),
        "{}",
        stdout(&saved)
    );

    let pass = with(&["test", "Shipment Intake"]);
    assert_eq!(pass.status.code(), Some(0), "{}", stderr(&pass));
    assert!(stdout(&pass).contains("PASS 20 kg"), "{}", stdout(&pass));

    let raised = dir.join("21.json");
    let text = std::fs::read_to_string(&workflow).unwrap();
    std::fs::write(&raised, text.replace("weightKg >= 20", "weightKg >= 21")).unwrap();
    let fail = with(&["test", &raised.to_string_lossy()]);
    assert_eq!(fail.status.code(), Some(1), "{}", stderr(&fail));
    let out = stdout(&fail);
    assert!(out.contains("FAIL 20 kg"), "{out}");
    assert!(
        out.contains("“20 kg or heavier?” took “false”, expected “true”"),
        "{out}"
    );
    assert!(out.contains("“Standard handling” showed instead"), "{out}");

    let store = flow_store::Store::open(dir.join("data/minicoder.db")).unwrap();
    assert_eq!(store.list_runs("cli-shipment-intake").unwrap().len(), 1);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
