//! Built-in node types. For now this is the catalog the palette renders;
//! execution logic lands with the engine (M2).

use flow_core::{NodeCategory, NodeDescriptor};

#[rustfmt::skip]
const CATALOG: &[(&str, &str, NodeCategory, &str, &str)] = {
    use NodeCategory::*;
    &[
        ("trigger.manual", "Manual trigger", Trigger, "Start a run by hand, with an input form", "play"),
        ("trigger.schedule", "Schedule", Trigger, "Run on a cron schedule", "clock"),
        ("trigger.webhook", "Webhook", Trigger, "Run when a local HTTP endpoint is called", "webhook"),
        ("trigger.file_watch", "File watcher", Trigger, "Run when files in a folder change", "folder-open"),
        ("ai.prompt", "Prompt", Ai, "Send a prompt to an LLM and stream the reply", "sparkles"),
        ("ai.agent", "Agent", Ai, "An LLM that can call other nodes as tools", "bot"),
        ("ai.classify", "Classify", Ai, "Sort input into one of several labels", "tags"),
        ("ai.extract", "Extract", Ai, "Pull structured JSON out of text", "scan-text"),
        ("ai.summarize", "Summarize", Ai, "Condense long text", "align-left"),
        ("ai.embed", "Embed", Ai, "Turn text into a vector embedding", "binary"),
        ("logic.if", "If", Logic, "Branch on a condition", "git-branch"),
        ("logic.switch", "Switch", Logic, "Route to one of many branches", "split"),
        ("logic.loop", "Loop", Logic, "Run a branch for each item in a list", "repeat"),
        ("logic.merge", "Merge", Logic, "Wait for branches and combine them", "merge"),
        ("logic.delay", "Delay", Logic, "Pause for a set time", "timer"),
        ("logic.code", "Code", Logic, "Run a sandboxed Rhai script", "code"),
        ("data.http", "HTTP request", Data, "Call any HTTP API", "globe"),
        ("data.transform", "Transform", Data, "Reshape data with a template", "shuffle"),
        ("data.set", "Set variable", Data, "Store a value for later nodes", "variable"),
        ("data.json_parse", "Parse JSON", Data, "Parse a string into JSON", "braces"),
        ("output.display", "Display", Output, "Show a result on the Preview page", "monitor"),
        ("output.write_file", "Write file", Output, "Write data to a file", "file-output"),
        ("output.notify", "Notify", Output, "Send a desktop notification", "bell"),
    ]
};

pub fn catalog() -> Vec<NodeDescriptor> {
    CATALOG
        .iter()
        .map(
            |&(kind, label, category, description, icon)| NodeDescriptor {
                kind: kind.into(),
                label: label.into(),
                category,
                description: description.into(),
                icon: icon.into(),
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn kinds_are_unique_and_prefixed_by_category() {
        let nodes = catalog();
        let kinds: HashSet<_> = nodes.iter().map(|n| n.kind.as_str()).collect();
        assert_eq!(kinds.len(), nodes.len());
        for n in &nodes {
            let prefix = match n.category {
                NodeCategory::Trigger => "trigger.",
                NodeCategory::Ai => "ai.",
                NodeCategory::Logic => "logic.",
                NodeCategory::Data => "data.",
                NodeCategory::Output => "output.",
            };
            assert!(n.kind.starts_with(prefix), "{} has wrong prefix", n.kind);
        }
    }
}
