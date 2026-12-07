//! Mini app templates (docs/MINI-APPS-PLAN.md, Phase 2): the built-in
//! ones (**RSVP**, **Contact**, **Event sign-up**, **Bug report**,
//! **Feedback**) and the user's own, kept by **Save as template**.
//!
//! The built-in list is `mini_app_templates.json`, the same list the UI
//! keeps in `ui/src/lib/mini-app-templates.ts`
//! (`ui/tests/mini-app-templates.test.mjs` checks they match), so the CLI
//! and `flow-server` offer exactly what the gallery does.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::db::AppResult;
pub use flow_store::mini_app_templates::MiniAppTemplate;
use flow_store::mini_apps::MiniAppSettings;

use crate::mini_apps::MiniApps;

/// A template that comes with MiniCoder.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BuiltinTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub fields: Value,
    pub settings: MiniAppSettings,
}

/// What **New mini app** offers: the built-in templates, then the user's.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TemplateList {
    pub builtin: Vec<BuiltinTemplate>,
    pub yours: Vec<MiniAppTemplate>,
}

/// The built-in templates, in the gallery's order.
pub fn builtin() -> Vec<BuiltinTemplate> {
    serde_json::from_str(include_str!("mini_app_templates.json"))
        .expect("mini_app_templates.json is valid")
}

/// A template's settings without the events it was linked to: those are
/// the app's own, and making an app from the template asks again.
fn unlinked(mut settings: MiniAppSettings) -> MiniAppSettings {
    settings.event.event_id = None;
    settings.event.event_ids.clear();
    settings
}

impl MiniApps {
    pub async fn templates(&self) -> AppResult<TemplateList> {
        let yours = self.db.call(|s| s.mini_app_templates()).await?;
        Ok(TemplateList {
            builtin: builtin(),
            yours,
        })
    }

    /// **Save as template**: the fields and settings as they are now, under
    /// `name`, without the linked events.
    pub async fn save_template(
        &self,
        name: String,
        fields: Value,
        settings: MiniAppSettings,
    ) -> AppResult<MiniAppTemplate> {
        let settings = unlinked(settings);
        self.db
            .call(move |s| s.create_mini_app_template(&name, &fields, &settings))
            .await
    }

    pub async fn rename_template(&self, id: String, name: String) -> AppResult<MiniAppTemplate> {
        self.db
            .call(move |s| s.rename_mini_app_template(&id, &name))
            .await
    }

    pub async fn delete_template(&self, id: String) -> AppResult<()> {
        self.db.call(move |s| s.delete_mini_app_template(&id)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_nodes::nodes::form;

    #[test]
    fn builtin_templates_are_the_ones_the_plan_names_and_each_is_a_valid_form() {
        let list = builtin();
        let names: Vec<_> = list.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            ["RSVP", "Contact", "Event sign-up", "Bug report", "Feedback"]
        );
        for t in &list {
            let raw = t.fields.as_array().unwrap();
            let fields = form::fields(&serde_json::json!({ "fields": t.fields }));
            assert_eq!(
                fields.len(),
                raw.len(),
                "{}: every field has its own key",
                t.name
            );
            for f in raw {
                let ty = f["type"].as_str().unwrap();
                assert!(
                    form::FIELD_TYPES.contains(&ty) || ty == "event",
                    "{}: unknown type {ty}",
                    t.name
                );
            }
        }
        let rsvp = &list[0];
        let keys: Vec<_> = rsvp
            .fields
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            keys,
            ["patron_name", "email", "contact_number", "event", "guests"]
        );
        assert_eq!(
            rsvp.settings.event.mode,
            flow_store::events::EventMode::GuestPicks
        );
    }
}
