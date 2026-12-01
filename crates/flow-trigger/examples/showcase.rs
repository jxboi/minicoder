//! Four workflows that exercise M6: triggers, frames and their layout.
//! None needs an AI key; two need the network.
//!
//! - **Order intake** (Webhook): `POST /hooks/orders` with a shared secret.
//!   A Code node prices the order, an If routes it, and the caller gets the
//!   decision back ("after run").
//! - **Hacker News digest** (Schedule, every 2 minutes): the top 5 stories,
//!   fetched one by one in a Loop.
//! - **Inbox watcher** (File watcher on `~/Desktop/Minicoder Inbox`): each
//!   debounced batch of added or removed files is summarised by type.
//! - **Uptime check** (Manual + Schedule + Webhook into one Merge): whichever
//!   trigger fires, the others are skipped; then an HTTP check says up/down.
//!
//! ```sh
//! # Add them to the app (reopen Minicoder to see them):
//! cargo run -p flow-trigger --example showcase -- --save
//! # Or run them on a real trigger hub, no app needed, printing each run:
//! cargo run -p flow-trigger --example showcase -- --serve [--port 8787]
//! # Or print them as JSON (`Workflow[]`):
//! cargo run -p flow-trigger --example showcase -- --json
//! curl -X POST http://127.0.0.1:8787/hooks/orders -H 'x-webhook-secret: demo-secret' \
//!   -d '{"id": "A-1042", "customer": "Ada", "items": [{"name": "Desk", "price": 420, "qty": 1}, {"name": "Lamp", "price": 35, "qty": 2}]}'
//! curl 'http://127.0.0.1:8787/hooks/uptime?url=https://example.com'
//! touch ~/Desktop/Minicoder\ Inbox/report.pdf
//! ```

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use flow_core::{Edge, Frame, Node, Position, Workflow};
use flow_engine::{Engine, RunRecord};
use flow_trigger::{TriggerHost, TriggerHub, TriggerSettings, WorkflowTriggers};
use serde_json::{Value, json};

const INBOX: &str = "~/Desktop/Minicoder Inbox";
const APP_ID: &str = "dev.minicoder.desktop";

/// Nodes laid out on a 330 × 150 grid: `(column, row)`. Frames around
/// neighbouring columns leave a gap between them.
struct Builder {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    frames: Vec<Frame>,
}

const COL: f64 = 330.0;
const ROW: f64 = 150.0;

impl Builder {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            frames: Vec::new(),
        }
    }

    fn node(&mut self, id: &str, kind: &str, label: &str, (col, row): (f64, f64), config: Value) {
        self.nodes.push(Node {
            id: id.into(),
            kind: kind.into(),
            label: Some(label.into()),
            position: Position {
                x: col * COL,
                y: row * ROW,
            },
            config,
            pinned: None,
        });
    }

    fn wire(&mut self, source: &str, port: &str, target: &str) {
        self.edges.push(Edge {
            id: format!("{source}.{port}-{target}"),
            source: source.into(),
            source_port: port.into(),
            target: target.into(),
            target_port: "in".into(),
        });
    }

    /// A frame around `ids` (cards are about 220 × 110).
    fn frame(&mut self, title: &str, color: &str, ids: &[&str]) {
        let boxes: Vec<&Node> = self
            .nodes
            .iter()
            .filter(|n| ids.contains(&n.id.as_str()))
            .collect();
        let x0 = boxes.iter().map(|n| n.position.x).fold(f64::MAX, f64::min) - 40.0;
        let y0 = boxes.iter().map(|n| n.position.y).fold(f64::MAX, f64::min) - 80.0;
        let x1 = boxes
            .iter()
            .map(|n| n.position.x + 220.0)
            .fold(f64::MIN, f64::max)
            + 40.0;
        let y1 = boxes
            .iter()
            .map(|n| n.position.y + 110.0)
            .fold(f64::MIN, f64::max)
            + 40.0;
        self.frames.push(Frame {
            id: format!("frame-{}", self.frames.len()),
            title: title.into(),
            color: color.into(),
            position: Position { x: x0, y: y0 },
            width: x1 - x0,
            height: y1 - y0,
        });
    }

    fn build(self, id: &str, name: &str) -> Workflow {
        Workflow {
            id: id.into(),
            name: name.into(),
            nodes: self.nodes,
            edges: self.edges,
            frames: self.frames,
        }
    }
}

fn display(title: &str, format: &str) -> Value {
    json!({ "title": title, "format": format })
}

fn order_intake() -> Workflow {
    let mut b = Builder::new();
    b.node(
        "hook",
        "trigger.webhook",
        "New order",
        (0.0, 1.0),
        json!({
            "method": "POST", "path": "orders", "secret": "demo-secret", "respond": "after run",
            "testBody": "{\n  \"id\": \"A-1042\",\n  \"customer\": \"Ada\",\n  \"items\": [\n    { \"name\": \"Desk\", \"price\": 420, \"qty\": 1 },\n    { \"name\": \"Lamp\", \"price\": 35, \"qty\": 2 }\n  ]\n}",
        }),
    );
    b.node(
        "price",
        "logic.code",
        "Price the order",
        (1.0, 1.0),
        json!({ "script": "let o = input.body;\nlet net = 0.0;\nfor item in o.items {\n  net += item.price.to_float() * item.qty.to_float();\n}\nlet total = (net * 1.2).round();\nprint(`${o.items.len()} items, ${total} EUR with VAT`);\n#{ id: o.id, customer: o.customer, items: o.items.len(), total: total }" }),
    );
    b.node(
        "big",
        "logic.if",
        "Over 500 EUR?",
        (2.0, 1.0),
        json!({ "condition": "{{ input.total >= 500 }}" }),
    );
    b.node(
        "review_msg",
        "data.transform",
        "Ask a manager",
        (3.0, 0.3),
        json!({ "template": "Order {{ input.id }} from {{ input.customer }}: {{ input.total }} EUR for {{ input.items }} items. Needs a manager's OK." }),
    );
    b.node(
        "ok_msg",
        "data.transform",
        "Auto-approve",
        (3.0, 1.7),
        json!({ "template": "Order {{ input.id }} from {{ input.customer }}: {{ input.total }} EUR. Approved automatically." }),
    );
    b.node(
        "review",
        "output.display",
        "Needs approval",
        (4.0, 0.3),
        display("Needs approval", "text"),
    );
    b.node(
        "approved",
        "output.display",
        "Approved",
        (4.0, 1.7),
        display("Approved", "text"),
    );
    b.wire("hook", "out", "price");
    b.wire("price", "out", "big");
    b.wire("big", "true", "review_msg");
    b.wire("big", "false", "ok_msg");
    b.wire("review_msg", "out", "review");
    b.wire("ok_msg", "out", "approved");
    b.frame("Receive", "blue", &["hook", "price"]);
    b.frame(
        "Decide",
        "orange",
        &["big", "review_msg", "ok_msg", "review", "approved"],
    );
    b.build("showcase-orders", "Order intake (webhook)")
}

fn hn_digest() -> Workflow {
    let hn = "https://hacker-news.firebaseio.com/v0";
    let mut b = Builder::new();
    b.node(
        "tick",
        "trigger.schedule",
        "Every 2 minutes",
        (0.0, 0.0),
        json!({ "cron": "*/2 * * * *", "timezone": "local" }),
    );
    b.node(
        "ids",
        "data.http",
        "Top story ids",
        (1.0, 0.0),
        json!({ "method": "GET", "url": format!("{hn}/topstories.json"), "timeoutSeconds": 15, "retries": 2 }),
    );
    b.node(
        "top5",
        "logic.code",
        "Take 5",
        (2.0, 0.0),
        json!({ "script": "input.body.extract(0, 5)" }),
    );
    b.node(
        "each",
        "logic.loop",
        "For each story",
        (3.0, 0.0),
        json!({ "concurrency": 5 }),
    );
    b.node(
        "story",
        "data.http",
        "Fetch story",
        (4.0, -0.8),
        json!({ "method": "GET", "url": format!("{hn}/item/{{{{ item }}}}.json"), "timeoutSeconds": 15, "retries": 2 }),
    );
    b.node(
        "line",
        "data.transform",
        "Headline",
        (5.0, -0.8),
        json!({ "template": "{{ input.body.title }} ({{ input.body.score }} points)" }),
    );
    b.node(
        "digest",
        "logic.code",
        "Make the digest",
        (4.0, 1.1),
        json!({ "script": "// One leaf in the loop: each result is its headline.\nlet text = \"\";\nfor r in input {\n  let line = if type_of(r) == \"map\" { r.line } else { r };\n  text += \"• \" + line + \"\\n\";\n}\ntext" }),
    );
    b.node(
        "show",
        "output.display",
        "Top of HN",
        (5.0, 0.9),
        display("Top of Hacker News", "text"),
    );
    b.wire("tick", "out", "ids");
    b.wire("ids", "out", "top5");
    b.wire("top5", "out", "each");
    b.wire("each", "item", "story");
    b.wire("story", "out", "line");
    b.wire("each", "done", "digest");
    b.wire("digest", "out", "show");
    b.frame("Fetch", "blue", &["tick", "ids", "top5", "each"]);
    b.frame("Per story", "purple", &["story", "line"]);
    b.frame("Report", "green", &["digest", "show"]);
    b.build("showcase-hn", "Hacker News digest (schedule)")
}

fn inbox_watcher() -> Workflow {
    let mut b = Builder::new();
    b.node(
        "watch",
        "trigger.file_watch",
        "Inbox folder",
        (0.0, 1.0),
        json!({ "folder": INBOX, "pattern": "", "recursive": false, "onCreate": true, "onModify": false, "onDelete": true, "debounceMs": 800 }),
    );
    b.node(
        "sort",
        "logic.code",
        "Sort by type",
        (1.0, 1.0),
        json!({ "script": "let kinds = #{ documents: 0, images: 0, data: 0, other: 0 };\nlet added = [];\nlet removed = [];\nfor e in input.events {\n  let parts = e.name.split(\".\");\n  let ext = if parts.len() > 1 { parts[parts.len() - 1].to_lower() } else { \"\" };\n  let kind = if [\"pdf\", \"doc\", \"docx\", \"md\", \"txt\", \"pages\"].contains(ext) { \"documents\" }\n    else if [\"png\", \"jpg\", \"jpeg\", \"gif\", \"heic\", \"webp\"].contains(ext) { \"images\" }\n    else if [\"csv\", \"json\", \"xlsx\", \"numbers\"].contains(ext) { \"data\" }\n    else { \"other\" };\n  if e.kind == \"delete\" { removed.push(e.name); } else { added.push(e.name); kinds[kind] += 1; }\n}\n#{ added: added, removed: removed, kinds: kinds, count: input.count }" }),
    );
    b.node(
        "gone",
        "logic.if",
        "Anything removed?",
        (2.0, 1.0),
        json!({ "condition": "{{ input.removed | length > 0 }}" }),
    );
    b.node(
        "added_msg",
        "data.transform",
        "Summary",
        (3.0, 1.7),
        json!({ "template": "{{ input.added | length }} new file(s): {{ input.added | join(', ') }}. Documents {{ input.kinds.documents }}, images {{ input.kinds.images }}, data {{ input.kinds.data }}, other {{ input.kinds.other }}." }),
    );
    b.node(
        "removed_msg",
        "data.transform",
        "Removal note",
        (3.0, 0.3),
        json!({ "template": "Removed: {{ input.removed | join(', ') }}{% if input.added %}; added: {{ input.added | join(', ') }}{% endif %}." }),
    );
    b.node(
        "inbox",
        "output.display",
        "Inbox",
        (4.0, 1.7),
        display("Inbox", "text"),
    );
    b.node(
        "removed",
        "output.display",
        "Removed",
        (4.0, 0.3),
        display("Files removed", "text"),
    );
    b.wire("watch", "out", "sort");
    b.wire("sort", "out", "gone");
    b.wire("gone", "false", "added_msg");
    b.wire("gone", "true", "removed_msg");
    b.wire("added_msg", "out", "inbox");
    b.wire("removed_msg", "out", "removed");
    b.frame("Watch", "yellow", &["watch", "sort"]);
    b.frame(
        "Report",
        "green",
        &["gone", "added_msg", "removed_msg", "inbox", "removed"],
    );
    b.build("showcase-inbox", "Inbox watcher (file watcher)")
}

fn uptime() -> Workflow {
    let mut b = Builder::new();
    b.node(
        "manual",
        "trigger.manual",
        "Check now",
        (0.0, 0.0),
        json!({ "fields": [{ "name": "url", "type": "text", "value": "https://example.com" }] }),
    );
    b.node(
        "tick",
        "trigger.schedule",
        "Every minute",
        (0.0, 1.0),
        json!({ "cron": "* * * * *", "timezone": "local" }),
    );
    b.node(
        "hook",
        "trigger.webhook",
        "Ping endpoint",
        (0.0, 2.0),
        json!({ "method": "GET", "path": "uptime", "respond": "after run", "testBody": "" }),
    );
    b.node(
        "first",
        "logic.merge",
        "Whichever fired",
        (1.0, 1.0),
        json!({ "mode": "first to finish" }),
    );
    b.node(
        "target",
        "logic.code",
        "Pick the URL",
        (2.0, 1.0),
        json!({ "script": "let e = input[0];\nif \"url\" in e && e.url != \"\" { e.url }\nelse if \"query\" in e && \"url\" in e.query { e.query.url }\nelse { \"https://example.com\" }" }),
    );
    b.node(
        "check",
        "data.http",
        "GET it",
        (3.0, 1.0),
        json!({ "method": "GET", "url": "{{ input }}", "timeoutSeconds": 10, "retries": 1, "failOnError": false }),
    );
    b.node(
        "up",
        "logic.if",
        "Answered OK?",
        (4.0, 1.0),
        json!({ "condition": "{{ input.ok }}" }),
    );
    b.node(
        "up_msg",
        "data.transform",
        "Up",
        (5.0, 0.3),
        json!({ "template": "UP: {{ nodes.target.output.out }} answered {{ input.status }}" }),
    );
    b.node(
        "down_msg",
        "data.transform",
        "Down",
        (5.0, 1.7),
        json!({ "template": "DOWN: {{ nodes.target.output.out }} answered {{ input.status }}" }),
    );
    b.node(
        "status_up",
        "output.display",
        "Status",
        (6.0, 0.3),
        display("Up", "text"),
    );
    b.node(
        "status_down",
        "output.display",
        "Alert",
        (6.0, 1.7),
        display("Down", "text"),
    );
    for t in ["manual", "tick", "hook"] {
        b.wire(t, "out", "first");
    }
    b.wire("first", "out", "target");
    b.wire("target", "out", "check");
    b.wire("check", "out", "up");
    b.wire("up", "true", "up_msg");
    b.wire("up", "false", "down_msg");
    b.wire("up_msg", "out", "status_up");
    b.wire("down_msg", "out", "status_down");
    b.frame("Three ways in", "purple", &["manual", "tick", "hook"]);
    b.frame("Check", "blue", &["first", "target", "check"]);
    b.frame(
        "Report",
        "green",
        &["up", "up_msg", "down_msg", "status_up", "status_down"],
    );
    b.build("showcase-uptime", "Uptime check (3 triggers)")
}

fn all() -> Vec<Workflow> {
    vec![order_intake(), hn_digest(), inbox_watcher(), uptime()]
}

fn app_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    home.join("Library/Application Support").join(APP_ID)
}

fn inbox_dir() -> PathBuf {
    flow_trigger::expand_home(INBOX)
}

/// Adds the workflows to the app's database (frames included).
fn save(path: &std::path::Path) {
    let store = flow_store::Store::open(path).expect("open the app's database");
    for wf in all() {
        let mut saved = store.create(&wf.name).expect("create workflow");
        saved.nodes = wf.nodes;
        saved.edges = wf.edges;
        saved.frames = wf.frames;
        store.save(&saved).expect("save workflow");
        println!("saved “{}” (id {})", saved.name, saved.id);
    }
    println!("into {}; reopen Minicoder to see them", path.display());
}

struct Print;

impl TriggerHost for Print {
    fn run_finished(&self, r: &RunRecord) {
        let t = r.trigger.as_ref().map(|t| t.detail.as_str()).unwrap_or("-");
        println!(
            "\n▶ {} · {t} · {:?} in {} ms",
            r.workflow.name, r.status, r.duration_ms
        );
        for n in &r.workflow.nodes {
            let Some(trace) = r.nodes.get(&n.id) else {
                continue;
            };
            if let Some(shown) = trace.outputs.as_ref().and_then(|o| o.get("display")) {
                println!(
                    "  {}: {}",
                    shown["title"].as_str().unwrap_or(""),
                    shown["value"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| shown["value"].to_string())
                );
            }
            if let Some(e) = &trace.error {
                println!("  {} failed: {e}", n.id);
            }
        }
        if let Some(e) = &r.error {
            println!("  error: {e}");
        }
    }

    fn status_changed(&self, s: &WorkflowTriggers) {
        for t in s.triggers.iter().filter(|t| t.error.is_some()) {
            println!("! {}: {}", t.name, t.error.as_deref().unwrap_or(""));
        }
    }
}

async fn serve(port: u16) {
    std::fs::create_dir_all(inbox_dir()).expect("create the inbox folder");
    let hub = TriggerHub::new(
        Engine::builtin(),
        Arc::new(Print),
        TriggerSettings { webhook_port: port },
    );
    let mut summary: HashMap<String, Vec<String>> = HashMap::new();
    for wf in all() {
        let status = hub
            .enable(wf.clone(), &[])
            .await
            .unwrap_or_else(|e| panic!("{}: {e}", wf.name));
        for t in status.triggers {
            let what = t.url.or(t.folder).unwrap_or_else(|| {
                t.next_runs
                    .first()
                    .map(|ms| {
                        format!(
                            "next at {}",
                            chrono::DateTime::from_timestamp_millis(*ms)
                                .unwrap()
                                .with_timezone(&chrono::Local)
                                .format("%H:%M")
                        )
                    })
                    .unwrap_or_default()
            });
            summary
                .entry(wf.name.clone())
                .or_default()
                .push(format!("{} → {what}", t.name));
        }
    }
    for (name, lines) in &summary {
        println!("{name}\n  {}", lines.join("\n  "));
    }
    println!("\nServing; Ctrl-C to stop.");
    tokio::signal::ctrl_c().await.ok();
    hub.shutdown().await;
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::to_string(&all()).expect("json"));
        return;
    }
    if args.iter().any(|a| a == "--save") {
        let db = value("--db")
            .map(PathBuf::from)
            .unwrap_or_else(|| app_dir().join("minicoder.db"));
        save(&db);
    }
    if args.iter().any(|a| a == "--serve") {
        let port = value("--port").and_then(|p| p.parse().ok()).unwrap_or(8787);
        serve(port).await;
    }
    if !args.iter().any(|a| a == "--save" || a == "--serve") {
        for wf in all() {
            let check = Engine::builtin().check(&wf);
            println!(
                "{}: {} nodes, {} frames, {}",
                wf.name,
                wf.nodes.len(),
                wf.frames.len(),
                match check {
                    Ok(()) => "valid".to_string(),
                    Err(e) => format!("INVALID: {e}"),
                }
            );
        }
        println!("\n--save adds them to the app; --serve runs them on a trigger hub.");
    }
}
