//! Where file nodes may read and write. Every path a node uses goes through
//! [`FsPolicy`]: it must resolve, after following symlinks, inside one of the
//! allowed roots, and may not contain `..`.

use std::path::{Component, Path, PathBuf};

use crate::NodeError;

/// The folders file nodes may use. Relative paths are taken from
/// `default_root`, which is always one of the roots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FsPolicy {
    pub roots: Vec<PathBuf>,
    pub default_root: Option<PathBuf>,
}

impl FsPolicy {
    /// Allows `roots`, plus `default_root` if it isn't among them.
    pub fn new(roots: Vec<PathBuf>, default_root: Option<PathBuf>) -> Self {
        let mut roots = roots;
        if let Some(d) = &default_root
            && !roots.contains(d)
        {
            roots.insert(0, d.clone());
        }
        Self {
            roots,
            default_root,
        }
    }

    /// One folder for everything; tests and the CLI use this.
    pub fn sandbox(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self::new(vec![root.clone()], Some(root))
    }

    /// The desktop app's folders: `~/Minicoder` (where relative paths go),
    /// and the Desktop, Documents and Downloads folders.
    pub fn home(home: &Path) -> Self {
        Self::new(
            ["Desktop", "Documents", "Downloads"]
                .iter()
                .map(|d| home.join(d))
                .collect(),
            Some(home.join("Minicoder")),
        )
    }

    /// The file at `raw` (after `~` and the default root), which must exist
    /// inside a root once symlinks are followed.
    pub fn readable(&self, raw: &str) -> Result<PathBuf, NodeError> {
        let path = self.lexical(raw)?;
        let real = path
            .canonicalize()
            .map_err(|e| NodeError(format!("can't open {}: {e}", path.display())))?;
        self.check_inside(&real, raw)?;
        Ok(real)
    }

    /// Where to write `raw`: its folder (created if missing) must resolve
    /// inside a root, and an existing file there must not be a symlink that
    /// leads outside.
    pub fn writable(&self, raw: &str) -> Result<PathBuf, NodeError> {
        let path = self.lexical(raw)?;
        if let Some(d) = &self.default_root
            && path.starts_with(d)
        {
            std::fs::create_dir_all(d).map_err(|e| io_error("create", d, e))?;
        }
        let name = path
            .file_name()
            .ok_or_else(|| NodeError(format!("{raw} isn't a file path")))?;
        let parent = path.parent().unwrap_or(Path::new("/"));
        // The deepest folder that exists decides where new folders land:
        // the components below it are plain names (no `..`), so they stay
        // inside it.
        let existing = parent
            .ancestors()
            .find(|a| a.exists())
            .unwrap_or(Path::new("/"));
        let real = existing
            .canonicalize()
            .map_err(|e| io_error("open", existing, e))?;
        self.check_inside(&real, raw)?;
        std::fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
        let real_parent = parent
            .canonicalize()
            .map_err(|e| io_error("open", parent, e))?;
        self.check_inside(&real_parent, raw)?;
        let target = real_parent.join(name);
        if let Ok(meta) = std::fs::symlink_metadata(&target) {
            if meta.is_dir() {
                return Err(NodeError(format!("{} is a folder", target.display())));
            }
            if meta.file_type().is_symlink() {
                let real = target
                    .canonicalize()
                    .map_err(|e| io_error("follow", &target, e))?;
                self.check_inside(&real, raw)?;
            }
        }
        Ok(target)
    }

    /// A full or `~/` path inside the roots, spelled the way
    /// [`FsPolicy::readable`] spells it (symlinks such as macOS's `/var` →
    /// `/private/var` followed), even once the file is gone. Retrieval
    /// files chunks under this name, so a file indexed from a folder scan
    /// and later reported by a file watcher is the same source. Anything
    /// else (`input`, a relative name, a path outside) comes back as is.
    pub fn source_name(&self, raw: &str) -> String {
        let t = raw.trim();
        if !(t.starts_with('/') || t == "~" || t.starts_with("~/")) {
            return raw.to_string();
        }
        let Ok(path) = self.lexical(t) else {
            return raw.to_string();
        };
        let Some(existing) = path.ancestors().find(|a| a.exists()) else {
            return raw.to_string();
        };
        let (Ok(real), Ok(rest)) = (existing.canonicalize(), path.strip_prefix(existing)) else {
            return raw.to_string();
        };
        let real = if rest.as_os_str().is_empty() {
            real
        } else {
            real.join(rest)
        };
        if self.check_inside(&real, t).is_ok() {
            real.display().to_string()
        } else {
            raw.to_string()
        }
    }

    /// `raw` made absolute, with `~` expanded and `..` refused.
    fn lexical(&self, raw: &str) -> Result<PathBuf, NodeError> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(NodeError::new("the file path is empty"));
        }
        if self.roots.is_empty() {
            return Err(NodeError::new(
                "file access is off: no folders are allowed for file nodes",
            ));
        }
        let path = if raw == "~" || raw.starts_with("~/") {
            let home = home().ok_or_else(|| NodeError::new("can't find your home folder"))?;
            home.join(raw.trim_start_matches('~').trim_start_matches('/'))
        } else {
            PathBuf::from(raw)
        };
        if path.components().any(|c| c == Component::ParentDir) {
            return Err(NodeError::new("`..` isn't allowed in file paths"));
        }
        if path.is_absolute() {
            return Ok(path);
        }
        match &self.default_root {
            Some(root) => Ok(root.join(path)),
            None => Err(NodeError(format!(
                "{raw} is relative, but there's no default folder; use a full path"
            ))),
        }
    }

    fn check_inside(&self, real: &Path, raw: &str) -> Result<(), NodeError> {
        let inside = self.roots.iter().any(|root| {
            let root = root.canonicalize().unwrap_or_else(|_| root.clone());
            real.starts_with(root)
        });
        if inside {
            Ok(())
        } else {
            let roots: Vec<String> = self.roots.iter().map(|r| r.display().to_string()).collect();
            Err(NodeError(format!(
                "{raw} is outside the folders file nodes may use ({})",
                roots.join(", ")
            )))
        }
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn io_error(what: &str, path: &Path, e: std::io::Error) -> NodeError {
    NodeError(format!("can't {what} {}: {e}", path.display()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fresh folder under the system temp dir, removed on drop.
    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "minicoder-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn paths_resolve_inside_the_roots() {
        let tmp = TempDir::new("fs");
        let root = tmp.0.join("root");
        let policy = FsPolicy::sandbox(&root);

        let p = policy.writable("notes/today.md").unwrap();
        assert!(p.ends_with("root/notes/today.md"), "{p:?}");
        assert!(root.join("notes").is_dir(), "folders are created");
        std::fs::write(&p, "hi").unwrap();
        assert_eq!(policy.readable("notes/today.md").unwrap(), p);
        let abs = root.join("notes/today.md");
        assert_eq!(policy.readable(abs.to_str().unwrap()).unwrap(), p);

        for bad in ["../escape.txt", "notes/../../x", "", "  "] {
            assert!(policy.writable(bad).is_err(), "{bad}");
        }
        let outside = tmp.0.join("elsewhere.txt");
        let err = policy.writable(outside.to_str().unwrap()).unwrap_err();
        assert!(err.0.contains("outside the folders"), "{err}");
        assert!(!outside.exists());
        let err = policy.readable("missing.txt").unwrap_err();
        assert!(err.0.starts_with("can't open"), "{err}");
        let err = policy.writable("notes").unwrap_err();
        assert!(err.0.contains("is a folder"), "{err}");

        let off = FsPolicy::default();
        assert!(off.readable("/tmp/x").unwrap_err().0.contains("off"));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_escape() {
        use std::os::unix::fs::symlink;
        let tmp = TempDir::new("fs-link");
        let root = tmp.0.join("root");
        let secret_dir = tmp.0.join("secret");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&secret_dir).unwrap();
        std::fs::write(secret_dir.join("key.txt"), "s3cret").unwrap();
        symlink(&secret_dir, root.join("door")).unwrap();
        symlink(secret_dir.join("key.txt"), root.join("key.txt")).unwrap();
        let policy = FsPolicy::sandbox(&root);

        for path in ["door/key.txt", "key.txt"] {
            let err = policy.readable(path).unwrap_err();
            assert!(err.0.contains("outside"), "{path}: {err}");
        }
        for path in ["door/new.txt", "door/sub/new.txt", "key.txt"] {
            let err = policy.writable(path).unwrap_err();
            assert!(err.0.contains("outside"), "{path}: {err}");
        }
        assert!(!secret_dir.join("sub").exists());

        // A symlink that stays inside is fine.
        std::fs::write(root.join("real.txt"), "ok").unwrap();
        symlink(root.join("real.txt"), root.join("alias.txt")).unwrap();
        assert!(policy.readable("alias.txt").is_ok());
        assert!(policy.writable("alias.txt").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn source_names_follow_symlinks_even_for_missing_files() {
        use std::os::unix::fs::symlink;
        let tmp = TempDir::new("fs-source");
        let real = tmp.0.join("real");
        std::fs::create_dir_all(real.join("notes")).unwrap();
        std::fs::write(real.join("notes/a.md"), "a").unwrap();
        symlink(&real, tmp.0.join("link")).unwrap();
        let policy = FsPolicy::sandbox(tmp.0.join("link"));
        let canon = real.canonicalize().unwrap();

        let via_link = tmp.0.join("link/notes/a.md").display().to_string();
        let read = policy.readable(&via_link).unwrap();
        assert_eq!(policy.source_name(&via_link), read.display().to_string());
        // A deleted file keeps the same spelling.
        let gone = tmp.0.join("link/notes/gone/b.md").display().to_string();
        assert_eq!(
            policy.source_name(&gone),
            canon.join("notes/gone/b.md").display().to_string()
        );
        // Names that aren't full paths, and paths outside, are kept.
        assert_eq!(policy.source_name("input"), "input");
        assert_eq!(policy.source_name("notes/a.md"), "notes/a.md");
        assert_eq!(policy.source_name("/etc/hosts"), "/etc/hosts");
        assert_eq!(FsPolicy::default().source_name(&via_link), via_link);
    }

    #[test]
    fn home_policy_writes_relative_paths_to_the_minicoder_folder() {
        let policy = FsPolicy::home(Path::new("/Users/me"));
        assert_eq!(
            policy.default_root.as_deref(),
            Some(Path::new("/Users/me/Minicoder"))
        );
        assert_eq!(policy.roots.len(), 4);
        assert_eq!(
            policy.lexical("out.txt").unwrap(),
            Path::new("/Users/me/Minicoder/out.txt")
        );
    }
}
