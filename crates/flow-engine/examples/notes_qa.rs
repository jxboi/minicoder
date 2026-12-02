//! Notes Q&A: index a folder of notes, ask a question, then keep the index
//! fresh as files change. Offline: embeddings come from a word-hashing
//! stand-in and the answer is scripted. See docs/PHASE-6-WORKFLOWS.md.
//!
//! ```sh
//! cargo run -p flow-engine --example notes_qa -- "$(mktemp -d)"
//! ```

mod notes;

use std::sync::Arc;

use flow_ai::testing::Scripted;
use flow_nodes::{MemoryVectors, VectorStore};
use serde_json::{Value, json};

fn show(title: &str, value: Option<Value>) {
    let value = value.unwrap_or(Value::Null);
    let text = match &value {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    println!("── {title}\n{text}\n");
}

#[tokio::main]
async fn main() {
    let Some(folder) = std::env::args().nth(1) else {
        eprintln!("usage: notes_qa <empty folder>");
        std::process::exit(2);
    };
    let folder = std::path::PathBuf::from(folder);
    notes::seed(&folder).expect("write the notes");
    let vectors: Arc<dyn VectorStore> = Arc::new(MemoryVectors::default());
    let provider = Arc::new(notes::Offline {
        replies: Scripted::new().text("Pump them to 80 psi before long rides (bikes.md)."),
    });
    let engine = notes::engine(&folder, vectors.clone(), provider);

    let events = notes::run(&engine, &notes::index_notes(), json!({}), None).await;
    show("Index notes", notes::output(&events, "index", "out"));

    let question = json!({ "question": "How hard should I pump my bike tyres?" });
    let events = notes::run(&engine, &notes::ask(), question, None).await;
    show("Matching notes", notes::output(&events, "retrieve", "out"));
    show("Answer", notes::output(&events, "answer", "out"));

    // Edit one note and delete another, as the file watcher would report.
    let garden = folder.join("notes/garden.md");
    std::fs::write(
        &garden,
        "# Garden\n\nTomatoes prefer afternoon shade in hot summers.",
    )
    .expect("edit garden.md");
    let bikes = folder.join("notes/bikes.md");
    std::fs::remove_file(&bikes).expect("delete bikes.md");
    let change = |path: &std::path::Path, kind| flow_nodes::nodes::FileChange {
        path: path.display().to_string(),
        name: path.file_name().unwrap().to_string_lossy().into(),
        kind,
    };
    let event = flow_nodes::nodes::file_event(
        &folder.join("notes").display().to_string(),
        &[change(&garden, "modify"), change(&bikes, "delete")],
    );
    let events = notes::run(&engine, &notes::keep_fresh(), event, Some("watch")).await;
    for e in notes::errors(&events) {
        println!("error: {e}");
    }
    show("Re-indexed", notes::output(&events, "reindex", "out"));
    show("Removed", notes::output(&events, "forget", "out"));

    let query: Vec<f32> = flow_ai::testing::HashEmbedder::vector("bike tyres psi")
        .into_iter()
        .map(|x| x as f32)
        .collect();
    let left: Vec<String> = vectors
        .search("notes", &query, 10)
        .unwrap_or_default()
        .into_iter()
        .map(|h| format!("{} #{}", h.source, h.seq))
        .collect();
    show("Chunks left", Some(json!(left)));
}
