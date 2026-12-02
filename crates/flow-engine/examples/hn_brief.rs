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

mod common;

use std::sync::Arc;

use common::{Args, edge, node, real_ai, run, save_to_app};
use flow_ai::Ai;
use flow_ai::testing::Scripted;
use flow_core::Workflow;
use serde_json::json;

const LABELS: [&str; 5] = ["ai", "programming", "business", "science", "other"];

fn workflow(count: u32) -> Workflow {
    let hn = "https://hacker-news.firebaseio.com/v0";
    Workflow {
        id: "hn-brief".into(),
        name: "HN Morning Brief".into(),
        frames: Vec::new(),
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

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let count: u32 = args
        .value("--count")
        .and_then(|n| n.parse().ok())
        .unwrap_or(10);
    let wf = workflow(count);
    if args.flag("--save") {
        save_to_app(&wf);
    }
    let ai = if args.flag("--fake") {
        fake_ai(count)
    } else {
        real_ai()
    };
    run(&wf, ai, &["topic", "brief", "show"]).await;
}
