//! Loading example workflows into the database, for a dev or demo server
//! (`minicoder-cli serve --seed <dir>`). A workflow is added only if none
//! has its id or its name yet, so edits made since are never overwritten.

use std::path::{Path, PathBuf};

use flow_core::Workflow;

use crate::db::Db;

/// What seeding did with one file.
#[derive(Debug, PartialEq, Eq)]
pub enum Seeded {
    Added,
    /// A workflow with this id or name was already there.
    Kept,
}

/// The workflow files under `paths`: each file itself, and a folder's
/// `*.json` files in name order.
pub fn files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(path)
                .map_err(|e| format!("couldn't read {}: {e}", path.display()))?
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
                .collect();
            found.sort();
            out.extend(found);
        } else if path.is_file() {
            out.push(path.clone());
        } else {
            return Err(format!("{} doesn't exist", path.display()));
        }
    }
    Ok(out)
}

fn read(path: &Path) -> Result<Workflow, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{} isn't a workflow: {e}", path.display()))
}

/// Adds the workflows in `paths` that aren't saved yet. Returns each one's
/// name and what happened to it; stops at the first file that isn't a
/// workflow.
pub fn seed(db: &Db, paths: &[PathBuf]) -> Result<Vec<(String, Seeded)>, String> {
    let mut done = Vec::new();
    for file in files(paths)? {
        let wf = read(&file)?;
        let outcome = db
            .with(|s| {
                let known = s
                    .list()?
                    .into_iter()
                    .any(|w| w.id == wf.id || w.name == wf.name);
                if known {
                    return Ok(Seeded::Kept);
                }
                s.import(&wf)?;
                Ok(Seeded::Added)
            })
            .map_err(|e| format!("couldn't save “{}”: {e}", wf.name))?;
        done.push((wf.name, outcome));
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, file: &str, id: &str, name: &str) {
        let wf = Workflow {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        };
        std::fs::write(dir.join(file), serde_json::to_vec(&wf).unwrap()).unwrap();
    }

    #[test]
    fn adds_new_workflows_and_keeps_existing_ones() {
        let dir = std::env::temp_dir().join(format!("mc-seed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir, "a.json", "a", "Alpha");
        write(&dir, "b.json", "b", "Beta");
        std::fs::write(dir.join("notes.txt"), "not a workflow").unwrap();

        let db = Db::new(flow_store::Store::open_in_memory().unwrap());
        // Beta already saved under another id (say, edited in the app):
        // seeding mustn't add a second one.
        db.with(|s| s.create("Beta")).unwrap();

        let first = seed(&db, std::slice::from_ref(&dir)).unwrap();
        assert_eq!(
            first,
            vec![
                ("Alpha".into(), Seeded::Added),
                ("Beta".into(), Seeded::Kept)
            ]
        );
        let again = seed(&db, &[dir.join("a.json")]).unwrap();
        assert_eq!(again, vec![("Alpha".into(), Seeded::Kept)]);
        assert_eq!(db.with(|s| s.list()).unwrap().len(), 2);

        assert!(seed(&db, &[dir.join("missing")]).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
