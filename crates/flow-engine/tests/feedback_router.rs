//! Runs the Phase 1 example workflow offline, so docs/PHASE-1-WORKFLOWS.md
//! stays true.

#[path = "../examples/feedback/mod.rs"]
mod feedback;

use std::sync::Arc;

use flow_core::run::{NodeStatus, RunStatus};
use flow_engine::RunEvent;
use serde_json::{Value, json};

struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn status(events: &[RunEvent], id: &str) -> Option<NodeStatus> {
    events.iter().find_map(|e| match e {
        RunEvent::NodeFinished { node, status, .. } if node == id => Some(*status),
        _ => None,
    })
}

fn run_status(events: &[RunEvent]) -> RunStatus {
    events
        .iter()
        .find_map(|e| match e {
            RunEvent::RunFinished { status, .. } => Some(*status),
            _ => None,
        })
        .expect("run finished")
}

#[tokio::test]
async fn feedback_router_routes_each_kind() {
    let dir = TempDir(
        std::env::temp_dir().join(format!("minicoder-feedback-router-{}", std::process::id())),
    );
    std::fs::create_dir_all(&dir.0).unwrap();
    feedback::seed(&dir.0).unwrap();
    let notes = Arc::new(feedback::Collected::default());
    let engine = feedback::engine(&dir.0, notes.clone());

    let bug = json!({ "kind": "bug", "message": "Export crashes", "from": "sam@example.com" });
    let events = feedback::run(&engine, bug).await;
    assert_eq!(run_status(&events), RunStatus::Succeeded, "{events:?}");
    assert_eq!(status(&events, "bugs"), Some(NodeStatus::Done));
    assert_eq!(status(&events, "ideas"), Some(NodeStatus::Skipped));
    assert_eq!(status(&events, "ping"), Some(NodeStatus::Skipped));

    let idea = json!({ "kind": "idea", "message": "Dark mode", "from": "ana@example.com" });
    let events = feedback::run(&engine, idea).await;
    assert_eq!(status(&events, "ideas"), Some(NodeStatus::Done));
    assert_eq!(status(&events, "bugs"), Some(NodeStatus::Skipped));

    let question = json!({ "kind": "question", "message": "Hourly?", "from": "lee@example.com" });
    let events = feedback::run(&engine, question).await;
    assert_eq!(status(&events, "ping"), Some(NodeStatus::Done));

    let bugs = std::fs::read_to_string(dir.0.join("feedback/bugs.jsonl")).unwrap();
    let lines: Vec<Value> = bugs
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        lines,
        [
            json!({ "kind": "bug", "message": "Export crashes", "from": "sam@example.com", "owner": "platform team" })
        ]
    );
    let ideas = std::fs::read_to_string(dir.0.join("feedback/ideas.md")).unwrap();
    assert_eq!(
        ideas,
        "- Dark mode (ana@example.com, for the product team)\n"
    );
    assert_eq!(
        notes.0.lock().unwrap().as_slice(),
        [(
            "Unrouted feedback (question)".to_string(),
            "lee@example.com: Hourly?".to_string()
        )]
    );
}
