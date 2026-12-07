//! Embeds the example workflows in `docs/examples` so the templates
//! gallery is always built from them (see `src/templates.rs`). Editing an
//! example rebuilds the gallery; nothing is generated into the source tree.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // `mini-apps/` holds mini app and event drafts for the workflows
            // that use them (loaded through `mini_app_save`), not workflows.
            if path.file_name().is_some_and(|n| n == "mini-apps") {
                continue;
            }
            collect(&path, out);
        } else if path.extension().is_some_and(|x| x == "json") {
            out.push(path);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let examples = manifest.join("../../docs/examples");
    println!("cargo:rerun-if-changed={}", examples.display());
    let mut files = Vec::new();
    collect(&examples, &mut files);
    files.sort();
    let mut code = String::from("pub(crate) const EXAMPLES: &[(&str, &str)] = &[\n");
    for file in &files {
        println!("cargo:rerun-if-changed={}", file.display());
        let rel = file
            .strip_prefix(&examples)
            .expect("found under examples")
            .to_string_lossy()
            .replace('\\', "/");
        let abs = file.canonicalize().expect("the file exists");
        writeln!(
            code,
            "    ({rel:?}, include_str!({:?})),",
            abs.display().to_string()
        )
        .expect("writing to a string");
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo")).join("examples.rs");
    std::fs::write(out, code).expect("OUT_DIR is writable");
}
