//! The templates gallery: the example workflows in `docs/examples`, as
//! bundles. `build.rs` embeds every example file; an example with a
//! top-level `description` is a template, and the others are there to be
//! called (a template's sub-workflows are found among all of them, by id
//! or name). Templates are bundled with the same [`bundle::build`] as an
//! export, so they list what they need the same way.

use std::sync::OnceLock;

use flow_core::{Bundle, ImportReport, Template, Workflow};
use serde_json::Value;

use crate::bundle;
use crate::db::{AppResult, Db};
use crate::mail::Mail;

include!(concat!(env!("OUT_DIR"), "/examples.rs"));

struct Example {
    /// The file's name without `.json`.
    id: String,
    description: Option<String>,
    workflow: Workflow,
}

fn examples() -> &'static [Example] {
    static ALL: OnceLock<Vec<Example>> = OnceLock::new();
    ALL.get_or_init(|| {
        EXAMPLES
            .iter()
            .filter_map(|(path, text)| {
                let value: Value = serde_json::from_str(text).ok()?;
                let workflow: Workflow = serde_json::from_value(value.clone()).ok()?;
                let file = path.rsplit('/').next().unwrap_or(path);
                Some(Example {
                    id: file.trim_end_matches(".json").to_string(),
                    description: value["description"]
                        .as_str()
                        .map(str::trim)
                        .filter(|d| !d.is_empty())
                        .map(String::from),
                    workflow,
                })
            })
            .collect()
    })
}

fn load(reference: &str) -> Option<Workflow> {
    let all = examples();
    all.iter()
        .find(|e| e.workflow.id == reference)
        .or_else(|| all.iter().find(|e| e.workflow.name == reference))
        .map(|e| e.workflow.clone())
}

/// The template `id` as a bundle.
pub fn bundle(id: &str) -> AppResult<Bundle> {
    let example = examples()
        .iter()
        .find(|e| e.id == id && e.description.is_some())
        .ok_or_else(|| format!("there's no template “{id}”"))?;
    bundle::build(
        &example.workflow,
        example.description.as_deref().unwrap_or_default(),
        load,
        &[],
        &[],
    )
}

/// Every template, by name.
pub fn list() -> Vec<Template> {
    let mut out: Vec<Template> = examples()
        .iter()
        .filter(|e| e.description.is_some())
        .filter_map(|e| {
            let b = bundle(&e.id).ok()?;
            let reads_message_text = |kind: &str| {
                std::iter::once(&b.workflow).chain(&b.workflows).any(|w| {
                    w.nodes
                        .iter()
                        .any(|node| node.kind == kind && node.config["replies"] == true)
                })
            };
            let outlook_message_text = reads_message_text(flow_nodes::nodes::outlook::KIND);
            let gmail_message_text = reads_message_text(flow_nodes::nodes::gmail::KIND);
            Some(Template {
                id: e.id.clone(),
                name: b.name,
                description: b.description,
                requires: b.requires,
                node_count: b.workflow.nodes.len() as u32,
                outlook_message_text,
                gmail_message_text,
                sub_workflows: b.workflows.into_iter().map(|w| w.name).collect(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Saves the template `id` as new workflows, like importing its bundle.
pub async fn use_template(db: &Db, mail: &Mail, id: &str) -> AppResult<ImportReport> {
    let mut template = bundle(id)?;
    if id == "morning-mail"
        && let Some(node) = template
            .workflow
            .nodes
            .iter_mut()
            .find(|node| node.kind == flow_nodes::nodes::outlook::KIND)
        && let Some((connection, inbox)) = mail.default_inbox().await
    {
        node.config["connection"] = connection.into();
        node.config["account"] = inbox.account.into();
        node.config["folder"] = inbox.id.into();
        node.config["folderName"] = inbox.name.into();
    }
    bundle::import(db, template).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_lists_only_the_current_morning_mail_template() {
        let templates = list();
        let morning_mail: Vec<_> = templates
            .iter()
            .filter(|template| template.name == "Morning mail")
            .map(|template| template.id.as_str())
            .collect();
        assert_eq!(morning_mail, ["morning-mail"]);
    }

    #[test]
    fn gallery_identifies_outlook_templates_that_run_the_reply_check() {
        let templates = list();
        let reply_check: Vec<_> = templates
            .iter()
            .filter(|template| template.outlook_message_text)
            .map(|template| template.id.as_str())
            .collect();
        assert_eq!(reply_check, ["outlook-replies"]);
        assert!(templates.iter().any(|t| t.id == "morning-mail"));
    }

    #[test]
    fn mail_templates_use_their_service_sign_in() {
        use flow_core::ConnectionKind;
        let templates = list();
        let gmail = templates.iter().find(|t| t.id == "gmail-replies").unwrap();
        assert!(gmail.gmail_message_text);
        assert_eq!(
            gmail.requires.connections[0].kind,
            Some(ConnectionKind::Google)
        );
        let outlook = templates
            .iter()
            .find(|t| t.id == "register-patron")
            .unwrap();
        assert!(!outlook.outlook_message_text);
        assert_eq!(
            outlook.requires.connections[0].kind,
            Some(ConnectionKind::Microsoft)
        );
        let patron = bundle("register-patron").unwrap();
        let email: Vec<_> = patron
            .workflow
            .nodes
            .iter()
            .filter(|node| node.kind == flow_nodes::kinds::MINI_APP_EMAIL)
            .collect();
        assert_eq!(email.len(), 2);
        assert!(email.iter().all(|node| node.config["approve"] == true));
    }

    /// Every example parses, ids are unique, and every template bundles
    /// (its calls all resolve among the examples).
    #[test]
    fn every_example_is_usable() {
        assert_eq!(examples().len(), EXAMPLES.len(), "an example didn't parse");
        let mut ids: Vec<&str> = examples().iter().map(|e| e.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(
            ids.len(),
            examples().len(),
            "two examples share a file name"
        );
        let templates = list();
        let wanted = examples()
            .iter()
            .filter(|e| e.description.is_some())
            .count();
        assert_eq!(templates.len(), wanted, "a template didn't bundle");
        assert!(templates.len() >= 4);
    }

    /// The gallery speaks to people: no repository paths, plan phases or
    /// milestone prefixes in a card's name or description.
    #[test]
    fn gallery_cards_have_no_internal_references() {
        for template in list() {
            let text = format!("{} {}", template.name, template.description);
            for internal in ["docs/", "PLAN", "Phase ", "M6 ·", ".md"] {
                assert!(
                    !text.contains(internal),
                    "template “{}” mentions {internal:?}: {text}",
                    template.name
                );
            }
        }
    }
}
