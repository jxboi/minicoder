//! "HN Morning Brief": a test workflow that exercises HTTP, Code, Loop
//! (concurrent), AI Classify, If, AI Prompt and Display on the real engine.
//!
//! ```sh
//! cargo run -p flow-engine --example hn_brief -- --fake   # no AI keys, scripted replies
//! cargo run -p flow-engine --example hn_brief             # real AI (see below)
//! cargo run -p flow-engine --example hn_brief -- --save   # also add it to the app
//! ```
//!
//! Real AI uses the app's provider settings (`ai-settings.json` in the app
//! data folder) and keys from `OPENROUTER_API_KEY`, `ANTHROPIC_API_KEY` or
//! `OPENAI_API_KEY`; Ollama needs no key. `--count N` sets how many top
//! stories to fetch (default 10). `--save` writes the workflow into the
//! app's database so it opens on the canvas (reopen the app to see it).

use std::path::PathBuf;
use std::sync::Arc;

use flow_ai::testing::Scripted;
use flow_ai::{Ai, AiSettings, MemoryKeys, ProviderKind};
use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::{Engine, RunEvent};
use flow_nodes::Registry;
use serde_json::{Value, json};

const APP_ID: &str = "dev.minicoder.desktop";
const LABELS: [&str; 5] = ["ai", "programming", "business", "science", "other"];

fn node(id: &str, kind: &str, label: &str, (x, y): (f64, f64), config: Value) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        label: Some(label.into()),
        position: Position { x, y },
        config,
        pinned: None,
    }
}

fn edge(source: &str, source_port: &str, target: &str) -> Edge {
    Edge {
        id: format!("{source}.{source_port}-{target}"),
        source: source.into(),
        source_port: source_port.into(),
        target: target.into(),
        target_port: "in".into(),
    }
}

pub fn workflow(count: u32) -> Workflow {
    let hn = "https://hacker-news.firebaseio.com/v0";
    Workflow {
        id: "hn-brief".into(),
        name: "HN Morning Brief".into(),
        nodes: vec![
            node(
                "start",
                "trigger.manual",
                "Start",
                (0.0, 200.0),
                json!({ "fields": [{ "name": "count", "type": "number", "value": count.to_string() }] }),
            ),
            node(
                "top_ids",
                "data.http",
                "Top story ids",
                (260.0, 200.0),
                json!({ "method": "GET", "url": format!("{hn}/topstories.json"), "timeoutSeconds": 15, "retries": 2 }),
            ),
            node(
                "first_n",
                "logic.code",
                "Take first N",
                (520.0, 200.0),
                json!({ "script": "let n = nodes.start.output.out.count;\nif type_of(n) != \"i64\" || n < 0 { n = 10; }\nlet ids = input.body;\nif n > ids.len() { n = ids.len(); }\nids.extract(0, n)" }),
            ),
            node(
                "each",
                "logic.loop",
                "For each story",
                (780.0, 200.0),
                json!({ "concurrency": 4 }),
            ),
            // ── per-story branch ──
            node(
                "story",
                "data.http",
                "Fetch story",
                (1040.0, 60.0),
                json!({ "method": "GET", "url": format!("{hn}/item/{{{{ item }}}}.json"), "timeoutSeconds": 15, "retries": 2 }),
            ),
            node(
                "title",
                "data.transform",
                "Title",
                (1300.0, 60.0),
                json!({ "template": "{{ input.body.title }}" }),
            ),
            node(
                "topic",
                "ai.classify",
                "Topic",
                (1560.0, 60.0),
                json!({
                    "labels": LABELS,
                    "instructions": "The text is a Hacker News story title. Pick the closest topic; use `other` only when none fits.",
                }),
            ),
            node(
                "wanted",
                "logic.if",
                "AI or programming?",
                (1820.0, 60.0),
                json!({ "condition": "{{ input in ['ai', 'programming'] }}" }),
            ),
            node(
                "keep",
                "data.transform",
                "Keep story",
                (2080.0, 0.0),
                json!({ "template": "{{ {'title': nodes.story.output.out.body.title, 'url': nodes.story.output.out.body.url | default('https://news.ycombinator.com/item?id=' ~ item), 'score': nodes.story.output.out.body.score, 'topic': input} }}" }),
            ),
            node(
                "skipped",
                "output.display",
                "Skipped",
                (2080.0, 160.0),
                json!({ "title": "Skipped (off-topic)", "format": "text" }),
            ),
            // ── after the loop ──
            node(
                "picked",
                "logic.code",
                "Picked stories",
                (1040.0, 340.0),
                json!({ "script": "let out = [];\nfor r in input {\n  if type_of(r.keep) == \"map\" { out.push(r.keep); }\n}\nprint(`kept ${out.len()} of ${input.len()} stories`);\nout" }),
            ),
            node(
                "brief",
                "ai.prompt",
                "Write brief",
                (1300.0, 340.0),
                json!({
                    "system": "You write terse, useful morning briefings for software engineers.",
                    "prompt": "{% if input | length == 0 %}Say in one line that no AI or programming stories made the front page today.{% else %}Write a morning brief of these Hacker News stories as at most 5 markdown bullets, most interesting first. Each bullet: a bold short headline, one sentence on why it matters, and the link.\n\n{{ input | tojson }}{% endif %}",
                }),
            ),
            node(
                "show",
                "output.display",
                "Brief",
                (1560.0, 340.0),
                json!({ "title": "HN Morning Brief", "format": "markdown" }),
            ),
        ],
        edges: vec![
            edge("start", "out", "top_ids"),
            edge("top_ids", "out", "first_n"),
            edge("first_n", "out", "each"),
            edge("each", "item", "story"),
            edge("story", "out", "title"),
            edge("title", "out", "topic"),
            edge("topic", "out", "wanted"),
            edge("wanted", "true", "keep"),
            edge("wanted", "false", "skipped"),
            edge("each", "done", "picked"),
            edge("picked", "out", "brief"),
            edge("brief", "out", "show"),
        ],
    }
}

fn app_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support").join(APP_ID)
    } else {
        home.join(".local/share").join(APP_ID)
    }
}

/// The app's provider settings with keys from the environment.
fn real_ai() -> Ai {
    let settings: AiSettings = std::fs::read(app_dir().join("ai-settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let ai = Ai::new(Arc::new(MemoryKeys::default()), settings);
    for (provider, var) in [
        (ProviderKind::Openrouter, "OPENROUTER_API_KEY"),
        (ProviderKind::Anthropic, "ANTHROPIC_API_KEY"),
        (ProviderKind::Openai, "OPENAI_API_KEY"),
    ] {
        if let Ok(key) = std::env::var(var) {
            ai.set_key(provider, &key).expect("in-memory key");
        }
    }
    ai
}

/// Replies for `count` classifications, then the brief.
fn fake_ai(count: u32) -> Ai {
    let mut s = Scripted::new();
    for i in 0..count {
        let label = LABELS[i as usize % LABELS.len()];
        s = s.text(&format!("{{\"label\": \"{label}\"}}"));
    }
    s = s.text(
        "- **Scripted brief** — `--fake` mode: the AI replies are canned, everything else is live.",
    );
    Ai::with_provider(Arc::new(s))
}

fn save_to_app(wf: &Workflow) {
    let path = app_dir().join("minicoder.db");
    let store = flow_store::Store::open(&path).expect("open app database");
    let mut saved = store.create(&wf.name).expect("create workflow");
    saved.nodes = wf.nodes.clone();
    saved.edges = wf.edges.clone();
    store.save(&saved).expect("save workflow");
    println!(
        "saved “{}” to {} (id {})",
        wf.name,
        path.display(),
        saved.id
    );
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fake = args.iter().any(|a| a == "--fake");
    let count: u32 = args
        .iter()
        .position(|a| a == "--count")
        .and_then(|i| args.get(i + 1))
        .and_then(|n| n.parse().ok())
        .unwrap_or(10);

    let wf = workflow(count);
    if args.iter().any(|a| a == "--save") {
        save_to_app(&wf);
    }

    let ai = if fake { fake_ai(count) } else { real_ai() };
    let engine = Engine::new(Arc::new(Registry::builtin_with(Arc::new(ai))));
    let started = std::time::Instant::now();
    let handle = engine
        .start(
            &wf,
            Value::Null,
            Arc::new(move |event: RunEvent| {
                let ms = started.elapsed().as_millis();
                let it = |i: &Option<u32>| i.map(|i| format!("[{i}]")).unwrap_or_default();
                match &event {
                    RunEvent::NodeFinished {
                        node,
                        iteration,
                        status,
                        duration_ms,
                        reason,
                        ..
                    } => {
                        let why = reason
                            .as_deref()
                            .map(|r| format!(" ({r})"))
                            .unwrap_or_default();
                        println!(
                            "{ms:>6} ms  {node}{} {status:?} in {duration_ms} ms{why}",
                            it(iteration)
                        );
                    }
                    RunEvent::NodeError {
                        node,
                        iteration,
                        message,
                        will_retry,
                        ..
                    } => {
                        println!(
                            "{ms:>6} ms  {node}{} ERROR{}: {message}",
                            it(iteration),
                            if *will_retry { " (retrying)" } else { "" }
                        );
                    }
                    RunEvent::NodeLog { node, line, .. } => {
                        println!("{ms:>6} ms  {node} log: {line}")
                    }
                    RunEvent::NodeOutput {
                        node,
                        iteration,
                        outputs,
                    } if node == "topic" || node == "show" || node == "brief" => {
                        let v = serde_json::to_string(outputs).unwrap();
                        println!("{ms:>6} ms  {node}{} → {v}", it(iteration));
                    }
                    RunEvent::RunFinished {
                        status,
                        duration_ms,
                        error,
                        ..
                    } => {
                        println!(
                            "\nrun {status:?} in {duration_ms} ms{}",
                            error
                                .as_deref()
                                .map(|e| format!(": {e}"))
                                .unwrap_or_default()
                        );
                    }
                    _ => {}
                }
            }),
        )
        .unwrap_or_else(|e| panic!("workflow is invalid: {e}"));
    handle.wait().await;
}
