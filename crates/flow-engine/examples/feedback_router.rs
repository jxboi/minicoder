//! Feedback Router: the Phase 1 nodes (Switch, Read file, Write file,
//! Notify) in one offline workflow. See docs/PHASE-1-WORKFLOWS.md.
//!
//! ```sh
//! cargo run -p flow-engine --example feedback_router -- "$(mktemp -d)"
//! ```
//!
//! Runs a bug, an idea and a question through the workflow inside the given
//! folder, then prints the files it wrote and the notification it raised.

mod feedback;

use std::sync::Arc;

use flow_engine::RunEvent;
use serde_json::json;

#[tokio::main]
async fn main() {
    let Some(folder) = std::env::args().nth(1) else {
        eprintln!("usage: feedback_router <empty folder>");
        std::process::exit(2);
    };
    let folder = std::path::PathBuf::from(folder);
    feedback::seed(&folder).expect("write owners.json");
    let notes = Arc::new(feedback::Collected::default());
    let engine = feedback::engine(&folder, notes.clone());

    for (kind, message, from) in [
        (
            "bug",
            "Export crashes on files over 2 GB",
            "sam@example.com",
        ),
        ("idea", "Dark mode for the Preview page", "ana@example.com"),
        (
            "question",
            "Can runs be scheduled hourly?",
            "lee@example.com",
        ),
    ] {
        let events = feedback::run(
            &engine,
            json!({ "kind": kind, "message": message, "from": from }),
        )
        .await;
        for e in &events {
            match e {
                RunEvent::NodeFinished { node, status, .. } => {
                    println!("{kind:>8}  {node:<10} {status:?}")
                }
                RunEvent::NodeError { node, message, .. } => {
                    println!("{kind:>8}  {node:<10} ERROR: {message}")
                }
                RunEvent::RunFinished { status, .. } => println!("{kind:>8}  run {status:?}\n"),
                _ => {}
            }
        }
    }

    for file in ["feedback/bugs.jsonl", "feedback/ideas.md"] {
        let text = std::fs::read_to_string(folder.join(file)).unwrap_or_default();
        println!("── {file}\n{text}");
    }
    for (title, body) in notes.0.lock().unwrap().iter() {
        println!("── notification\n{title}\n{body}");
    }
}
