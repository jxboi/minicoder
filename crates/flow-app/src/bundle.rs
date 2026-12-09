//! Exporting a workflow as a `.minicoder` bundle and importing one. The
//! desktop commands, the HTTP server and the CLI all call these; the
//! format itself is in [`flow_core::bundle`].
//!
//! What a workflow needs is read off its nodes' configs, by the widgets
//! their descriptors give each field: a `connection` field names a
//! connection, an `mcp_server` field a server, a `workflow` field a
//! workflow to call. Any string may also use `{{ secrets.<name> }}`.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

use flow_core::bundle::{BundleTest, WORKFLOW_BUNDLE_VERSION};
use flow_core::{
    BUNDLE_FORMAT, BUNDLE_VERSION, Bundle, Connection, ConnectionKind, ImportReport,
    ImportedWorkflow, McpServer, McpTransport, NeededConnection, NeededMcpServer, NodeDescriptor,
    Requirements, Workflow,
};
use flow_store::cases::StoredCase;
use serde_json::Value;

use crate::db::{AppResult, Db};

/// The app version written into bundles.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The built-in node catalog, by kind.
fn catalog() -> &'static HashMap<String, NodeDescriptor> {
    static CATALOG: OnceLock<HashMap<String, NodeDescriptor>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        flow_nodes::catalog()
            .into_iter()
            .map(|d| (d.kind.clone(), d))
            .collect()
    })
}

fn describe(kind: &str) -> Option<&'static NodeDescriptor> {
    catalog().get(kind)
}

/// The config fields of `node` that use `widget`, with their values.
fn widget_fields<'a>(
    d: &NodeDescriptor,
    config: &'a Value,
    widget: &str,
) -> impl Iterator<Item = (String, &'a Value)> {
    let keys: Vec<String> = d.config_schema["properties"]
        .as_object()
        .map(|props| {
            props
                .iter()
                .filter(|(_, schema)| schema["x-widget"] == widget)
                .map(|(key, _)| key.clone())
                .collect()
        })
        .unwrap_or_default();
    keys.into_iter()
        .filter_map(move |key| config.get(&key).map(|v| (key, v)))
}

/// The names written as `secrets.<name>` in any string under `value`.
fn secret_names(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(s) => {
            let mut rest = s.as_str();
            while let Some(at) = rest.find("secrets.") {
                let before = rest[..at].chars().next_back();
                let after = &rest[at + "secrets.".len()..];
                let name: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                let standalone =
                    before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'));
                if standalone && flow_core::connection::valid_name(&name) {
                    out.insert(name);
                }
                rest = after;
            }
        }
        Value::Array(items) => items.iter().for_each(|v| secret_names(v, out)),
        Value::Object(map) => map.values().for_each(|v| secret_names(v, out)),
        _ => {}
    }
}

/// A non-empty, trimmed string value.
fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// What one workflow refers to by name.
#[derive(Debug, Default, PartialEq)]
pub struct References {
    pub connections: BTreeSet<String>,
    outlook_connections: BTreeSet<String>,
    gmail_connections: BTreeSet<String>,
    pub mcp_servers: BTreeSet<String>,
    /// Call workflow targets (an id or a name), in node order.
    pub workflows: Vec<String>,
}

pub fn references(wf: &Workflow) -> References {
    let mut refs = References::default();
    for node in &wf.nodes {
        secret_names(&node.config, &mut refs.connections);
        let Some(d) = describe(&node.kind) else {
            continue;
        };
        for (_, v) in widget_fields(d, &node.config, "connection") {
            if let Some(name) = text(v) {
                refs.connections.insert(name.to_string());
                match node.kind.as_str() {
                    flow_nodes::nodes::outlook::KIND | flow_nodes::kinds::MINI_APP_EMAIL => {
                        refs.outlook_connections.insert(name.to_owned());
                    }
                    flow_nodes::nodes::gmail::KIND => {
                        refs.gmail_connections.insert(name.to_owned());
                    }
                    _ => {}
                }
            }
        }
        for (_, v) in widget_fields(d, &node.config, "mcp_server") {
            refs.mcp_servers.extend(text(v).map(String::from));
        }
        for (_, v) in widget_fields(d, &node.config, "workflow") {
            if let Some(target) = text(v) {
                if !refs.workflows.iter().any(|w| w == target) {
                    refs.workflows.push(target.to_string());
                }
            }
        }
    }
    refs
}

/// Points every Call workflow node at `rename(target)`, where it gives one.
fn rewrite_calls(wf: &mut Workflow, rename: impl Fn(&str) -> Option<String>) {
    for node in &mut wf.nodes {
        let Some(d) = describe(&node.kind) else {
            continue;
        };
        let keys: Vec<String> = widget_fields(d, &node.config, "workflow")
            .map(|(k, _)| k)
            .collect();
        for key in keys {
            let target = node.config[&key].as_str().map(|s| s.trim().to_string());
            if let Some(new) = target.as_deref().and_then(&rename) {
                node.config[&key] = Value::String(new);
            }
        }
    }
}

fn transport_name(t: &McpTransport) -> &'static str {
    match t {
        McpTransport::Stdio { .. } => "stdio",
        McpTransport::Http { .. } => "http",
    }
}

/// What `workflows` need, with kinds taken from this machine's connections
/// and servers where their names match, or inferred from mail nodes.
fn requirements(
    workflows: &[&Workflow],
    connections: &[Connection],
    servers: &[McpServer],
) -> Requirements {
    let mut conns = BTreeSet::new();
    let mut outlook_connections = BTreeSet::new();
    let mut gmail_connections = BTreeSet::new();
    let mut mcp = BTreeSet::new();
    let mut kinds = BTreeSet::new();
    for wf in workflows {
        let refs = references(wf);
        conns.extend(refs.connections);
        outlook_connections.extend(refs.outlook_connections);
        gmail_connections.extend(refs.gmail_connections);
        mcp.extend(refs.mcp_servers);
        kinds.extend(wf.nodes.iter().map(|n| n.kind.clone()));
    }
    Requirements {
        connections: conns
            .into_iter()
            .map(|name| NeededConnection {
                kind: connections
                    .iter()
                    .find(|c| c.name == name)
                    .map(|c| c.kind)
                    .or_else(|| {
                        outlook_connections
                            .contains(&name)
                            .then_some(ConnectionKind::Microsoft)
                    })
                    .or_else(|| {
                        gmail_connections
                            .contains(&name)
                            .then_some(ConnectionKind::Google)
                    }),
                name,
            })
            .collect(),
        mcp_servers: mcp
            .into_iter()
            .map(|name| NeededMcpServer {
                transport: servers
                    .iter()
                    .find(|s| s.name == name)
                    .map(|s| transport_name(&s.transport).to_string()),
                name,
            })
            .collect(),
        node_kinds: kinds.into_iter().collect(),
    }
}

/// Bundles `root` with every workflow it calls, which `load` finds by id
/// or exact name. Calls in the bundle name their targets by id. Fails if
/// a call names a workflow `load` can't find.
pub fn build(
    root: &Workflow,
    description: &str,
    load: impl Fn(&str) -> Option<Workflow>,
    connections: &[Connection],
    servers: &[McpServer],
) -> AppResult<Bundle> {
    // Breadth first from the root; each workflow once, however it's named.
    let mut ids: HashMap<String, String> = HashMap::new(); // reference -> id
    let mut subs: Vec<Workflow> = Vec::new();
    let mut seen: HashSet<String> = HashSet::from([root.id.clone()]);
    ids.insert(root.id.clone(), root.id.clone());
    let mut queue = VecDeque::from([root.clone()]);
    while let Some(wf) = queue.pop_front() {
        for target in references(&wf).workflows {
            if ids.contains_key(&target) {
                continue;
            }
            let found = if target == root.name {
                Some(root.clone())
            } else {
                load(&target)
            };
            let found = found.ok_or_else(|| {
                format!(
                    "“{}” calls the workflow “{target}”, which isn't saved",
                    wf.name
                )
            })?;
            ids.insert(target, found.id.clone());
            if seen.insert(found.id.clone()) {
                ids.insert(found.id.clone(), found.id.clone());
                subs.push(found.clone());
                queue.push_back(found);
            }
        }
    }
    let by_id = |r: &str| ids.get(r).cloned();
    let mut workflow = root.clone();
    rewrite_calls(&mut workflow, by_id);
    for sub in &mut subs {
        rewrite_calls(sub, by_id);
    }
    let all: Vec<&Workflow> = std::iter::once(&workflow).chain(subs.iter()).collect();
    let requires = requirements(&all, connections, servers);
    Ok(Bundle {
        format: BUNDLE_FORMAT.into(),
        version: WORKFLOW_BUNDLE_VERSION,
        app_version: APP_VERSION.into(),
        name: root.name.clone(),
        description: description.trim().to_string(),
        workflow,
        workflows: subs,
        requires,
        tests: Vec::new(),
    })
}

/// A bundle from a file's bytes, checking its format and version before
/// anything else so an old app says why it can't read a new bundle.
pub fn parse(bytes: &[u8]) -> AppResult<Bundle> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|e| format!("this isn't a Minicoder bundle (not JSON: {e})"))?;
    from_value(value)
}

/// [`parse`] for a bundle that's already JSON (the HTTP server's argument).
pub fn from_value(value: Value) -> AppResult<Bundle> {
    if value["format"] != BUNDLE_FORMAT {
        return Err("this isn't a Minicoder bundle (no `\"format\": \"minicoder-bundle\"`)".into());
    }
    match value["version"].as_u64() {
        Some(v) if (1..=u64::from(BUNDLE_VERSION)).contains(&v) => {}
        Some(v) if v > u64::from(BUNDLE_VERSION) => {
            return Err(format!(
                "this bundle is format version {v}, from a newer Minicoder ({}); this one reads up to version {BUNDLE_VERSION}",
                value["appVersion"].as_str().unwrap_or("unknown version")
            ));
        }
        _ => return Err("this bundle has no valid `version`".into()),
    }
    serde_json::from_value(value).map_err(|e| format!("this bundle is damaged: {e}"))
}

/// The bundle as the bytes of a `.minicoder` file.
pub fn to_bytes(bundle: &Bundle) -> AppResult<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(bundle).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// `name`, or `name (2)`, `name (3)`… whichever isn't in `taken`.
fn free_name(name: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(name) {
        return name.to_string();
    }
    (2..)
        .map(|i| format!("{name} ({i})"))
        .find(|n| !taken.contains(n))
        .expect("some suffix is free")
}

/// Copies a saved graph into a fresh draft. Connection names and workflow
/// references stay in the graph, while secret fields and runtime data stay behind.
pub async fn duplicate(
    db: &Db,
    id: String,
    descriptors: Vec<NodeDescriptor>,
) -> AppResult<Workflow> {
    db.call(move |store| {
        let mut copy = store.load(&id)?;
        let taken = store
            .list()?
            .into_iter()
            .map(|workflow| workflow.name)
            .collect();
        copy.name = free_name(&format!("{} (copy)", copy.name), &taken);
        copy.id = uuid::Uuid::new_v4().to_string();
        for node in &mut copy.nodes {
            if let Some(descriptor) = descriptors.iter().find(|item| item.kind == node.kind) {
                let secret_fields = widget_fields(descriptor, &node.config, "secret")
                    .map(|(key, _)| key)
                    .collect::<Vec<_>>();
                if let Some(config) = node.config.as_object_mut() {
                    for key in secret_fields {
                        config.remove(&key);
                    }
                }
            }
        }
        store.import(&copy)?;
        Ok(copy)
    })
    .await
}

/// Exports the saved workflow `workflow` (an id or exact name).
pub async fn export(db: &Db, workflow: &str, description: &str) -> AppResult<Bundle> {
    export_with_tests(db, workflow, description, false).await
}

pub async fn export_with_tests(
    db: &Db,
    workflow: &str,
    description: &str,
    include_tests: bool,
) -> AppResult<Bundle> {
    let (workflow, description) = (workflow.to_string(), description.to_string());
    db.call(move |s| {
        let list = s.list()?;
        let load = |r: &str| {
            s.load(r).ok().or_else(|| {
                let found = list.iter().find(|w| w.name == r)?;
                s.load(&found.id).ok()
            })
        };
        let connections = s.list_connections()?;
        let servers = s.mcp_servers()?;
        Ok(match load(&workflow) {
            Some(root) => {
                let bundle = build(&root, &description, load, &connections, &servers);
                if include_tests {
                    let tests = s
                        .cases(&root.id)?
                        .into_iter()
                        .map(|case| {
                            Ok(BundleTest {
                                name: case.name,
                                trigger_node: case.trigger_node,
                                input: case.input,
                                redacted: case.redacted,
                                expectations: serde_json::from_value(case.expectations)?,
                                recorded: case.recorded,
                            })
                        })
                        .collect::<Result<Vec<_>, serde_json::Error>>()?;
                    bundle.map(|mut bundle| {
                        if !tests.is_empty() {
                            bundle.version = BUNDLE_VERSION;
                            bundle.tests = tests;
                        }
                        bundle
                    })
                } else {
                    bundle
                }
            }
            None => Err(format!("there's no saved workflow “{workflow}”")),
        })
    })
    .await?
}

/// Saves a bundle's workflows under new ids and names that aren't taken,
/// pointing their calls at each other's new ids. Missing connections,
/// servers and node kinds don't stop it: the report lists them. Only a
/// graph that's broken in itself (duplicate ids, edges to nowhere,
/// cycles) is refused.
pub async fn import(db: &Db, bundle: Bundle) -> AppResult<ImportReport> {
    for test in &bundle.tests {
        serde_json::from_value::<Vec<crate::cases::Expectation>>(Value::Array(
            test.expectations.clone(),
        ))
        .map_err(|error| {
            format!(
                "Saved test “{}” has invalid expectations: {error}",
                test.name
            )
        })?;
        if !test.recorded.is_object() || test.name.trim().is_empty() {
            return Err("The bundle contains an invalid saved test".into());
        }
    }
    let mut all: Vec<Workflow> = std::iter::once(bundle.workflow)
        .chain(bundle.workflows)
        .collect();
    for wf in &all {
        let broken = wf.validate();
        if !broken.is_empty() {
            let list: Vec<String> = broken.iter().map(ToString::to_string).collect();
            return Err(format!(
                "the bundle's workflow “{}” is broken: {}",
                wf.name,
                list.join("; ")
            ));
        }
    }
    let (saved, connections, servers) = db
        .call(|s| Ok((s.list()?, s.list_connections()?, s.mcp_servers()?)))
        .await?;

    // New ids and free names; calls may name a bundled workflow by its
    // id (as exports do) or its name (a hand-made bundle).
    let mut taken: HashSet<String> = saved.into_iter().map(|w| w.name).collect();
    let mut rename: HashMap<String, String> = HashMap::new();
    for wf in &mut all {
        let id = uuid::Uuid::new_v4().to_string();
        rename.insert(wf.id.clone(), id.clone());
        rename.entry(wf.name.clone()).or_insert_with(|| id.clone());
        wf.id = id;
        wf.name = free_name(&wf.name, &taken);
        taken.insert(wf.name.clone());
    }
    for wf in &mut all {
        rewrite_calls(wf, |r| rename.get(r).cloned());
    }

    let have_conn: HashSet<&str> = connections.iter().map(|c| c.name.as_str()).collect();
    let have_mcp: HashSet<&str> = servers.iter().map(|s| s.name.as_str()).collect();
    let refs: Vec<&Workflow> = all.iter().collect();
    let found = requirements(&refs, &[], &[]);
    // Keep the exporter's connection metadata when available.
    let listed_kind = |name: &str| {
        bundle
            .requires
            .connections
            .iter()
            .find(|c| c.name == name)
            .and_then(|c| c.kind)
    };
    let listed_transport = |name: &str| {
        bundle
            .requires
            .mcp_servers
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| s.transport.clone())
    };
    let missing_connections = found
        .connections
        .into_iter()
        .filter(|c| !have_conn.contains(c.name.as_str()))
        .map(|c| NeededConnection {
            kind: listed_kind(&c.name).or(c.kind),
            name: c.name,
        })
        .collect();
    let missing_mcp_servers = found
        .mcp_servers
        .into_iter()
        .filter(|s| !have_mcp.contains(s.name.as_str()))
        .map(|s| NeededMcpServer {
            transport: listed_transport(&s.name),
            name: s.name,
        })
        .collect();
    let unknown_kinds = found
        .node_kinds
        .into_iter()
        .filter(|k| describe(k).is_none())
        .collect();
    let mut issues = Vec::new();
    for (i, wf) in all.iter().enumerate() {
        for mut issue in flow_core::check::validate(wf, describe) {
            if i > 0 {
                issue.message = format!("In “{}”: {}", wf.name, issue.message);
                issue.node = None;
            }
            issues.push(issue);
        }
    }

    let report = ImportReport {
        workflow_id: all[0].id.clone(),
        name: all[0].name.clone(),
        imported: all
            .iter()
            .map(|w| ImportedWorkflow {
                id: w.id.clone(),
                name: w.name.clone(),
            })
            .collect(),
        missing_connections,
        missing_mcp_servers,
        unknown_kinds,
        issues,
    };
    let workflow_id = report.workflow_id.clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let cases = bundle
        .tests
        .into_iter()
        .map(|test| StoredCase {
            id: uuid::Uuid::new_v4().to_string(),
            workflow_id: workflow_id.clone(),
            name: test.name,
            trigger_node: test.trigger_node,
            input: test.input,
            redacted: test.redacted,
            expectations: Value::Array(test.expectations),
            source_run_id: None,
            recorded: test.recorded,
            created_at: now,
            updated_at: now,
        })
        .collect::<Vec<_>>();
    db.call(move |store| store.import_bundle(&all, &cases))
        .await?;
    Ok(report)
}

/// Writes `bundle` to `path`.
pub fn write_file(path: &std::path::Path, bundle: &Bundle) -> AppResult<()> {
    std::fs::write(path, to_bytes(bundle)?)
        .map_err(|e| format!("couldn't write {}: {e}", path.display()))
}

/// Reads a bundle from `path`.
pub fn read_file(path: &std::path::Path) -> AppResult<Bundle> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    parse(&bytes)
}

#[cfg(test)]
#[path = "bundle_tests.rs"]
mod tests;
