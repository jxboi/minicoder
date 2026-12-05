use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{as_text, input, out, scope_with_input, text};
use crate::{NodeContext, NodeError, NodeExecutor, Ports, template};

/// Shows a value. It has no output ports; the `display` entry it returns is
/// what the UI (and later the Preview page) renders.
pub struct Display;

#[async_trait]
impl NodeExecutor for Display {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let value = input(&inputs);
        let format = match text(config, "format", "auto") {
            "auto" => match &value {
                Value::String(_) => "text",
                _ => "json",
            },
            other => other,
        };
        Ok(out(
            "display",
            json!({ "title": text(config, "title", "Result"), "format": format, "value": value }),
        ))
    }
}

#[derive(Default)]
pub struct WriteFile {
    writes: Arc<Mutex<()>>,
}

#[async_trait]
impl NodeExecutor for WriteFile {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let raw = text(config, "path", "").trim();
        if raw.is_empty() {
            return Err(NodeError::new("Choose a path for the output file"));
        }
        let path = match raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            Some(rest) => std::env::home_dir()
                .ok_or_else(|| NodeError::new("Couldn't find your home folder"))?
                .join(rest),
            None => PathBuf::from(raw),
        };
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(NodeError::new("Enter a complete path to an output file"));
        }
        let append = config["append"].as_bool().unwrap_or(false);
        let mut contents = as_text(&input(&inputs));
        if append && !contents.ends_with('\n') {
            contents.push('\n');
        }
        let writes = self.writes.clone();
        let cancel = ctx.cancel.clone();
        let destination = path.display().to_string();
        tokio::task::spawn_blocking(move || {
            let _guard = writes
                .lock()
                .map_err(|_| io::Error::other("file writer unavailable"))?;
            if cancel.is_cancelled() {
                return Err(io::Error::other("run was cancelled"));
            }
            write_file(&path, contents.as_bytes(), append)
        })
        .await
        .map_err(|e| NodeError::new(format!("Couldn't write {destination}: {e}")))?
        .map_err(|e| NodeError::new(format!("Couldn't write {destination}: {e}")))?;
        ctx.log(format!("Wrote to {destination}"));
        Ok(Ports::new())
    }
}

fn write_file(path: &Path, contents: &[u8], append: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent folder"))?;
    fs::create_dir_all(parent)?;
    if append {
        return OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(contents);
    }
    let mut replacement = tempfile::NamedTempFile::new_in(parent)?;
    replacement.write_all(contents)?;
    replacement.persist(path)?;
    Ok(())
}

type SendNotification = dyn Fn(&str, &str) -> Result<(), NodeError> + Send + Sync;

pub struct Notify(Box<SendNotification>);

impl Notify {
    pub fn new(send: impl Fn(&str, &str) -> Result<(), NodeError> + Send + Sync + 'static) -> Self {
        Self(Box::new(send))
    }
}

#[async_trait]
impl NodeExecutor for Notify {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let title = text(config, "title", "Minicoder");
        let scope = scope_with_input(&ctx.scope, &inputs);
        let body = template::render(text(config, "body", "{{ input }}"), &scope)?;
        (self.0)(title, &body)?;
        Ok(Ports::new())
    }
}
