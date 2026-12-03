//! `minicoder-cli plugins list | install | remove`.

use std::path::PathBuf;

use clap::Subcommand;
use flow_app::{AppServices, PluginInfo};

use crate::{Exit, Fail};

#[derive(Subcommand)]
pub enum PluginsCommand {
    /// List installed plugins and their nodes, and any that failed to load.
    List,
    /// Check a plugin (.wasm) and install it, replacing one with its id.
    Install {
        /// The plugin's .wasm file.
        file: PathBuf,
    },
    /// Remove an installed plugin by id.
    Remove { id: String },
}

pub fn run(services: &AppServices, command: PluginsCommand) -> Result<Exit, Fail> {
    let plugins = &services.plugins;
    let where_ = || match plugins.dir() {
        Some(dir) => format!("in {}", dir.display()),
        None => "in memory only (use --plugins-dir to keep it)".to_string(),
    };
    match command {
        PluginsCommand::List => {
            let list = plugins.list();
            if list.is_empty() {
                eprintln!("No plugins installed {}.", where_());
            }
            for p in &list {
                print(p);
            }
            Ok(if list.iter().any(|p| p.error.is_some()) {
                Exit::Failed
            } else {
                Exit::Ok
            })
        }
        PluginsCommand::Install { file } => {
            let bytes = std::fs::read(&file)
                .map_err(|e| Fail::usage(format!("can't read {}: {e}", file.display())))?;
            let p = plugins.install(&bytes).map_err(|e| {
                format!(
                    "{} isn't a plugin that can be installed: {e}",
                    file.display()
                )
            })?;
            eprintln!("Installed {} {}:", p.id, where_());
            print(&p);
            Ok(Exit::Ok)
        }
        PluginsCommand::Remove { id } => {
            plugins.remove(&id)?;
            eprintln!("Removed {id}.");
            Ok(Exit::Ok)
        }
    }
}

fn print(p: &PluginInfo) {
    match &p.error {
        Some(error) => println!("{}  failed to load: {error}", p.file),
        None => {
            println!("{} {}  {}", p.id, p.version, p.name);
            for n in &p.nodes {
                println!("  {}  {}", n.kind, n.label);
            }
        }
    }
}
