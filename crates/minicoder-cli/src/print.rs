//! What the CLI writes. Progress goes to stderr and results to stdout, so
//! `minicoder-cli run … > out.txt` captures only what the workflow showed.

use std::collections::HashMap;

use flow_core::Workflow;
use flow_core::run::{NodeStatus, RunRecord, RunStatus};
use flow_engine::RunEvent;
use flow_runtime::Shown;
use serde_json::{Value, json};

/// `output.notify` without a desktop: a line on stderr.
pub struct StderrNotifier;

impl flow_nodes::Notifier for StderrNotifier {
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        eprintln!("notify: {title}: {body}");
        Ok(())
    }
}

/// Node labels by id, as the editor shows them, with `catalog` (the
/// built-ins and the plugins' node types).
pub fn labels(wf: &Workflow, catalog: &[flow_core::NodeDescriptor]) -> HashMap<String, String> {
    let describe = |kind: &str| catalog.iter().find(|d| d.kind == kind);
    wf.nodes
        .iter()
        .map(|n| (n.id.clone(), flow_core::check::name_of(wf, describe, &n.id)))
        .collect()
}

/// How much progress to print.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Quiet,
    Normal,
    /// Also node logs and skipped nodes.
    Verbose,
}

/// One progress line for an event, if it deserves one.
pub fn progress(
    event: &RunEvent,
    labels: &HashMap<String, String>,
    detail: Detail,
) -> Option<String> {
    if detail == Detail::Quiet {
        return None;
    }
    let label = |id: &str| labels.get(id).cloned().unwrap_or_else(|| id.to_string());
    match event {
        // Inside a loop, one line per node (with its item count) is enough.
        RunEvent::NodeFinished {
            iteration: None,
            node,
            status,
            duration_ms,
            reason,
            iterations,
            ..
        } => {
            let times = iterations
                .map(|n| format!(", {n} items"))
                .unwrap_or_default();
            match status {
                NodeStatus::Done => {
                    Some(format!("  ✓ {}  {}{times}", label(node), ms(*duration_ms)))
                }
                NodeStatus::Failed => Some(format!("  ✗ {}  {}", label(node), ms(*duration_ms))),
                NodeStatus::Cancelled => Some(format!("  ■ {}  cancelled", label(node))),
                NodeStatus::Skipped if detail == Detail::Verbose => Some(match reason {
                    Some(r) => format!("  - {}  skipped: {r}", label(node)),
                    None => format!("  - {}  skipped", label(node)),
                }),
                NodeStatus::Skipped => None,
                // A finished node never reports Waiting; NodeWaiting covers it.
                NodeStatus::Waiting => None,
            }
        }
        RunEvent::NodeError {
            node,
            message,
            will_retry,
            attempt,
            ..
        } => Some(if *will_retry {
            format!(
                "  ! {}: {message} (attempt {attempt}, retrying)",
                label(node)
            )
        } else {
            format!("  ! {}: {message}", label(node))
        }),
        RunEvent::NodeWaiting { node, wait, .. } => {
            let message = if wait.is_notion_write() {
                "Review this Notion write in Preview or Inbox."
            } else {
                &wait.message
            };
            Some(format!("  ⏸ {}  waiting: {message}", label(node)))
        }
        RunEvent::NodeResumed { node, answer, .. } => Some(match answer {
            Some(a) => format!(
                "  ▶ {}  answered: {}",
                label(node),
                a.choice.as_deref().unwrap_or("(no choice)")
            ),
            None => format!("  ▶ {}  timed out", label(node)),
        }),
        RunEvent::NodeLog { node, line, .. } if detail == Detail::Verbose => {
            Some(format!("    {} | {line}", label(node)))
        }
        _ => None,
    }
}

pub fn ms(duration_ms: u64) -> String {
    if duration_ms < 1000 {
        format!("{duration_ms} ms")
    } else {
        format!("{:.1} s", duration_ms as f64 / 1000.0)
    }
}

pub fn status_word(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Succeeded => "succeeded",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
        RunStatus::Running => "running",
        RunStatus::Waiting => "waiting",
        RunStatus::Interrupted => "interrupted",
    }
}

pub fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// The closing line: status, time, tokens, run id.
pub fn summary(record: &RunRecord) -> String {
    let tokens = match record.total_tokens() {
        0 => String::new(),
        n => format!(", {n} tokens"),
    };
    let mut line = format!(
        "{} in {}{tokens} (run {})",
        status_word(record.status),
        ms(record.duration_ms),
        short(&record.id)
    );
    if let Some(error) = &record.error {
        line.push_str(&format!(": {error}"));
    }
    line
}

/// The machine-readable result, shaped like the webhook's "after run" reply.
pub fn result_json(record: &RunRecord, shown: &[Shown]) -> Value {
    json!({
        "ok": record.status == RunStatus::Succeeded,
        "runId": record.id,
        "workflowId": record.workflow_id,
        "status": record.status,
        "error": record.error,
        "durationMs": record.duration_ms,
        "tokens": record.total_tokens(),
        "outputs": shown,
    })
}

/// What Display nodes showed, for a person: one value bare, several under
/// their titles.
pub fn shown_text(shown: &[Shown]) -> String {
    match shown {
        [] => String::new(),
        [only] => text(&only.value),
        many => many
            .iter()
            .map(|s| {
                let title = s
                    .title
                    .as_str()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or(&s.node);
                format!("== {title}\n{}", text(&s.value))
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
    }
}

/// Strings print as they are; anything else as pretty JSON.
fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(node: &str, title: &str, value: Value) -> Shown {
        Shown {
            node: node.into(),
            title: json!(title),
            value,
            format: "text".into(),
        }
    }

    #[test]
    fn one_display_prints_bare_and_several_under_titles() {
        assert_eq!(shown_text(&[shown("a", "Answer", json!("42"))]), "42");
        assert_eq!(
            shown_text(&[
                shown("a", "Answer", json!("42")),
                shown("b", "", json!({ "n": 1 }))
            ]),
            "== Answer\n42\n\n== b\n{\n  \"n\": 1\n}"
        );
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(ms(12), "12 ms");
        assert_eq!(ms(1530), "1.5 s");
    }
}
