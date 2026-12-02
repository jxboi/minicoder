//! Runs the Phase 6 example workflows offline (deterministic embeddings,
//! scripted answers, a temporary folder), so docs/PHASE-6-WORKFLOWS.md
//! stays true.

#[path = "../examples/notes/mod.rs"]
mod notes;

use std::sync::Arc;

use flow_ai::testing::Scripted;
use flow_core::run::RunStatus;
use flow_engine::RunEvent;
use flow_nodes::{MemoryVectors, VectorStore};
use serde_json::{Value, json};

struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn succeeded(events: &[RunEvent]) {
    let status = events.iter().find_map(|e| match e {
        RunEvent::RunFinished { status, .. } => Some(*status),
        _ => None,
    });
    assert_eq!(
        status,
        Some(RunStatus::Succeeded),
        "{:?}",
        notes::errors(events)
    );
}

fn sources(hits: &Value) -> Vec<String> {
    hits.as_array()
        .unwrap()
        .iter()
        .map(|h| {
            let s = h["source"].as_str().unwrap();
            s.rsplit('/').next().unwrap().to_string()
        })
        .collect()
}

#[tokio::test]
async fn notes_are_indexed_retrieved_and_kept_fresh() {
    let dir =
        TempDir(std::env::temp_dir().join(format!("minicoder-notes-qa-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    notes::seed(&dir.0).unwrap();
    let vectors: Arc<dyn VectorStore> = Arc::new(MemoryVectors::default());
    let provider = Arc::new(notes::Offline {
        replies: Scripted::new()
            .text("Pump them to 80 psi (bikes.md).")
            .text("The notes don't say."),
    });
    let engine = notes::engine(&dir.0, vectors.clone(), provider.clone());

    // Index the folder.
    let events = notes::run(&engine, &notes::index_notes(), json!({}), None).await;
    succeeded(&events);
    let indexed = notes::output(&events, "index", "out").unwrap();
    assert_eq!(indexed["chunks"], json!(3), "{indexed}");

    // Ask: the bike note comes first and reaches the prompt.
    let question = json!({ "question": "How hard should I pump my bike tyres?" });
    let events = notes::run(&engine, &notes::ask(), question, None).await;
    succeeded(&events);
    let hits = notes::output(&events, "retrieve", "out").unwrap();
    assert_eq!(sources(&hits)[0], "bikes.md", "{hits}");
    assert!(hits[0]["text"].as_str().unwrap().contains("80 psi"));
    let prompt = &provider.replies.requests()[0].messages[0];
    assert!(prompt.text().contains("80 psi"), "{prompt:?}");
    let shown = notes::output(&events, "show", "display").unwrap();
    assert_eq!(shown["value"], json!("Pump them to 80 psi (bikes.md)."));
    let table = notes::output(&events, "sources", "display").unwrap();
    assert_eq!(table["format"], json!("table"));

    // A note changes and another is removed: the watcher's batch updates
    // the index.
    let garden = dir.0.join("notes/garden.md");
    std::fs::write(
        &garden,
        "# Garden\n\nTomatoes prefer afternoon shade in hot summers.",
    )
    .unwrap();
    let bikes = dir.0.join("notes/bikes.md");
    std::fs::remove_file(&bikes).unwrap();
    let change = |path: &std::path::Path, kind| flow_nodes::nodes::FileChange {
        path: path.display().to_string(),
        name: path.file_name().unwrap().to_string_lossy().into(),
        kind,
    };
    let event = flow_nodes::nodes::file_event(
        &dir.0.join("notes").display().to_string(),
        &[change(&garden, "modify"), change(&bikes, "delete")],
    );
    let events = notes::run(&engine, &notes::keep_fresh(), event, Some("watch")).await;
    succeeded(&events);

    let probe = |q: &str| {
        let vectors = vectors.clone();
        let q = flow_ai::testing::HashEmbedder::vector(q)
            .into_iter()
            .map(|x| x as f32)
            .collect::<Vec<_>>();
        move || vectors.search("notes", &q, 5).unwrap()
    };
    let hits = probe("tomatoes shade")();
    assert!(hits[0].text.contains("afternoon shade"), "{hits:?}");
    assert!(
        !hits.iter().any(|h| h.source.ends_with("bikes.md")),
        "{hits:?}"
    );
    assert_eq!(hits.len(), 2, "garden.md and wifi.txt are left: {hits:?}");
}
