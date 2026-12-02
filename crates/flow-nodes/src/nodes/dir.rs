//! List directory: what's in a folder inside the allowed folders, so an
//! agent can find files before reading them.

use std::path::Path;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{out, scope_with_input};
use crate::template;
use crate::{FsPolicy, NodeContext, NodeError, NodeExecutor, Ports};

pub struct ListDir(pub FsPolicy);

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ListDirConfig {
    /// A template; relative paths are taken from the default folder.
    pub path: String,
    /// Look inside subfolders too (up to 5 levels).
    pub recursive: bool,
    /// Only entries whose name ends with one of these (e.g. `.md`); empty
    /// for everything.
    pub extensions: Vec<String>,
    /// Include names starting with `.`.
    pub hidden: bool,
}

impl Default for ListDirConfig {
    fn default() -> Self {
        Self {
            path: ".".into(),
            recursive: false,
            extensions: Vec::new(),
            hidden: false,
        }
    }
}

/// Entries listed at most; the output says when there were more.
const MAX_ENTRIES: usize = 1000;
const MAX_DEPTH: usize = 5;

fn millis(t: std::io::Result<std::time::SystemTime>) -> Option<u64> {
    let d = t.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(d.as_millis() as u64)
}

/// Lists `dir` into `entries`, paths relative to `base`. Symbolic links
/// are listed but never followed.
fn walk(
    base: &Path,
    dir: &Path,
    depth: usize,
    cfg: &ListDirConfig,
    entries: &mut Vec<Value>,
) -> Result<bool, String> {
    let mut children: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("can't list {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .collect();
    children.sort_by_key(|e| e.file_name());
    for child in children {
        let name = child.file_name().to_string_lossy().into_owned();
        if !cfg.hidden && name.starts_with('.') {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(child.path()) else {
            continue;
        };
        let kind = if meta.file_type().is_symlink() {
            "link"
        } else if meta.is_dir() {
            "dir"
        } else {
            "file"
        };
        let wanted = cfg.extensions.is_empty()
            || kind == "dir"
            || cfg.extensions.iter().any(|ext| {
                let ext = ext.trim().trim_start_matches('*').to_ascii_lowercase();
                !ext.is_empty() && name.to_ascii_lowercase().ends_with(&ext)
            });
        if wanted {
            if entries.len() == MAX_ENTRIES {
                return Ok(true);
            }
            let relative = child.path();
            let relative = relative.strip_prefix(base).unwrap_or(&relative);
            let mut entry = json!({
                "name": name,
                "path": child.path().display().to_string(),
                "relative": relative.display().to_string(),
                "kind": kind,
                "modified": millis(meta.modified()),
            });
            if kind == "file" {
                entry["size"] = json!(meta.len());
            }
            entries.push(entry);
        }
        if kind == "dir"
            && cfg.recursive
            && depth + 1 < MAX_DEPTH
            && walk(base, &child.path(), depth + 1, cfg, entries)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[async_trait]
impl NodeExecutor for ListDir {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let cfg: ListDirConfig = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let raw = template::render(&cfg.path, &scope)?;
        let dir = self
            .0
            .readable(if raw.trim().is_empty() { "." } else { &raw })?;
        if !dir.is_dir() {
            return Err(NodeError(format!("{} isn't a folder", dir.display())));
        }
        let (entries, more) = tokio::task::spawn_blocking(move || {
            let mut entries = Vec::new();
            let more = walk(&dir, &dir, 0, &cfg, &mut entries)?;
            Ok::<_, String>((entries, more))
        })
        .await
        .map_err(|e| NodeError(e.to_string()))?
        .map_err(NodeError)?;
        if more {
            ctx.log(format!(
                "listed the first {MAX_ENTRIES} entries; narrow the path or the extensions to see the rest"
            ));
        }
        Ok(out("out", Value::Array(entries)))
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![Builtin::runs(
        cfg(
            io(
                def(
                    "data.list_dir",
                    "List folder",
                    Data,
                    "List the files in a folder",
                    "folder-tree",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Entries", List)],
            ),
            vec![
                (
                    "path",
                    about(
                        text("Folder", ".", Some("template")),
                        "Relative paths are taken from ~/Minicoder. Full or ~/ paths must be in an allowed folder. Outputs [{ name, path, relative, kind, size, modified }].",
                    ),
                ),
                ("recursive", about(boolean("Include subfolders", false), "Up to 5 levels deep.")),
                (
                    "extensions",
                    about(
                        string_list("Extensions", &[]),
                        "Only files ending in these, e.g. .md. Empty lists everything.",
                    ),
                ),
                ("hidden", boolean("Include hidden files", false)),
            ],
        )
        .summary("path"),
        |deps| Arc::new(ListDir(deps.fs.clone())),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests::TempDir;

    #[tokio::test]
    async fn list_dir_lists_inside_its_folders_only() {
        let tmp = TempDir::new("listdir");
        let root = tmp.0.join("root");
        std::fs::create_dir_all(root.join("notes/old")).unwrap();
        std::fs::write(root.join("notes/a.md"), "a").unwrap();
        std::fs::write(root.join("notes/b.txt"), "bb").unwrap();
        std::fs::write(root.join("notes/.hidden"), "").unwrap();
        std::fs::write(root.join("notes/old/c.md"), "c").unwrap();
        std::fs::write(tmp.0.join("outside.md"), "").unwrap();
        let node = ListDir(FsPolicy::sandbox(&root));
        let ctx = NodeContext::detached(json!({}));
        let names = |v: &Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|e| e["relative"].as_str().unwrap().to_string())
                .collect()
        };

        let got = node
            .execute(
                out("in", json!("notes")),
                &json!({ "path": "{{ input }}" }),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(names(&got["out"]), ["a.md", "b.txt", "old"]);
        assert_eq!(got["out"][1]["size"], 2);
        assert_eq!(got["out"][2]["kind"], "dir");

        let config = json!({ "path": "notes", "recursive": true, "extensions": [".md"] });
        let got = node.execute(Ports::new(), &config, &ctx).await.unwrap();
        assert_eq!(names(&got["out"]), ["a.md", "old", "old/c.md"]);

        let config = json!({ "path": "notes", "hidden": true });
        let got = node.execute(Ports::new(), &config, &ctx).await.unwrap();
        assert_eq!(names(&got["out"])[0], ".hidden");

        let err = node
            .execute(Ports::new(), &json!({ "path": "../" }), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains(".."), "{err}");
        let err = node
            .execute(
                Ports::new(),
                &json!({ "path": tmp.0.to_str().unwrap() }),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(err.0.contains("outside"), "{err}");
        let err = node
            .execute(Ports::new(), &json!({ "path": "notes/a.md" }), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("isn't a folder"), "{err}");
    }
}
