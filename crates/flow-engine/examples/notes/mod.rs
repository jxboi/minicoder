//! Notes Q&A (docs/PHASE-6-WORKFLOWS.md): three workflows that answer
//! questions from a folder of notes. Shared by the `notes_qa` example and
//! the test that runs it offline.
//!
//! - **Index notes**: Manual → Parse document (the folder) → Index.
//! - **Keep notes fresh**: File watcher → Transform (the batch's events) →
//!   Loop → Switch on kind: deletions leave the index, everything else is
//!   parsed and re-indexed.
//! - **Ask my notes**: Manual (question) → Retrieve → Prompt → Display,
//!   plus the matches as a table.

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use flow_ai::testing::{HashEmbedder, Scripted};
use flow_ai::{AiError, ChatRequest, ChatResponse, Embedding, OnDelta, Provider, ProviderKind};
use flow_core::{Edge, Node, Position, Workflow};
use flow_engine::{Engine, RunEvent, RunOptions};
use flow_nodes::{FsPolicy, NodeDeps, Registry, VectorStore};
use serde_json::{Value, json};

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

fn workflow(id: &str, name: &str, nodes: Vec<Node>, edges: Vec<Edge>) -> Workflow {
    Workflow {
        id: id.into(),
        name: name.into(),
        frames: Vec::new(),
        nodes,
        edges,
    }
}

/// The embedding model every node uses. The offline harness embeds with
/// [`HashEmbedder`] whatever the name; in the app, pick a real one.
pub const MODEL: &str = "nomic-embed-text";

/// Three notes, one fact each, in `notes/` under `folder`.
pub fn seed(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder.join("notes/home"))?;
    std::fs::write(
        folder.join("notes/garden.md"),
        "# Garden\n\nTomatoes need full sun and deep watering twice a week.\n\nPrune the roses in late winter.",
    )?;
    std::fs::write(
        folder.join("notes/bikes.md"),
        "# Bikes\n\nPump road bike tyres to 80 psi before long rides.",
    )?;
    std::fs::write(
        folder.join("notes/home/wifi.txt"),
        "The guest wifi password is on the fridge, next to the router manual.",
    )
}

/// Manual → Parse document (the whole folder) → Index.
pub fn index_notes() -> Workflow {
    workflow(
        "phase6-index-notes",
        "Index notes",
        vec![
            node(
                "start",
                "trigger.manual",
                "Index",
                (40.0, 200.0),
                json!({ "fields": [{ "name": "folder", "type": "text", "value": "notes" }] }),
            ),
            node(
                "parse",
                "data.parse",
                "Read the folder",
                (320.0, 200.0),
                json!({ "path": "{{ input.folder }}" }),
            ),
            node(
                "index",
                "data.index",
                "Index notes",
                (600.0, 200.0),
                json!({ "collection": "notes", "model": MODEL }),
            ),
        ],
        vec![edge("start", "out", "parse"), edge("parse", "out", "index")],
    )
}

/// File watcher → the batch's events → Loop → Switch on kind.
pub fn keep_fresh() -> Workflow {
    workflow(
        "phase6-keep-notes-fresh",
        "Keep notes fresh",
        vec![
            node(
                "watch",
                "trigger.file_watch",
                "Notes change",
                (40.0, 200.0),
                json!({
                    "folder": "~/Minicoder/notes",
                    "pattern": "",
                    "recursive": true,
                    "onCreate": true,
                    "onModify": true,
                    "onDelete": true,
                    "debounceMs": 1000,
                }),
            ),
            node(
                "changes",
                "data.transform",
                "Each change",
                (320.0, 200.0),
                json!({ "template": "{{ input.events }}" }),
            ),
            node(
                "each",
                "logic.loop",
                "For each file",
                (600.0, 200.0),
                json!({ "concurrency": 1 }),
            ),
            node(
                "route",
                "logic.switch",
                "Removed?",
                (880.0, 200.0),
                json!({ "value": "{{ input.kind }}", "cases": ["delete"] }),
            ),
            node(
                "forget",
                "data.index",
                "Drop from index",
                (1160.0, 100.0),
                json!({ "collection": "notes", "mode": "remove", "source": "{{ item.path }}", "model": MODEL }),
            ),
            node(
                "reparse",
                "data.parse",
                "Read the file",
                (1160.0, 300.0),
                json!({ "path": "{{ item.path }}" }),
            ),
            node(
                "reindex",
                "data.index",
                "Re-index",
                (1440.0, 300.0),
                json!({ "collection": "notes", "source": "{{ item.path }}", "model": MODEL }),
            ),
        ],
        vec![
            edge("watch", "out", "changes"),
            edge("changes", "out", "each"),
            edge("each", "item", "route"),
            edge("route", "case:delete", "forget"),
            edge("route", "default", "reparse"),
            edge("reparse", "out", "reindex"),
        ],
    )
}

/// Manual (question) → Retrieve → Prompt → Display; the matches also go
/// to a table.
pub fn ask() -> Workflow {
    workflow(
        "phase6-ask-notes",
        "Ask my notes",
        vec![
            node(
                "start",
                "trigger.manual",
                "Question",
                (40.0, 200.0),
                json!({ "fields": [{ "name": "question", "type": "text", "value": "How hard should I pump my bike tyres?" }] }),
            ),
            node(
                "retrieve",
                "data.retrieve",
                "Find notes",
                (320.0, 200.0),
                json!({ "collection": "notes", "query": "{{ input.question }}", "model": MODEL, "topK": 2 }),
            ),
            node(
                "answer",
                "ai.prompt",
                "Answer",
                (600.0, 120.0),
                json!({
                    "system": "Answer only from the notes. Name the note you used. If they don't say, say so.",
                    "prompt": "Notes:\n{{ nodes.retrieve.output.context }}\n\nQuestion: {{ nodes.start.output.out.question }}",
                }),
            ),
            node(
                "show",
                "output.display",
                "Answer",
                (880.0, 120.0),
                json!({ "title": "Answer", "format": "text" }),
            ),
            node(
                "sources",
                "output.display",
                "Matches",
                (600.0, 320.0),
                json!({ "title": "Matching notes", "format": "table" }),
            ),
        ],
        vec![
            edge("start", "out", "retrieve"),
            edge("retrieve", "context", "answer"),
            edge("answer", "out", "show"),
            edge("retrieve", "out", "sources"),
        ],
    )
}

/// Embeds with [`HashEmbedder`] and answers chat with scripted replies:
/// no keys, no network.
pub struct Offline {
    pub replies: Scripted,
}

#[async_trait]
impl Provider for Offline {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Ollama
    }

    async fn chat(
        &self,
        req: &ChatRequest,
        on_delta: OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        self.replies.chat(req, on_delta).await
    }

    async fn embed(&self, model: &str, input: &str) -> Result<Embedding, AiError> {
        HashEmbedder.embed(model, input).await
    }
}

/// An engine whose file nodes are confined to `folder`, whose vectors go
/// to `vectors`, and whose model is `provider`.
pub fn engine(folder: &Path, vectors: Arc<dyn VectorStore>, provider: Arc<dyn Provider>) -> Engine {
    let deps = NodeDeps::new(Arc::new(flow_ai::Ai::with_provider(provider)))
        .with_fs(FsPolicy::sandbox(folder))
        .with_vectors(vectors);
    Engine::new(Arc::new(Registry::with_deps(&deps)))
}

/// Runs `wf` once with `input`, started by `trigger` when given, and
/// returns its events.
pub async fn run(
    engine: &Engine,
    wf: &Workflow,
    input: Value,
    trigger: Option<&str>,
) -> Vec<RunEvent> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let options = RunOptions {
        trigger: trigger.map(str::to_string),
        ..Default::default()
    };
    let handle = engine
        .start_with(
            wf,
            input,
            options,
            Arc::new(move |e| sink.lock().unwrap().push(e)),
        )
        .unwrap_or_else(|e| panic!("{} is invalid: {e}", wf.name));
    handle.wait().await;
    events.lock().unwrap().clone()
}

/// What node `id` put on `port` (its last value, for a node in a loop),
/// from a run's events.
pub fn output(events: &[RunEvent], id: &str, port: &str) -> Option<Value> {
    events.iter().rev().find_map(|e| match e {
        RunEvent::NodeOutput { node, outputs, .. } if node == id => outputs.get(port).cloned(),
        _ => None,
    })
}

/// Every error a run reported, as `node: message`.
pub fn errors(events: &[RunEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            RunEvent::NodeError { node, message, .. } => Some(format!("{node}: {message}")),
            _ => None,
        })
        .collect()
}
