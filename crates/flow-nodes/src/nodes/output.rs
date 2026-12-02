use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{input, out, scope_with_input};
use crate::{FsPolicy, NodeContext, NodeError, NodeExecutor, Notifier, Ports, template};

/// Shows a value. It has no output ports; the `display` entry it returns is
/// what the UI (and later the Preview page) renders.
pub struct Display;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DisplayConfig {
    pub title: String,
    /// `auto`, `markdown`, `json`, `text` or `table` (a list of rows);
    /// `auto` picks text for strings and JSON for everything else.
    pub format: String,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            title: "Result".into(),
            format: "auto".into(),
        }
    }
}

#[async_trait]
impl NodeExecutor for Display {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        _ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let DisplayConfig { title, format } = crate::config::parse(config)?;
        let value = input(&inputs);
        let format = match format.as_str() {
            "auto" => match &value {
                Value::String(_) => "text",
                _ => "json",
            },
            other => other,
        };
        Ok(out(
            "display",
            json!({ "title": title, "format": format, "value": value }),
        ))
    }
}

/// Writes its input to a file inside the allowed folders and reports the
/// path on `written`. Text is written as is, anything else as JSON; in
/// append mode each write ends with a newline (JSON as one line each, so
/// the file is JSON Lines).
pub struct WriteFile(pub FsPolicy);

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WriteFileConfig {
    /// A template; relative paths go in the default folder.
    pub path: String,
    pub append: bool,
    /// `auto`, `text` or `json`; `auto` writes strings as text and
    /// everything else as JSON.
    pub format: String,
}

impl Default for WriteFileConfig {
    fn default() -> Self {
        Self {
            path: "output.txt".into(),
            append: false,
            format: "auto".into(),
        }
    }
}

/// What `WriteFile` puts in the file for `value`.
fn file_contents(value: &Value, format: &str, append: bool) -> Result<String, NodeError> {
    let as_json = match format {
        "json" => true,
        "text" => false,
        "auto" => !value.is_string(),
        other => return Err(NodeError(format!("unknown format `{other}`"))),
    };
    let mut contents = match value {
        Value::String(s) if !as_json => s.clone(),
        Value::Null if !as_json => String::new(),
        v if append => serde_json::to_string(v).map_err(|e| NodeError(e.to_string()))?,
        v => serde_json::to_string_pretty(v).map_err(|e| NodeError(e.to_string()))?,
    };
    if (append || as_json) && !contents.ends_with('\n') {
        contents.push('\n');
    }
    Ok(contents)
}

#[async_trait]
impl NodeExecutor for WriteFile {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let WriteFileConfig {
            path,
            append,
            format,
        } = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let raw = template::render(&path, &scope)?;
        let contents = file_contents(&input(&inputs), &format, append)?;
        let path = self.0.writable(&raw)?;
        let result = if append {
            use tokio::io::AsyncWriteExt;
            let file = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .await;
            // A tokio File finishes writes on a background thread; flush so
            // the bytes are in the file before the node reports it written.
            match file {
                Ok(mut f) => match f.write_all(contents.as_bytes()).await {
                    Ok(()) => f.flush().await,
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            }
        } else {
            tokio::fs::write(&path, contents.as_bytes()).await
        };
        result.map_err(|e| NodeError(format!("can't write {}: {e}", path.display())))?;
        Ok(out(
            "written",
            json!({
                "path": path.display().to_string(),
                "bytes": contents.len(),
                "appended": append,
            }),
        ))
    }
}

/// Shows a desktop notification and reports what it sent on `notified`.
pub struct Notify(pub std::sync::Arc<dyn Notifier>);

/// Longer bodies are cut; notification centers truncate them anyway.
const MAX_NOTIFY_CHARS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotifyConfig {
    pub title: String,
    pub body: String,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            title: "Minicoder".into(),
            body: "{{ input }}".into(),
        }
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
        let NotifyConfig { title, body } = crate::config::parse(config)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let title = template::render(&title, &scope)?.trim().to_string();
        let body = template::render(&body, &scope)?.trim().to_string();
        if title.is_empty() && body.is_empty() {
            return Err(NodeError::new("the notification is empty"));
        }
        let title = if title.is_empty() {
            "Minicoder".to_string()
        } else {
            title
        };
        let body: String = body.chars().take(MAX_NOTIFY_CHARS).collect();
        self.0.notify(&title, &body).map_err(NodeError)?;
        Ok(out("notified", json!({ "title": title, "body": body })))
    }
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use std::sync::Arc;

    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;
    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        "output.display",
                        "Display",
                        Output,
                        "Show a result on the Preview page",
                        "monitor",
                    ),
                    vec![port("in", "Value", Any)],
                    vec![],
                ),
                vec![
                    ("title", text("Title", "Result", None)),
                    (
                        "format",
                        about(
                            choice(
                                "Format",
                                &["auto", "markdown", "json", "text", "table"],
                                "auto",
                            ),
                            "“table” shows a list of rows (objects or lists) as a table you can sort, filter and export as CSV.",
                        ),
                    ),
                ],
            ),
            |_| Arc::new(Display),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "output.write_file",
                        "Write file",
                        Output,
                        "Write data to a file",
                        "file-output",
                    ),
                    vec![port("in", "Data", Any)],
                    vec![],
                ),
                vec![
                    (
                        "path",
                        about(
                            text("Path", "output.txt", Some("template")),
                            "Relative paths go in ~/Minicoder. Full or ~/ paths must be in an allowed folder (~/Minicoder, Desktop, Documents, Downloads).",
                        ),
                    ),
                    (
                        "append",
                        about(
                            boolean("Append", false),
                            "Add to the end of the file, one entry per line, instead of replacing it.",
                        ),
                    ),
                    (
                        "format",
                        choice("Format", &["auto", "text", "json"], "auto"),
                    ),
                ],
            ),
            |deps| Arc::new(WriteFile(deps.fs.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "output.notify",
                        "Notify",
                        Output,
                        "Send a desktop notification",
                        "bell",
                    ),
                    vec![port("in", "Message", Text)],
                    vec![],
                ),
                vec![
                    ("title", text("Title", "Minicoder", Some("template"))),
                    ("body", text("Body", "{{ input }}", Some("template"))),
                ],
            ),
            |deps| Arc::new(Notify(deps.notifier.clone())),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests::TempDir;

    async fn write(policy: &FsPolicy, config: Value, value: Value) -> Result<Ports, NodeError> {
        let ctx = NodeContext::detached(json!({ "run": { "day": "mon" } }));
        WriteFile(policy.clone())
            .execute(out("in", value), &config, &ctx)
            .await
    }

    #[tokio::test]
    async fn write_file_writes_text_json_and_appends_lines() {
        let tmp = TempDir::new("write");
        let policy = FsPolicy::sandbox(&tmp.0);

        let got = write(
            &policy,
            json!({ "path": "reports/{{ run.day }}.md" }),
            json!("# Hi"),
        )
        .await
        .unwrap();
        let path = got["written"]["path"].as_str().unwrap().to_string();
        assert!(path.ends_with("reports/mon.md"), "{path}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Hi");
        assert_eq!(got["written"]["bytes"], 4);

        write(
            &policy,
            json!({ "path": "data.json" }),
            json!({ "a": [1, 2] }),
        )
        .await
        .unwrap();
        let text = std::fs::read_to_string(tmp.0.join("data.json")).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({ "a": [1, 2] })
        );

        let log = json!({ "path": "log.jsonl", "append": true });
        for n in [1, 2] {
            write(&policy, log.clone(), json!({ "n": n }))
                .await
                .unwrap();
        }
        let text = std::fs::read_to_string(tmp.0.join("log.jsonl")).unwrap();
        assert_eq!(text, "{\"n\":1}\n{\"n\":2}\n");

        let as_text = json!({ "path": "n.txt", "format": "text" });
        write(&policy, as_text, json!(42)).await.unwrap();
        assert_eq!(std::fs::read_to_string(tmp.0.join("n.txt")).unwrap(), "42");
    }

    #[derive(Default)]
    struct Recorded(std::sync::Mutex<Vec<(String, String)>>);

    impl Notifier for Recorded {
        fn notify(&self, title: &str, body: &str) -> Result<(), String> {
            if body == "fail" {
                return Err("no notification center".into());
            }
            self.0.lock().unwrap().push((title.into(), body.into()));
            Ok(())
        }
    }

    #[tokio::test]
    async fn notify_renders_and_sends_through_the_notifier() {
        let seen = std::sync::Arc::new(Recorded::default());
        let node = Notify(seen.clone());
        let ctx = NodeContext::detached(json!({ "run": { "day": "mon" } }));
        let config = json!({ "title": "Report for {{ run.day }}", "body": "{{ input }}" });
        let got = node
            .execute(out("in", json!(" 3 new issues ")), &config, &ctx)
            .await
            .unwrap();
        assert_eq!(
            got["notified"],
            json!({ "title": "Report for mon", "body": "3 new issues" })
        );
        let long = "x".repeat(5000);
        node.execute(out("in", json!(long)), &json!({ "title": "" }), &ctx)
            .await
            .unwrap();
        {
            let seen = seen.0.lock().unwrap();
            assert_eq!(seen[0], ("Report for mon".into(), "3 new issues".into()));
            assert_eq!(seen[1].0, "Minicoder");
            assert_eq!(seen[1].1.len(), MAX_NOTIFY_CHARS);
        }

        let err = node
            .execute(out("in", json!("")), &json!({ "title": "" }), &ctx)
            .await
            .unwrap_err();
        assert_eq!(err.0, "the notification is empty");
        let err = node
            .execute(out("in", json!("fail")), &json!({}), &ctx)
            .await
            .unwrap_err();
        assert_eq!(err.0, "no notification center");

        // The default notifier drops everything without failing.
        let quiet = Notify(std::sync::Arc::new(crate::NoNotifier));
        assert!(
            quiet
                .execute(out("in", json!("hi")), &json!({}), &ctx)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn write_file_refuses_paths_outside_its_folders() {
        let tmp = TempDir::new("write-out");
        let policy = FsPolicy::sandbox(tmp.0.join("inside"));
        let err = write(&policy, json!({ "path": "../x.txt" }), json!("x"))
            .await
            .unwrap_err();
        assert!(err.0.contains(".."), "{err}");
        let outside = tmp.0.join("x.txt");
        let err = write(
            &policy,
            json!({ "path": outside.to_str().unwrap() }),
            json!("x"),
        )
        .await
        .unwrap_err();
        assert!(err.0.contains("outside"), "{err}");
        assert!(!outside.exists());
        let err = write(&FsPolicy::default(), json!({}), json!("x"))
            .await
            .unwrap_err();
        assert!(err.0.contains("file access is off"), "{err}");
    }
}
