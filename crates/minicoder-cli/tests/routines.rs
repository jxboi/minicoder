//! Published routines headless (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 2):
//! the built binary publishes Singapore Shift Brief and runs it with
//! `serve --published`, with no desktop app anywhere.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use chrono::{FixedOffset, Utc};
use flow_core::run::RunStatus;
use flow_store::routines::QueueState;
use serde_json::{Value, json};

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_minicoder-cli"));
    // Never install a real LaunchAgent from a test.
    cmd.env_remove("MINICODER_DATA_DIR")
        .env_remove("MINICODER_PLUGINS_DIR")
        .env("MINICODER_LAUNCH_AGENTS", "off");
    cmd
}

fn example(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/examples/cli")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn cli(data: &str, args: &[&str]) -> Output {
    bin()
        .args(["--no-keychain", "--data-dir", data])
        .args(args)
        .output()
        .expect("the binary runs")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A running `serve`, with its stderr and stdout lines as they come.
struct Served {
    child: Child,
    lines: mpsc::Receiver<String>,
    seen: Vec<String>,
}

impl Served {
    fn start(data: &str, args: &[&str]) -> Self {
        let mut child = bin()
            .args(["--no-keychain", "--data-dir", data, "serve"])
            .args(args)
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, lines) = mpsc::channel();
        for pipe in [
            Box::new(child.stderr.take().unwrap()) as Box<dyn std::io::Read + Send>,
            Box::new(child.stdout.take().unwrap()),
        ] {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    let _ = tx.send(line);
                }
            });
        }
        Self {
            child,
            lines,
            seen: Vec::new(),
        }
    }

    /// A line already seen that matches, else the next one. Stdout and
    /// stderr are separate pipes, so a run's output (stdout) can arrive
    /// before or after its "succeeded" line (stderr).
    fn saw(&mut self, want: impl Fn(&str) -> bool) -> String {
        match self.seen.iter().find(|l| want(l)) {
            Some(line) => line.clone(),
            None => self.until(want),
        }
    }

    fn until(&mut self, want: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let line = self
                .lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| panic!("serve said: {:#?}", self.seen));
            self.seen.push(line.clone());
            if want(&line) {
                return line;
            }
        }
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        // Exercise recovery after a process exit without graceful shutdown.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("minicoder-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Moves a routine's publication (and cursor) back, as if the runner had
/// been off since then.
fn rewind(db: &Path, workflow_id: &str, by: Duration) {
    let conn = rusqlite::Connection::open(db).unwrap();
    let by = by.as_millis() as i64;
    conn.execute(
        "UPDATE trigger_cursors SET cursor = cursor - ?2 WHERE workflow_id = ?1",
        rusqlite::params![workflow_id, by],
    )
    .unwrap();
    conn.execute(
        "UPDATE published SET published_at = published_at - ?2 WHERE workflow_id = ?1",
        rusqlite::params![workflow_id, by],
    )
    .unwrap();
}

/// Publish, then run headless: the runner stops after admitting a run
/// (dispatch held) and is killed; a second runner can't start while the
/// first holds the folder; the next start dispatches the queued run under
/// its original id and revision. The legacy `serve` refuses the published
/// workflow.
#[test]
fn shift_brief_runs_published_and_headless() {
    let dir = scratch("published");
    let data = dir.to_string_lossy().into_owned();
    let db = dir.join("minicoder.db");

    let out = cli(&data, &["publish", &example("shift-brief.json")]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("Published “Singapore Shift Brief” as revision 1"),
        "{}",
        stderr(&out)
    );
    let list = cli(&data, &["list"]);
    assert!(
        String::from_utf8_lossy(&list.stdout).contains("published r1"),
        "{}",
        String::from_utf8_lossy(&list.stdout)
    );
    // The runner was "off" for three minutes: one run stands for them.
    rewind(&db, "m6-shift-brief", Duration::from_secs(180));

    let mut held = Served::start(&data, &["--published", "--hold-dispatch"]);
    let queued = held.until(|l| l.contains("queued run"));
    assert!(queued.contains("revision 1"), "{queued}");
    assert!(queued.contains("missed times"), "{queued}");

    let mut second = Served::start(&data, &["--published"]);
    second.until(|line| line.contains("another runner is already serving"));
    assert_eq!(second.child.wait().unwrap().code(), Some(2));
    drop(held);

    let store = flow_store::Store::open(&db).unwrap();
    let queue = store.queue(Some("m6-shift-brief")).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].state, QueueState::Queued);
    let (run_id, revision_id) = (queue[0].run_id.clone(), queue[0].revision_id.clone());
    drop(store);

    let legacy = cli(&data, &["serve", "m6-shift-brief", "--port", "0"]);
    assert_eq!(legacy.status.code(), Some(2), "{}", stderr(&legacy));
    assert!(
        stderr(&legacy).contains("is published"),
        "{}",
        stderr(&legacy)
    );

    let edited = dir.join("edited-shift-brief.json");
    let mut draft: Value =
        serde_json::from_slice(&std::fs::read(example("shift-brief.json")).unwrap()).unwrap();
    let nodes = draft["nodes"].as_array_mut().unwrap();
    nodes.iter_mut().find(|node| node["id"] == "clock").unwrap()["config"]["cron"] =
        json!("invalid cron");
    nodes.iter_mut().find(|node| node["id"] == "brief").unwrap()["config"]["template"] =
        json!("Output from revision 2");
    std::fs::write(&edited, serde_json::to_vec(&draft).unwrap()).unwrap();

    let rejected = cli(&data, &["publish", edited.to_str().unwrap()]);
    assert_eq!(rejected.status.code(), Some(2), "{}", stderr(&rejected));
    assert!(stderr(&rejected).contains("Invalid cron expression"));
    let store = flow_store::Store::open(&db).unwrap();
    let active = store.published("m6-shift-brief").unwrap().unwrap();
    assert_eq!(active.revision_id, revision_id);
    assert_eq!(store.revisions("m6-shift-brief").unwrap().len(), 1);
    drop(store);

    // Give revision 2 a schedule that cannot fire in the next few minutes.
    let later = (Utc::now() + chrono::Duration::days(10))
        .with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap());
    draft["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|node| node["id"] == "clock")
        .unwrap()["config"]["cron"] = json!(later.format("0 0 %d %m *").to_string());
    std::fs::write(&edited, serde_json::to_vec(&draft).unwrap()).unwrap();
    let republished = cli(&data, &["publish", edited.to_str().unwrap()]);
    assert_eq!(
        republished.status.code(),
        Some(0),
        "{}",
        stderr(&republished)
    );
    assert!(stderr(&republished).contains("as revision 2"));

    let mut runner = Served::start(&data, &["--published"]);
    let resumed = runner.until(|l| l.contains("Resuming 1 queued run"));
    assert!(resumed.contains(&run_id[..8]), "{resumed}");
    let done = runner.until(|l| l.contains("succeeded"));
    assert!(done.contains(&run_id[..8]), "{done}");
    assert!(done.contains("revision 1"), "{done}");
    let shown = runner.saw(|l| l.starts_with("Shift pulse at"));
    assert!(shown.ends_with("+08:00 (Asia/Singapore)"), "{shown}");
    drop(runner);

    let store = flow_store::Store::open(&db).unwrap();
    let active = store.published("m6-shift-brief").unwrap().unwrap();
    assert_eq!(active.number, 2);
    assert_ne!(active.revision_id, revision_id);
    let history = store.list_runs("m6-shift-brief").unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, run_id);
    let record = store.load_run(&run_id).unwrap();
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(record.trigger.unwrap().node, "clock");
    let queued = store.queued_run(&run_id).unwrap().unwrap();
    assert_eq!(queued.revision_id, revision_id);
    assert_eq!(queued.state, QueueState::Done);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn publishing_refuses_what_the_runner_cannot_run() {
    let dir = scratch("refused");
    let data = dir.to_string_lossy().into_owned();
    let out = cli(&data, &["publish", &example("approve.json")]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out)
            .contains("no Schedule, Webhook, Form, Mini app submitted or List changed trigger"),
        "{}",
        stderr(&out)
    );
    let memory = bin()
        .args(["--memory", "serve", "--published"])
        .output()
        .unwrap();
    assert_eq!(memory.status.code(), Some(2));
    assert!(
        stderr(&memory).contains("needs a data folder"),
        "{}",
        stderr(&memory)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Phase 7 from the command line: with a saved test that the draft
/// fails, `publish` prints the failure, exits 1 and publishes nothing;
/// once the draft passes, it publishes.
#[test]
fn publish_runs_saved_tests_and_exits_non_zero_on_failure() {
    let dir = scratch("publish-checks");
    let data = dir.to_string_lossy().into_owned();
    let first = cli(&data, &["publish", &example("shipment-intake.json")]);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    assert!(!stderr(&first).contains("saved test"), "{}", stderr(&first));

    let db = dir.join("minicoder.db");
    let store = flow_store::Store::open(&db).unwrap();
    store
        .save_case(&flow_store::cases::StoredCase {
            recorded: serde_json::json!({}),
            id: "heavy".into(),
            workflow_id: "cli-shipment-intake".into(),
            name: "20 kg goes to manual handling".into(),
            trigger_node: "hook".into(),
            input: json!({
                "body": { "id": "SH-42", "weightKg": 20 },
                "headers": {},
                "query": { "depot": "east" }
            }),
            redacted: vec![],
            expectations: json!([{ "kind": "branch", "node": "threshold", "port": "true" }]),
            source_run_id: None,
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
    drop(store);

    let edited = dir.join("shipment-intake-21kg.json");
    let mut draft: Value =
        serde_json::from_slice(&std::fs::read(example("shipment-intake.json")).unwrap()).unwrap();
    let threshold = |draft: &mut Value, condition: &str| {
        draft["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|node| node["id"] == "threshold")
            .unwrap()["config"]["condition"] = json!(condition);
    };
    threshold(&mut draft, "{{ input.weightKg >= 21 }}");
    std::fs::write(&edited, serde_json::to_vec(&draft).unwrap()).unwrap();
    let failed = cli(&data, &["publish", edited.to_str().unwrap()]);
    let (out, err) = (String::from_utf8_lossy(&failed.stdout), stderr(&failed));
    assert_eq!(failed.status.code(), Some(1), "{out}{err}");
    assert!(err.contains("Running 1 saved test"), "{err}");
    assert!(out.contains("FAIL 20 kg goes to manual handling"), "{out}");
    assert!(
        out.contains("“20 kg or heavier?” took “false”, expected “true”"),
        "{out}"
    );
    assert!(
        err.contains("didn't publish") && err.contains("revision 1 stays active"),
        "{err}"
    );
    let store = flow_store::Store::open(&db).unwrap();
    assert_eq!(
        store
            .published("cli-shipment-intake")
            .unwrap()
            .unwrap()
            .number,
        1
    );
    assert_eq!(store.revisions("cli-shipment-intake").unwrap().len(), 1);
    drop(store);

    threshold(&mut draft, "{{ input.weightKg >= 20 }}");
    std::fs::write(&edited, serde_json::to_vec(&draft).unwrap()).unwrap();
    let fixed = cli(&data, &["publish", edited.to_str().unwrap()]);
    assert_eq!(fixed.status.code(), Some(0), "{}", stderr(&fixed));
    assert!(stderr(&fixed).contains("1 saved test passed."));
    assert!(stderr(&fixed).contains("as revision 2"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Phase 3 from the command line: pause, resume, unpublish, `routines`
/// (Live and History) and `rerun`, with no logic of their own.
#[test]
fn pause_resume_and_unpublish_from_the_command_line() {
    let dir = scratch("controls");
    let data = dir.to_string_lossy().into_owned();
    let out = cli(&data, &["publish", &example("shift-brief.json")]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(stderr(&out).contains("Runner: offline"), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("MINICODER_LAUNCH_AGENTS=off"),
        "{}",
        stderr(&out)
    );

    let paused = cli(&data, &["pause", "m6-shift-brief"]);
    assert_eq!(paused.status.code(), Some(0), "{}", stderr(&paused));
    assert!(stderr(&paused).contains("Paused “Singapore Shift Brief”"));
    let list = cli(&data, &["list"]);
    assert!(String::from_utf8_lossy(&list.stdout).contains("published r1 (paused)"));
    let live = cli(&data, &["routines", "Singapore Shift Brief"]);
    let text = String::from_utf8_lossy(&live.stdout);
    assert!(text.contains("Revision 1, paused since"), "{text}");
    assert!(!text.contains("Next run"), "{text}");

    let resumed = cli(&data, &["resume", "m6-shift-brief"]);
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    let live = cli(&data, &["routines"]);
    let text = String::from_utf8_lossy(&live.stdout);
    assert!(text.contains("Revision 1 (published"), "{text}");
    assert!(text.contains("Next run"), "{text}");

    let rerun = cli(&data, &["rerun", "0123456789"]);
    assert_eq!(rerun.status.code(), Some(2));
    assert!(
        stderr(&rerun).contains("background runner"),
        "{}",
        stderr(&rerun)
    );

    let gone = cli(&data, &["unpublish", "m6-shift-brief"]);
    assert_eq!(gone.status.code(), Some(0), "{}", stderr(&gone));
    let again = cli(&data, &["pause", "m6-shift-brief"]);
    assert_eq!(again.status.code(), Some(2));
    assert!(
        stderr(&again).contains("isn't published"),
        "{}",
        stderr(&again)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A free loopback port (bound and released).
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// POSTs a shipment to the runner as delivery `delivery`; returns the
/// status, the head and the body.
fn ship(port: u16, secret: &str, delivery: &str, body: &str) -> (u16, String, String) {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "POST /hooks/shipments?depot=east HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\nx-webhook-secret: {secret}\r\nauthorization: Bearer let-me-in\r\nx-delivery-id: {delivery}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    (
        raw[9..12].parse().unwrap(),
        head.to_string(),
        body.to_string(),
    )
}

/// Phases 4 and 5 from the command line: with published webhooks turned
/// off a webhook can't be published; on (the default), the runner saves a
/// delivery before answering 202 and answers 429 when the routine's queue
/// is full. After a kill, a runner with dispatch held answers a resent
/// delivery, after a republish that keeps the path, with its first run;
/// the next runner dispatches that one run.
#[test]
fn published_webhooks_are_saved_and_retries_run_once() {
    const SECRET: &str = "cli-phase-4-secret";
    let dir = scratch("webhooks");
    let data = dir.to_string_lossy().into_owned();
    let db = dir.join("minicoder.db");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("shipment-intake.json");
    let mut wf: Value =
        serde_json::from_slice(&std::fs::read(example("shipment-intake.json")).unwrap()).unwrap();
    let hook = wf["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["id"] == "hook")
        .unwrap();
    hook["config"]["secret"] = json!(SECRET);
    hook["config"]["respond"] = json!("immediately");
    std::fs::write(&file, serde_json::to_vec(&wf).unwrap()).unwrap();

    let turned_off = cli(&data, &["routines", "--published-webhooks", "off"]);
    assert_eq!(turned_off.status.code(), Some(0), "{}", stderr(&turned_off));
    let off = cli(&data, &["publish", file.to_str().unwrap()]);
    assert_eq!(off.status.code(), Some(2), "{}", stderr(&off));
    assert!(
        stderr(&off).contains("published webhooks are turned off"),
        "{}",
        stderr(&off)
    );

    let port = free_port();
    let on = cli(
        &data,
        &[
            "routines",
            "--published-webhooks",
            "on",
            "--webhook-port",
            &port.to_string(),
            "--queue-capacity",
            "1",
        ],
    );
    assert_eq!(on.status.code(), Some(0), "{}", stderr(&on));
    assert!(
        stderr(&on).contains("Published webhooks: on"),
        "{}",
        stderr(&on)
    );
    let out = cli(&data, &["publish", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stderr(&out).contains(&format!(
            "POST http://127.0.0.1:{port}/hooks/shipments (retries deduplicated by X-Delivery-Id)"
        )),
        "{}",
        stderr(&out)
    );

    let mut held = Served::start(&data, &["--published", "--hold-dispatch"]);
    held.until(|l| l.contains("Serving published webhooks"));
    let (status, _, body) = ship(port, SECRET, "d-41", r#"{"id":"SH-41","weightKg":19.5}"#);
    assert_eq!(status, 202, "{body}");
    let run_id = serde_json::from_str::<Value>(&body).unwrap()["runId"]
        .as_str()
        .unwrap()
        .to_string();
    held.until(|l| l.contains("saved, queued run"));
    let (status, head, body) = ship(port, SECRET, "d-42", r#"{"id":"SH-42","weightKg":20}"#);
    assert_eq!(status, 429, "{body}");
    assert!(
        head.to_ascii_lowercase().contains("retry-after: 5"),
        "{head}"
    );
    held.until(|l| l.contains("refused (429)"));
    let (status, _, _) = ship(port, "wrong", "d-0", "{}");
    assert_eq!(status, 401);
    drop(held); // killed between admission and dispatch

    // Restarted with dispatch held; a draft that keeps the path is
    // published; the first delivery is sent again: the same run, replayed.
    let mut held = Served::start(&data, &["--published", "--hold-dispatch"]);
    held.until(|l| l.contains("Serving published webhooks"));
    wf["description"] = json!("Revision 2: same webhook path");
    std::fs::write(&file, serde_json::to_vec(&wf).unwrap()).unwrap();
    let out = cli(&data, &["publish", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let (status, head, body) = ship(port, SECRET, "d-41", r#"{"id":"SH-41","weightKg":19.5}"#);
    assert_eq!(status, 202, "{body}");
    assert!(
        head.to_ascii_lowercase()
            .contains("idempotent-replayed: true"),
        "{head}"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["runId"],
        json!(run_id)
    );
    held.until(|l| l.contains("a retry of delivery d-41"));
    drop(held);

    let store = flow_store::Store::open(&db).unwrap();
    let queue = store.queue(Some("cli-shipment-intake")).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(
        (queue[0].run_id.as_str(), queue[0].state),
        (run_id.as_str(), QueueState::Queued)
    );
    // Pinned to the first revision; the second is the active one.
    assert_eq!(store.revision(&queue[0].revision_id).unwrap().number, 1);
    assert_eq!(
        store
            .published("cli-shipment-intake")
            .unwrap()
            .unwrap()
            .number,
        2
    );
    let stored = serde_json::to_string(&queue[0].input).unwrap();
    assert!(
        !stored.contains(SECRET) && !stored.contains("let-me-in"),
        "{stored}"
    );
    drop(store);

    let mut runner = Served::start(&data, &["--published"]);
    let resumed = runner.until(|l| l.contains("Resuming 1 queued run"));
    assert!(resumed.contains(&run_id[..8]), "{resumed}");
    let done = runner.until(|l| l.contains("succeeded"));
    assert!(done.contains("POST /hooks/shipments"), "{done}");
    runner.saw(|l| l.contains("SH-41"));
    // Room again: a new delivery is accepted.
    let (status, _, body) = ship(port, SECRET, "d-42", r#"{"id":"SH-42","weightKg":20}"#);
    assert_eq!(status, 202, "{body}");
    runner.until(|l| l.contains("SH-42"));
    drop(runner);

    let live = cli(&data, &["routines", "Shipment Intake"]);
    let text = String::from_utf8_lossy(&live.stdout);
    assert!(text.contains("POST /hooks/shipments"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}
