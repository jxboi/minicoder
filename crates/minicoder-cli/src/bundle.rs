//! `export`, `import` and `templates`: `.minicoder` bundles from the
//! command line, over `flow_app::bundle` and `flow_app::templates`.

use std::io::{Read, Write};
use std::path::PathBuf;

use clap::Args;
use flow_app::AppServices;
use flow_core::ImportReport;

use crate::{Exit, Fail};

#[derive(Args)]
pub struct ExportArgs {
    /// The saved workflow's id or exact name.
    workflow: String,
    /// Where to write the bundle (`name.minicoder`). `-` or none: stdout.
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// A sentence saying what the workflow does, kept in the bundle.
    #[arg(short, long, default_value = "")]
    description: String,
}

#[derive(Args)]
pub struct ImportArgs {
    /// The `.minicoder` file. `-` reads stdin.
    #[arg(required_unless_present = "template", conflicts_with = "template")]
    file: Option<PathBuf>,
    /// Import a built-in template (see `templates`) instead of a file.
    #[arg(long, value_name = "ID")]
    template: Option<String>,
    /// Print the import report as JSON.
    #[arg(long)]
    json: bool,
}

pub async fn export(services: &AppServices, args: ExportArgs) -> Result<Exit, Fail> {
    let bundle = flow_app::bundle::export(&services.db, &args.workflow, &args.description)
        .await
        .map_err(Fail::usage)?;
    let bytes = flow_app::bundle::to_bytes(&bundle)?;
    match args.output.filter(|p| p.as_os_str() != "-") {
        Some(path) => {
            std::fs::write(&path, bytes)
                .map_err(|e| format!("couldn't write {}: {e}", path.display()))?;
            let subs = bundle.workflows.len();
            eprintln!(
                "Exported “{}”{} to {}",
                bundle.name,
                match subs {
                    0 => String::new(),
                    1 => " and the workflow it calls".into(),
                    n => format!(" and the {n} workflows it calls"),
                },
                path.display()
            );
            for c in &bundle.requires.connections {
                eprintln!(
                    "  needs connection `{}` (its value isn't in the file)",
                    c.name
                );
            }
            for s in &bundle.requires.mcp_servers {
                eprintln!("  needs MCP server “{}”", s.name);
            }
        }
        None => std::io::stdout()
            .write_all(&bytes)
            .map_err(|e| e.to_string())?,
    }
    Ok(Exit::Ok)
}

pub async fn import(services: &AppServices, args: ImportArgs) -> Result<Exit, Fail> {
    let report = match (&args.template, &args.file) {
        (Some(id), _) => flow_app::templates::use_template(&services.db, &services.mail, id).await,
        (None, Some(path)) => {
            let bytes = if path.as_os_str() == "-" {
                let mut buf = Vec::new();
                std::io::stdin()
                    .read_to_end(&mut buf)
                    .map_err(|e| e.to_string())?;
                buf
            } else {
                std::fs::read(path)
                    .map_err(|e| Fail::usage(format!("couldn't read {}: {e}", path.display())))?
            };
            let bundle = flow_app::bundle::parse(&bytes).map_err(Fail::usage)?;
            flow_app::bundle::import(&services.db, bundle).await
        }
        (None, None) => unreachable!("clap requires one"),
    }
    .map_err(Fail::usage)?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        print_report(&report);
    }
    Ok(Exit::Ok)
}

fn print_report(r: &ImportReport) {
    println!("Imported “{}” ({})", r.name, r.workflow_id);
    for w in r.imported.iter().skip(1) {
        println!("  with “{}” ({})", w.name, w.id);
    }
    let missing = !r.missing_connections.is_empty()
        || !r.missing_mcp_servers.is_empty()
        || !r.unknown_kinds.is_empty();
    if missing {
        println!("Not set up here yet:");
    }
    for c in &r.missing_connections {
        let kind = c
            .kind
            .map(|k| format!(" ({})", format!("{k:?}").to_lowercase()))
            .unwrap_or_default();
        println!(
            "  connection `{}`{kind}: add it in Settings → Connections",
            c.name
        );
    }
    for s in &r.missing_mcp_servers {
        let how = s
            .transport
            .as_deref()
            .map(|t| format!(" ({t})"))
            .unwrap_or_default();
        println!(
            "  MCP server “{}”{how}: add it in Settings → MCP servers",
            s.name
        );
    }
    for k in &r.unknown_kinds {
        println!("  node type `{k}`: this version of Minicoder doesn't have it");
    }
    for i in &r.issues {
        println!("  problem: {}", i.message);
    }
}

pub fn templates() -> Result<Exit, Fail> {
    for t in flow_app::templates::list() {
        println!("{}  {}", t.id, t.name);
        println!("    {}", t.description);
        let mut needs: Vec<String> = t
            .requires
            .connections
            .iter()
            .map(|c| format!("connection `{}`", c.name))
            .collect();
        needs.extend(
            t.requires
                .mcp_servers
                .iter()
                .map(|s| format!("MCP server “{}”", s.name)),
        );
        if !needs.is_empty() {
            println!("    needs {}", needs.join(", "));
        }
    }
    Ok(Exit::Ok)
}
