//! File watching: OS events (FSEvents on macOS) for one folder, filtered by
//! glob and change kind, debounced into batches. A burst of changes (a
//! folder copied in) starts one run, not one per file.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use flow_nodes::nodes::FileChange;
use globset::{Glob, GlobMatcher};
use notify::event::{EventKind, ModifyKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// A batch is sent at the latest this many debounce windows after its
/// first change, even if changes keep coming.
const MAX_WINDOWS: u32 = 10;

#[derive(Debug, Clone)]
pub struct WatchSpec {
    /// The folder as watched (canonical).
    pub folder: PathBuf,
    /// The folder as configured, `~` expanded.
    pub shown: String,
    matcher: Option<GlobMatcher>,
    /// Match the glob against the path inside the folder, not the name.
    match_path: bool,
    recursive: bool,
    on_create: bool,
    on_modify: bool,
    on_delete: bool,
    pub debounce: Duration,
}

/// `~` and `~/…` to the home folder.
pub fn expand_home(path: &str) -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    match path.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| PathBuf::from(path)),
        Some(rest) if rest.starts_with('/') => match home() {
            Some(h) => h.join(rest.trim_start_matches('/')),
            None => PathBuf::from(path),
        },
        _ => PathBuf::from(path),
    }
}

impl WatchSpec {
    pub fn parse(config: &Value) -> Result<Self, String> {
        let raw = config["folder"].as_str().unwrap_or("").trim();
        if raw.is_empty() {
            return Err("Choose a folder to watch".into());
        }
        let expanded = expand_home(raw);
        let folder = std::fs::canonicalize(&expanded)
            .map_err(|_| format!("Folder not found: {}", expanded.display()))?;
        if !folder.is_dir() {
            return Err(format!("Not a folder: {}", expanded.display()));
        }
        let pattern = config["pattern"].as_str().unwrap_or("").trim();
        let matcher = match pattern {
            "" | "*" | "**" | "**/*" => None,
            p => Some(
                Glob::new(p)
                    .map_err(|e| format!("Invalid pattern: {e}"))?
                    .compile_matcher(),
            ),
        };
        let flag = |key: &str, default: bool| config[key].as_bool().unwrap_or(default);
        let spec = Self {
            folder,
            shown: expanded.display().to_string(),
            matcher,
            match_path: pattern.contains('/'),
            recursive: flag("recursive", false),
            on_create: flag("onCreate", true),
            on_modify: flag("onModify", false),
            on_delete: flag("onDelete", false),
            debounce: Duration::from_millis(
                config["debounceMs"]
                    .as_u64()
                    .unwrap_or(500)
                    .clamp(50, 60_000),
            ),
        };
        if !(spec.on_create || spec.on_modify || spec.on_delete) {
            return Err("Pick at least one kind of change to watch for".into());
        }
        Ok(spec)
    }

    /// The path inside the watched folder, if the change counts.
    fn relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        let rel = path.strip_prefix(&self.folder).ok()?;
        let mut parts = rel.components();
        let first = parts.next()?;
        if !matches!(first, Component::Normal(_)) {
            return None;
        }
        if !self.recursive && parts.next().is_some() {
            return None;
        }
        Some(rel)
    }

    fn matches(&self, rel: &Path) -> bool {
        match &self.matcher {
            None => true,
            Some(m) if self.match_path => m.is_match(rel),
            Some(m) => rel.file_name().is_some_and(|n| m.is_match(n)),
        }
    }

    fn wants(&self, kind: &str) -> bool {
        match kind {
            "create" => self.on_create,
            "modify" => self.on_modify,
            _ => self.on_delete,
        }
    }
}

#[derive(Default)]
struct Seen {
    created: bool,
    changed: bool,
    removed: bool,
}

/// What happened to a path over a burst of OS events, judged by whether
/// the file existed before (`known`) and exists now. OS flags alone can't
/// say: FSEvents keeps reporting "created" for a file that is merely
/// rewritten soon after, and created-then-deleted is nothing at all.
fn classify(path: &Path, seen: &Seen, known: &mut HashSet<PathBuf>) -> Option<&'static str> {
    let existed = known.contains(path);
    if !path.exists() {
        return existed.then(|| {
            known.remove(path);
            "delete"
        });
    }
    if path.is_dir() {
        return None;
    }
    if existed {
        (seen.changed || seen.created || seen.removed).then_some("modify")
    } else {
        known.insert(path.to_path_buf());
        Some("create")
    }
}

/// Files already in the folder when watching starts (capped, for huge
/// trees: past the cap, changes to unlisted files read as additions).
fn existing_files(spec: &WatchSpec) -> HashSet<PathBuf> {
    const CAP: usize = 100_000;
    let mut out = HashSet::new();
    let mut stack = vec![spec.folder.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if out.len() >= CAP {
                return out;
            }
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => {
                    if spec.recursive {
                        stack.push(path);
                    }
                }
                Ok(_) => {
                    out.insert(path);
                }
                Err(_) => {}
            }
        }
    }
    out
}

/// Starts watching. Batches go to `on_batch` from a tokio task until
/// `cancel`; dropping the returned watcher also stops the OS events.
pub fn start(
    spec: WatchSpec,
    cancel: CancellationToken,
    on_batch: impl Fn(Vec<FileChange>) + Send + 'static,
) -> Result<RecommendedWatcher, String> {
    let (tx, mut rx) = mpsc::unbounded_channel::<notify::Event>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
            let _ = tx.send(event);
        }
    })
    .map_err(|e| format!("Couldn't watch the folder: {e}"))?;
    let mode = if spec.recursive {
        RecursiveMode::Recursive
    } else {
        RecursiveMode::NonRecursive
    };
    watcher
        .watch(&spec.folder, mode)
        .map_err(|e| format!("Couldn't watch {}: {e}", spec.shown))?;

    let mut known = existing_files(&spec);
    tokio::spawn(async move {
        loop {
            // Wait for the first event of a batch.
            let first = tokio::select! {
                _ = cancel.cancelled() => return,
                e = rx.recv() => match e { Some(e) => e, None => return },
            };
            let mut seen: HashMap<PathBuf, Seen> = HashMap::new();
            let mut order: Vec<PathBuf> = Vec::new();
            let mut add = |e: notify::Event| {
                let flags = match e.kind {
                    EventKind::Create(_) => (true, false, false),
                    EventKind::Modify(ModifyKind::Metadata(_)) => return,
                    // A rename shows up under both names; the file's state
                    // afterwards tells which side this is.
                    EventKind::Modify(ModifyKind::Name(_)) => (true, false, true),
                    EventKind::Modify(_) => (false, true, false),
                    EventKind::Remove(_) => (false, false, true),
                    _ => return,
                };
                for path in e.paths {
                    let Some(rel) = spec.relative(&path) else {
                        continue;
                    };
                    if !spec.matches(rel) {
                        continue;
                    }
                    let entry = seen.entry(path.clone()).or_insert_with(|| {
                        order.push(path.clone());
                        Seen::default()
                    });
                    entry.created |= flags.0;
                    entry.changed |= flags.1;
                    entry.removed |= flags.2;
                }
            };
            add(first);
            // Trailing debounce, capped so a constant trickle still fires.
            let cap = tokio::time::Instant::now() + spec.debounce * MAX_WINDOWS;
            loop {
                let quiet = tokio::time::Instant::now() + spec.debounce;
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep_until(quiet.min(cap)) => break,
                    e = rx.recv() => match e {
                        Some(e) => add(e),
                        None => return,
                    },
                }
            }
            let changes: Vec<FileChange> = order
                .iter()
                .filter_map(|path| {
                    let kind = classify(path, &seen[path], &mut known)?;
                    spec.wants(kind).then(|| FileChange {
                        path: path.display().to_string(),
                        name: path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        kind,
                    })
                })
                .collect();
            if !changes.is_empty() {
                on_batch(changes);
            }
        }
    });
    Ok(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_config_and_filters_paths() {
        let dir = std::env::temp_dir().join(format!("flow-watch-spec-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let spec = WatchSpec::parse(&json!({
            "folder": dir.display().to_string(), "pattern": "*.pdf", "debounceMs": 5
        }))
        .unwrap();
        assert_eq!(spec.debounce, Duration::from_millis(50));
        let inside = |p: &str| spec.folder.join(p);
        assert!(
            spec.relative(&inside("a.pdf"))
                .is_some_and(|r| spec.matches(r))
        );
        assert!(!spec.matches(spec.relative(&inside("a.txt")).unwrap()));
        assert!(
            spec.relative(&inside("sub/a.pdf")).is_none(),
            "not recursive"
        );
        assert!(spec.relative(&dir.join("../x.pdf")).is_none());

        let deep = WatchSpec::parse(&json!({
            "folder": dir.display().to_string(), "pattern": "sub/*.md", "recursive": true
        }))
        .unwrap();
        assert!(deep.matches(deep.relative(&deep.folder.join("sub/n.md")).unwrap()));
        assert!(!deep.matches(deep.relative(&deep.folder.join("n.md")).unwrap()));

        assert!(WatchSpec::parse(&json!({ "folder": "/definitely/not/here" })).is_err());
        assert!(WatchSpec::parse(&json!({ "folder": "" })).is_err());
        let none = json!({ "folder": dir.display().to_string(), "onCreate": false });
        assert!(
            WatchSpec::parse(&none)
                .unwrap_err()
                .contains("at least one")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn expands_home() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand_home("~"), PathBuf::from(&home));
        assert_eq!(
            expand_home("~/Downloads"),
            PathBuf::from(&home).join("Downloads")
        );
        assert_eq!(expand_home("/tmp/~x"), PathBuf::from("/tmp/~x"));
    }
}
