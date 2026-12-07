//! A user's own mini app templates (docs/MINI-APPS-PLAN.md, Phase 2):
//! **Save as template** keeps a mini app's fields and settings under a
//! name, and **New mini app** offers them under **Yours** beside the
//! built-in ones. A template isn't a mini app: it has no records, slug or
//! revisions, and making an app from it copies its fields and settings.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::mini_apps::MiniAppSettings;
use crate::{Result, Store, StoreError, now_ms};

/// One saved template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MiniAppTemplate {
    pub id: String,
    pub name: String,
    /// The Form trigger's field list, as a mini app keeps it.
    pub fields: Value,
    pub settings: MiniAppSettings,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

fn not_found(id: &str) -> StoreError {
    StoreError::Invalid(format!("mini app template `{id}` not found"))
}

fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("Give the template a name".into()));
    }
    Ok(name.to_string())
}

fn template_row(r: &rusqlite::Row) -> rusqlite::Result<(String, String, String, String, i64, i64)> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
    ))
}

fn parse(row: (String, String, String, String, i64, i64)) -> Result<MiniAppTemplate> {
    let (id, name, fields, settings, created_at, updated_at) = row;
    Ok(MiniAppTemplate {
        id,
        name,
        fields: serde_json::from_str(&fields)?,
        settings: serde_json::from_str(&settings)?,
        created_at,
        updated_at,
    })
}

impl Store {
    /// The user's templates, by name.
    pub fn mini_app_templates(&self) -> Result<Vec<MiniAppTemplate>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, fields, settings, created_at, updated_at
             FROM mini_app_templates ORDER BY name COLLATE NOCASE, created_at",
        )?;
        let rows = stmt.query_map([], template_row)?;
        rows.map(|r| parse(r?)).collect()
    }

    pub fn mini_app_template(&self, id: &str) -> Result<MiniAppTemplate> {
        let row = self
            .conn
            .query_row(
                "SELECT id, name, fields, settings, created_at, updated_at
                 FROM mini_app_templates WHERE id = ?1",
                [id],
                template_row,
            )
            .optional()?
            .ok_or_else(|| not_found(id))?;
        parse(row)
    }

    /// Keeps `fields` and `settings` as a new template.
    pub fn create_mini_app_template(
        &self,
        name: &str,
        fields: &Value,
        settings: &MiniAppSettings,
    ) -> Result<MiniAppTemplate> {
        let name = clean_name(name)?;
        if !fields.is_array() {
            return Err(StoreError::Invalid("A template's fields are a list".into()));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO mini_app_templates (id, name, fields, settings, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![
                id,
                name,
                serde_json::to_string(fields)?,
                serde_json::to_string(settings)?,
                now
            ],
        )?;
        self.mini_app_template(&id)
    }

    pub fn rename_mini_app_template(&self, id: &str, name: &str) -> Result<MiniAppTemplate> {
        let name = clean_name(name)?;
        let n = self.conn.execute(
            "UPDATE mini_app_templates SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, name, now_ms()],
        )?;
        if n == 0 {
            return Err(not_found(id));
        }
        self.mini_app_template(id)
    }

    /// Deletes a template. Apps made from it keep their fields.
    pub fn delete_mini_app_template(&self, id: &str) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM mini_app_templates WHERE id = ?1", [id])?;
        if n == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }
}

/// Phase 2: the user's templates.
pub(crate) const MIGRATION: &str = "
    CREATE TABLE mini_app_templates (
        id          TEXT PRIMARY KEY,
        name        TEXT NOT NULL,
        fields      TEXT NOT NULL,
        settings    TEXT NOT NULL,
        created_at  INTEGER NOT NULL,
        updated_at  INTEGER NOT NULL
    );";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn templates_save_rename_and_delete() {
        let store = Store::open_in_memory().unwrap();
        let fields = json!([{ "label": "Name", "name": "name", "type": "text", "required": true }]);
        let settings = MiniAppSettings {
            submit_label: "RSVP".into(),
            ..MiniAppSettings::default()
        };
        assert!(
            store
                .create_mini_app_template("  ", &fields, &settings)
                .is_err()
        );
        let b = store
            .create_mini_app_template("b list", &fields, &settings)
            .unwrap();
        let a = store
            .create_mini_app_template(" A list ", &fields, &settings)
            .unwrap();
        assert_eq!(a.name, "A list");
        let names: Vec<_> = store
            .mini_app_templates()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["A list", "b list"], "by name, case ignored");

        let renamed = store.rename_mini_app_template(&b.id, "Gala RSVP").unwrap();
        assert_eq!(renamed.name, "Gala RSVP");
        assert_eq!(renamed.fields, fields);
        assert_eq!(renamed.settings.submit_label, "RSVP");

        store.delete_mini_app_template(&a.id).unwrap();
        assert!(store.delete_mini_app_template(&a.id).is_err());
        assert!(store.rename_mini_app_template(&a.id, "x").is_err());
        assert_eq!(store.mini_app_templates().unwrap().len(), 1);
    }
}
