//! Shared by the example workflows: the app's AI settings, connections
//! from the environment, saving into the app's database, and printing a
//! run's events.

use std::path::PathBuf;
use std::sync::Arc;

use flow_ai::{Ai, AiSettings, MemoryKeys, ProviderKind, SecretStore};
use flow_core::{Connection, ConnectionKind, Edge, Node, Position, Workflow};
use flow_engine::{Engine, RunEvent};
use flow_nodes::{NodeDeps, Registry, Secrets};
use serde_json::Value;

const APP_ID: &str = "dev.minicoder.desktop";

pub struct Args(Vec<String>);

impl Args {
    pub fn parse() -> Self {
        Self(std::env::args().skip(1).collect())
    }

    pub fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|a| a == name)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        let i = self.0.iter().position(|a| a == name)?;
        self.0.get(i + 1).map(String::as_str)
    }
}

pub fn node(id: &str, kind: &str, label: &str, (x, y): (f64, f64), config: Value) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        label: Some(label.into()),
        position: Position { x, y },
        config,
        pinned: None,
    }
}

pub fn edge(source: &str, source_port: &str, target: &str) -> Edge {
    Edge {
        id: format!("{source}.{source_port}-{target}"),
        source: source.into(),
        source_port: source_port.into(),
        target: target.into(),
        target_port: "in".into(),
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

/// The app's provider settings, with keys from `OPENROUTER_API_KEY`,
/// `ANTHROPIC_API_KEY` or `OPENAI_API_KEY` (the app's own keys live in the
/// keychain, which another binary can't read without a prompt).
pub fn real_ai() -> Ai {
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

/// Whether a `github` connection exists for this run: set `GITHUB_TOKEN`.
/// In the app, add a `github` connection in Settings → Connections instead.
pub fn has_github() -> bool {
    std::env::var("GITHUB_TOKEN").is_ok_and(|t| !t.is_empty())
}

/// Connections for examples, standing in for the app's: `github` (a bearer
/// token for api.github.com) when `GITHUB_TOKEN` is set. Workflows name the
/// connection; the token never enters their graph.
fn secrets() -> Secrets {
    let keys = MemoryKeys::default();
    let mut connections = Vec::new();
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        connections.push(Connection {
            id: "github".into(),
            name: "github".into(),
            kind: ConnectionKind::Bearer,
            header: None,
            host_allowlist: vec!["api.github.com".into()],
        });
        keys.set_secret("github", &token).expect("in-memory secret");
    }
    Secrets::new(Arc::new(connections), Arc::new(keys))
}

/// Adds `wf` to the app's database as a new workflow; reopen the app to see it.
pub fn save_to_app(wf: &Workflow) {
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

/// Runs `wf`, printing node results, errors and logs, plus the outputs of
/// the nodes in `show`.
pub async fn run(wf: &Workflow, ai: Ai, show: &'static [&'static str]) {
    let deps = NodeDeps::new(Arc::new(ai)).with_secrets(secrets());
    let engine = Engine::new(Arc::new(Registry::with_deps(&deps)));
    let started = std::time::Instant::now();
    let handle = engine
        .start(
            wf,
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
                    } if show.contains(&node.as_str()) => {
                        let full = serde_json::to_string(outputs).unwrap();
                        let mut v: String = full.chars().take(600).collect();
                        if v.len() < full.len() {
                            v.push('…');
                        }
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
