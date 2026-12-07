//! The SQLite store, shared by the app's adapters (desktop commands, the
//! CLI) and the run history.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use flow_core::Workflow;
use flow_core::run::RunRecord;
use flow_runtime::{RunHistory, WorkflowSource};
use flow_store::Store;

use flow_core::Connection;
use flow_nodes::ConnectionBook;

/// Store errors as plain messages, for the adapters to show.
pub type AppResult<T> = Result<T, String>;

#[derive(Clone)]
pub struct Db {
    store: Arc<Mutex<Store>>,
    /// Checkpoints held by unfinished runs: (workflow, node) → run. Only
    /// this process's runs; a run cut off with the process lets go with it.
    holds: Arc<Mutex<HashMap<(String, String), String>>>,
}

impl Db {
    pub fn new(store: Store) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            holds: Arc::default(),
        }
    }

    /// Runs `f` on the calling thread. For tests and for callers that are
    /// already off the async workers.
    pub fn with<T>(&self, f: impl FnOnce(&Store) -> flow_store::Result<T>) -> AppResult<T> {
        let store = self.store.lock().map_err(|e| e.to_string())?;
        f(&store).map_err(|e| e.to_string())
    }

    /// Runs `f` on a blocking thread, so SQLite never stalls the async
    /// workers (or, for sync callers, the main thread).
    pub async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> flow_store::Result<T> + Send + 'static,
    ) -> AppResult<T> {
        let db = self.clone();
        tokio::task::spawn_blocking(move || db.with(f))
            .await
            .map_err(|e| e.to_string())?
    }
}

/// Finished runs go to the store. The runtime saves from inside the run's
/// event sink (so the UI hears `runFinished` only once the run is saved);
/// a single-row insert is short enough to do there.
impl RunHistory for Db {
    fn save_run(&self, record: &RunRecord) {
        let saved = self.with(|s| {
            let advances = advances(record);
            let proposals = proposals(record);
            let faults = faults(s, record)?;
            let marks = marks(record);
            let pages = pages(record);
            if (advances.is_empty()
                && proposals.is_empty()
                && faults.is_empty()
                && marks.is_empty()
                && pages.is_empty())
                || !s.is_routine_run(&record.id)?
            {
                return s.save_run(record);
            }
            let moved =
                s.save_run_digest(record, &advances, &proposals, &faults, &marks, &pages)?;
            for (a, moved) in advances.iter().zip(moved) {
                if !moved {
                    eprintln!(
                        "run {}: “{}” compared with baseline version {}, which a newer digest has replaced; it stays",
                        record.id, a.node_id, a.based_on
                    );
                }
            }
            Ok(())
        });
        if let Err(e) = saved {
            eprintln!("couldn't save run {}: {e}", record.id);
        }
        // Saved with what it committed (or not running any more): the next
        // run of the routine may start from there.
        if record.status != flow_core::run::RunStatus::Running {
            if let Ok(mut holds) = self.holds.lock() {
                holds.retain(|_, run| *run != record.id);
            }
        }
    }

    fn load_run(&self, id: &str) -> Option<RunRecord> {
        self.with(|s| s.load_run(id)).ok()
    }

    fn unfinished_runs(&self) -> Vec<RunRecord> {
        self.with(|s| s.unfinished_runs()).unwrap_or_else(|e| {
            eprintln!("couldn't read unfinished runs: {e}");
            Vec::new()
        })
    }
}

/// Call workflow nodes load saved workflows from here: by id, else by
/// exact name.
#[async_trait::async_trait]
impl WorkflowSource for Db {
    async fn load(&self, workflow: &str) -> Result<Workflow, String> {
        let key = workflow.to_string();
        self.call(move |s| {
            if let Ok(wf) = s.load(&key) {
                return Ok(Some(wf));
            }
            match s.list()?.into_iter().find(|w| w.name == key) {
                Some(found) => s.load(&found.id).map(Some),
                None => Ok(None),
            }
        })
        .await?
        .ok_or_else(|| format!("there's no saved workflow “{workflow}”"))
    }
}

/// Executors look connections up in the store, by name.
impl ConnectionBook for Db {
    fn find(&self, name: &str) -> Result<Option<Connection>, String> {
        self.with(|s| s.connection_by_name(name))
    }
}

/// The retrieval nodes keep their collections in the store.
impl flow_nodes::VectorStore for Db {
    fn replace(
        &self,
        collection: &str,
        source: &str,
        model: &str,
        chunks: Vec<flow_core::vector::VectorChunk>,
    ) -> Result<(), String> {
        self.with(|s| s.vectors_replace(collection, source, model, &chunks))
    }

    fn remove(&self, collection: &str, source: &str) -> Result<usize, String> {
        self.with(|s| s.vectors_remove(collection, source))
    }

    fn search(
        &self,
        collection: &str,
        query: &[f32],
        k: usize,
    ) -> Result<Vec<flow_core::vector::VectorHit>, String> {
        self.with(|s| s.vectors_search(collection, query, k))
    }
}

/// Memory nodes keep their values in the store.
impl flow_nodes::KvStore for Db {
    fn get(&self, scope: &str, key: &str) -> Result<Option<serde_json::Value>, String> {
        self.with(|s| s.kv_get(scope, key))
    }

    fn set(&self, scope: &str, key: &str, value: &serde_json::Value) -> Result<(), String> {
        self.with(|s| s.kv_set(scope, key, value))
    }
}

/// The digest baselines a finished run moves (docs/GITHUB-ISSUES-DIGEST-PLAN.md,
/// Phase 3): one per **List GitHub issues** node that compared changes and
/// proposed a next baseline, and only when the whole run succeeded, so the
/// digest was delivered. The caller applies them only to runs the
/// background runner dispatched, in the transaction that saves the run.
/// What a finished run says about its connections (Phase 2 of
/// docs/ROUTINE-INBOX-PLAN.md): why it failed, when a person can fix it,
/// and which connections its steps used successfully.
fn faults(s: &Store, record: &RunRecord) -> flow_store::Result<flow_store::failures::RunFaults> {
    use flow_core::run::{NodeStatus, RunStatus};
    let mut out = flow_store::failures::RunFaults::default();
    if !matches!(record.status, RunStatus::Succeeded | RunStatus::Failed) {
        return Ok(out);
    }
    if record.status == RunStatus::Failed {
        for trace in record.nodes.values() {
            if let Some(f) = &trace.fault {
                let fault = (f.reason.clone(), f.connection.clone());
                if !out.faults.contains(&fault) {
                    out.faults.push(fault);
                }
            }
        }
    }
    for n in &record.workflow.nodes {
        let Some(name) = n.config.get("connection").and_then(|v| v.as_str()) else {
            continue;
        };
        // Done, and really executed: pinned or reused outputs prove nothing.
        match record.nodes.get(&n.id) {
            Some(t) if t.status == NodeStatus::Done && t.origin.is_none() => {}
            _ => continue,
        }
        if let Some(c) = s.connection_by_name(name)? {
            if !out.used.contains(&c.id) && !out.faults.iter().any(|(_, id)| *id == c.id) {
                out.used.push(c.id);
            }
        }
    }
    Ok(out)
}

/// The conversations a succeeded run's **What needs a reply?** steps
/// marked (Phase 3a of docs/EMAIL-CONNECTOR-PLAN.md), for the Inbox's
/// review items. Only steps that really ran: pinned or reused outputs
/// would mark old mail again.
fn marks(record: &RunRecord) -> Vec<flow_store::replies::NewMark> {
    use flow_core::run::{NodeStatus, RunStatus};
    if record.status != RunStatus::Succeeded {
        return Vec::new();
    }
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let mut out = Vec::new();
    for n in &record.workflow.nodes {
        if !crate::routines::MAIL_KINDS.contains(&n.kind.as_str()) || n.config["replies"] != true {
            continue;
        }
        let Some(trace) = record.nodes.get(&n.id) else {
            continue;
        };
        if trace.status != NodeStatus::Done || trace.origin.is_some() {
            continue;
        }
        let Some(items) = trace
            .outputs
            .as_ref()
            .and_then(|o| o.get("out"))
            .and_then(|o| o["replies"]["items"].as_array())
        else {
            continue;
        };
        for i in items {
            let (Some(conversation), Some(message)) =
                (i["conversationId"].as_str(), i["messageId"].as_str())
            else {
                continue;
            };
            out.push(flow_store::replies::NewMark {
                node_id: n.id.clone(),
                conversation_id: conversation.to_string(),
                message_id: message.to_string(),
                received: text(&i["received"]),
                subject: text(&i["subject"]),
                from_name: text(&i["from"]["name"]),
                from_address: text(&i["from"]["address"]),
                link: i["link"].as_str().map(str::to_string),
                question: text(&i["question"]),
                quote: text(&i["quote"]),
            });
        }
    }
    out
}

/// The pages a succeeded run's **Read Notion database** steps flagged
/// with **Flag when…** rules (Phase 3 of docs/NOTION-CONNECTOR-PLAN.md),
/// and the pages they listed as gone, for the Inbox's review items. Only
/// steps that really ran, with rules in the run's own config: a page's
/// text can't add a rule or name another page. The store records them only
/// if the step's checkpoint moves.
fn pages(record: &RunRecord) -> flow_store::page_items::RunPages {
    use flow_core::run::{NodeStatus, RunStatus};
    use flow_nodes::nodes::notion;
    let mut out = flow_store::page_items::RunPages::default();
    if record.status != RunStatus::Succeeded {
        return out;
    }
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    for n in &record.workflow.nodes {
        if n.kind != notion::KIND {
            continue;
        }
        let Ok(b) = notion::binding(&n.config) else {
            continue;
        };
        if !b.catch_up || b.rules.is_empty() {
            continue;
        }
        let Some(trace) = record.nodes.get(&n.id) else {
            continue;
        };
        if trace.status != NodeStatus::Done || trace.origin.is_some() {
            continue;
        }
        let Some(o) = trace.outputs.as_ref().and_then(|o| o.get("out")) else {
            continue;
        };
        for f in o["flagged"].as_array().into_iter().flatten() {
            let Some(id) = f["id"].as_str().filter(|id| notion::valid_id(id)) else {
                continue;
            };
            let raised: Vec<flow_store::page_items::PageRaise> =
                serde_json::from_value(f["raised"].clone()).unwrap_or_default();
            if raised.is_empty() {
                continue;
            }
            out.flags.push(flow_store::page_items::NewFlag {
                node_id: n.id.clone(),
                page_id: id.to_string(),
                database: b.data_source_name.clone(),
                title: text(&f["title"]),
                url: f["url"]
                    .as_str()
                    .filter(|u| u.starts_with("https://"))
                    .map(str::to_string),
                last_edited: text(&f["lastEdited"]),
                raised,
            });
        }
        for g in o["gone"].as_array().into_iter().flatten() {
            if let Some(id) = g["id"].as_str().filter(|id| notion::valid_id(id)) {
                out.gone.push((n.id.clone(), id.to_string()));
            }
        }
    }
    out
}

fn advances(record: &RunRecord) -> Vec<flow_store::digest::Advance> {
    if record.status != flow_core::run::RunStatus::Succeeded {
        return Vec::new();
    }
    record
        .workflow
        .nodes
        .iter()
        .filter(|n| {
            n.kind == flow_nodes::nodes::github::KIND
                || n.kind == flow_nodes::nodes::notion::KIND
                || crate::routines::MAIL_KINDS.contains(&n.kind.as_str())
        })
        .filter_map(|n| {
            let trace = record.nodes.get(&n.id)?;
            if trace.status != flow_core::run::NodeStatus::Done {
                return None;
            }
            let checkpoint = &trace.outputs.as_ref()?.get("out")?["checkpoint"];
            Some(flow_store::digest::Advance {
                workflow_id: record.workflow_id.clone(),
                node_id: n.id.clone(),
                based_on: checkpoint["basedOn"].as_i64()?,
                baseline: checkpoint.get("baseline")?.clone(),
            })
        })
        .collect()
}

/// The label proposals (Phase 4) a finished run's **Suggest labels** steps
/// made with label writing on. Like baselines, they're saved only for a
/// published routine's run that succeeded, with the run.
fn proposals(record: &RunRecord) -> Vec<flow_store::labels::NewProposal> {
    if record.status != flow_core::run::RunStatus::Succeeded {
        return Vec::new();
    }
    let mut out = Vec::new();
    for n in &record.workflow.nodes {
        if n.kind != flow_nodes::nodes::issue_labels::KIND
            || !flow_nodes::nodes::issue_labels::writes(&n.config)
        {
            continue;
        }
        let Some(trace) = record.nodes.get(&n.id) else {
            continue;
        };
        if trace.status != flow_core::run::NodeStatus::Done {
            continue;
        }
        let Some(labels) = trace
            .outputs
            .as_ref()
            .and_then(|o| o.get("out"))
            .map(|o| &o["labels"])
        else {
            continue;
        };
        // The write target is the published config's, never the output's.
        let Ok((connection, repository)) = flow_nodes::nodes::github::binding(&n.config) else {
            continue;
        };
        let expires_at = labels["expiresAt"].as_i64().unwrap_or_default();
        for p in labels["proposals"].as_array().into_iter().flatten() {
            let (Some(issue_id), Some(number), Some(label)) = (
                p["issueId"].as_i64(),
                p["number"].as_i64(),
                p["label"].as_str(),
            ) else {
                continue;
            };
            let text = |k: &str| p[k].as_str().unwrap_or_default().to_string();
            out.push(flow_store::labels::NewProposal {
                workflow_id: record.workflow_id.clone(),
                node_id: n.id.clone(),
                connection: connection.clone(),
                repository: repository.clone(),
                issue_id,
                number,
                title: text("title"),
                url: text("url"),
                label: label.to_string(),
                reason: text("reason"),
                expires_at,
            });
        }
    }
    out
}

/// Checkpoints for `data.github_issues`'s changes and
/// `data.outlook_mail`'s, `data.gmail_mail`'s and `data.notion_query`'s
/// catch-up, from the store.
impl flow_nodes::checkpoints::Checkpoints for Db {
    fn load(
        &self,
        workflow_id: &str,
        node_id: &str,
    ) -> Result<Option<(i64, serde_json::Value)>, String> {
        self.with(|s| s.baseline(workflow_id, node_id))
            .map(|stored| stored.map(|b| (b.version, b.baseline)))
    }

    fn hold(&self, workflow_id: &str, node_id: &str, run_id: &str) -> bool {
        let Ok(mut holds) = self.holds.lock() else {
            return true;
        };
        let held = holds
            .entry((workflow_id.to_string(), node_id.to_string()))
            .or_insert_with(|| run_id.to_string());
        held == run_id
    }
}

#[async_trait::async_trait]
impl flow_nodes::nodes::notion::write::Journal for Db {
    async fn claim(
        &self,
        run: &str,
        node: &str,
        key: &str,
        action: serde_json::Value,
    ) -> AppResult<Option<serde_json::Value>> {
        let (run, node, key) = (run.to_string(), node.to_string(), key.to_string());
        self.call(move |store| store.claim_notion_write(&run, &node, &key, action))
            .await
    }

    async fn finish(&self, key: &str, result: serde_json::Value) -> AppResult<()> {
        let key = key.to_string();
        self.call(move |store| store.finish_notion_write(&key, result))
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use flow_ai::testing::HashEmbedder;
    use flow_core::Workflow;
    use flow_engine::{Engine, RunEvent};
    use flow_nodes::{FsPolicy, NodeDeps, Registry};
    use flow_store::Store;
    use serde_json::{Value, json};

    use super::Db;

    fn graph(nodes: Value, edges: &[(&str, &str, &str)]) -> Workflow {
        let nodes: Vec<Value> = nodes
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                json!({ "id": n[0], "kind": n[1], "position": { "x": 0.0, "y": 0.0 }, "config": n[2] })
            })
            .collect();
        let edges: Vec<Value> = edges
            .iter()
            .map(|(s, port, t)| {
                json!({ "id": format!("{s}-{t}"), "source": s, "sourcePort": port, "target": t, "targetPort": "in" })
            })
            .collect();
        serde_json::from_value(json!({ "id": "w", "name": "w", "nodes": nodes, "edges": edges }))
            .unwrap()
    }

    async fn run(engine: &Engine, wf: &Workflow) -> Vec<RunEvent> {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let handle = engine
            .start(
                wf,
                json!({}),
                Arc::new(move |e| sink.lock().unwrap().push(e)),
            )
            .unwrap();
        handle.wait().await;
        events.lock().unwrap().clone()
    }

    fn output(events: &[RunEvent], id: &str, port: &str) -> Value {
        events
            .iter()
            .find_map(|e| match e {
                RunEvent::NodeOutput { node, outputs, .. } if node == id => {
                    outputs.get(port).cloned()
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{id} gave no `{port}`: {events:?}"))
    }

    /// A folder of notes indexed into SQLite by the real nodes, then
    /// searched: the right note comes back, and survives a reopen.
    #[test]
    fn retrieval_nodes_keep_collections_in_the_database() {
        let dir = std::env::temp_dir().join(format!("minicoder-db-vectors-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("notes")).unwrap();
        std::fs::write(
            dir.join("notes/tea.md"),
            "Brew green tea at 80 degrees for two minutes.",
        )
        .unwrap();
        std::fs::write(
            dir.join("notes/car.md"),
            "The car needs new brake pads before winter.",
        )
        .unwrap();
        std::fs::write(
            dir.join("notes/plants.txt"),
            "Water the fern every Sunday; the cactus monthly.",
        )
        .unwrap();

        let db = Db::new(Store::open(dir.join("app.db")).unwrap());
        let deps = NodeDeps::new(Arc::new(flow_ai::Ai::with_provider(Arc::new(HashEmbedder))))
            .with_fs(FsPolicy::sandbox(&dir))
            .with_vectors(Arc::new(db.clone()));
        let engine = Engine::new(Arc::new(Registry::with_deps(&deps)));
        let model = json!("nomic-embed-text");

        let index = graph(
            json!([
                ["start", "trigger.manual", {}],
                ["parse", "data.parse", { "path": "notes" }],
                ["index", "data.index", { "collection": "notes", "model": model }],
            ]),
            &[("start", "out", "parse"), ("parse", "out", "index")],
        );
        let ask = graph(
            json!([
                ["start", "trigger.manual", {}],
                ["find", "data.retrieve", { "collection": "notes", "model": model, "query": "when do I water the fern?", "topK": 1 }],
            ]),
            &[("start", "out", "find")],
        );

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let events = run(&engine, &index).await;
            assert_eq!(output(&events, "index", "out")["chunks"], json!(3));
            let events = run(&engine, &ask).await;
            let hits = output(&events, "find", "out");
            assert!(
                hits[0]["source"]
                    .as_str()
                    .unwrap()
                    .ends_with("notes/plants.txt"),
                "{hits}"
            );
        });

        drop(engine);
        drop(deps);
        drop(db);
        let reopened = Store::open(dir.join("app.db")).unwrap();
        let query: Vec<f32> = HashEmbedder::vector("brake pads")
            .into_iter()
            .map(|x| x as f32)
            .collect();
        let hits = reopened.vectors_search("notes", &query, 3).unwrap();
        assert_eq!(hits.len(), 3);
        assert!(hits[0].source.ends_with("notes/car.md"), "{hits:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One run of a routine holds a node's checkpoint until it's saved
    /// finished; a second run of the routine waits for that.
    #[test]
    fn a_checkpoint_is_held_until_its_run_is_saved_finished() {
        use flow_nodes::checkpoints::Checkpoints;
        use flow_runtime::RunHistory;

        let db = Db::new(Store::open_in_memory().unwrap());
        let record = |id: &str, status: &str| -> flow_core::run::RunRecord {
            serde_json::from_value(json!({
                "id": id,
                "workflowId": "wf",
                "workflow": { "id": "wf", "name": "wf", "nodes": [], "edges": [] },
                "status": status,
                "startedAt": 1,
                "durationMs": 1,
                "input": null,
                "nodes": {},
            }))
            .unwrap()
        };
        assert!(db.hold("wf", "mail", "r1"));
        assert!(db.hold("wf", "mail", "r1"));
        assert!(!db.hold("wf", "mail", "r2"));
        // Another node, or another routine, isn't held.
        assert!(db.hold("wf", "other", "r2"));
        assert!(db.hold("wf2", "mail", "r2"));
        // A save along the way keeps it; the finished run lets go.
        db.save_run(&record("r1", "running"));
        assert!(!db.hold("wf", "mail", "r2"));
        db.save_run(&record("r1", "succeeded"));
        assert!(db.hold("wf", "mail", "r2"));
        assert!(!db.hold("wf", "mail", "r3"));
        db.save_run(&record("r2", "interrupted"));
        assert!(db.hold("wf", "mail", "r3"));
    }
}
