//! Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): the list, the editor's
//! save, **Try it**, the Records tab and its CSV, for every adapter.
//!
//! Records are checked with the Form trigger's own rules
//! ([`flow_nodes::nodes::form::validate`]), so a mini app refuses exactly
//! what a Form trigger's page refuses, in the same words. An app linked to
//! events (Phase 1b) gets each record's event, status and seats from the
//! store, in the insert's own transaction.

use std::collections::HashSet;

use flow_nodes::nodes::form;
use flow_store::mini_apps::NewRecord;
pub use flow_store::mini_apps::{
    MiniApp, MiniAppRecord, MiniAppSettings, MiniAppSummary, RecordQuery, RecordSource,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::db::{AppResult, Db};
use crate::events::{self, Event, RecordStatus};

/// What **Try it** (and later the page) shows after a submission.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Submitted {
    pub record: MiniAppRecord,
    /// The event it's for, as it stands after this record.
    pub event: Option<Event>,
    /// The thank-you message with its `{{…}}` filled in, or "Sorry,
    /// *Gala Night* is full" when the record got no seat.
    pub message: String,
}

/// Fills `{{confirmation}}`, `{{status}}`, `{{event.name}}`,
/// `{{event.starts}}`, `{{event.ends}}`, `{{event.location}}` and
/// `{{event.seats_left}}` in a thank-you message. Without an event the
/// event ones are empty.
pub fn fill_thanks(template: &str, record: &MiniAppRecord, event: Option<&Event>) -> String {
    let status = record.status.map(RecordStatus::as_str).unwrap_or("");
    let mut out = template
        .replace("{{confirmation}}", &record.confirmation)
        .replace("{{status}}", status);
    let values = event.map(events::template_values);
    for key in ["name", "starts", "ends", "location", "seats_left"] {
        let v = values.as_ref().map_or(String::new(), |v| match &v[key] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        });
        out = out.replace(&format!("{{{{event.{key}}}}}"), &v);
    }
    out
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct RecordColumn {
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct RecordPage {
    pub records: Vec<MiniAppRecord>,
    /// Pass as `after` for the next page; null on the last.
    pub next: Option<String>,
    /// How many records match the filters, across every page.
    #[ts(type = "number")]
    pub total: i64,
    /// Current fields followed by retired fields from recorded revisions.
    pub columns: Vec<RecordColumn>,
}

fn record_columns(store: &flow_store::Store, id: &str) -> flow_store::Result<Vec<RecordColumn>> {
    let current = store.mini_app_revision(id, None)?;
    let history = store.record_field_history(id, current.revision)?;
    let mut seen = HashSet::new();
    let mut columns = Vec::new();
    for (revision, fields) in std::iter::once(current.fields).chain(history).enumerate() {
        for field in form::fields(&serde_json::json!({ "fields": fields })) {
            if seen.insert(field.name.clone()) {
                let label = if revision == 0 {
                    field.label
                } else {
                    format!("{} (retired)", field.label)
                };
                columns.push(RecordColumn {
                    name: field.name,
                    label,
                });
            }
        }
    }
    Ok(columns)
}

/// A mini app as the editor sends it: no id yet for a new one.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MiniAppDraft {
    pub id: Option<String>,
    pub name: String,
    /// Empty for a new app: made from the name.
    pub slug: String,
    pub fields: Value,
    pub settings: MiniAppSettings,
}

/// What deleting a mini app took with it.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MiniAppDeleted {
    #[ts(type = "number")]
    pub records: i64,
}

/// The mini apps service.
#[derive(Clone)]
pub struct MiniApps {
    pub(crate) db: Db,
}

/// Checks `values` with the Form trigger's rules against a revision's
/// `fields`: the typed values, or each wrong field and what's wrong.
pub fn check(fields: &Value, values: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let fields = form::fields(&serde_json::json!({ "fields": fields }));
    form::validate(&fields, values).map_err(|wrong| form::describe(&fields, &wrong))
}

impl MiniApps {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub async fn list(&self) -> AppResult<Vec<MiniAppSummary>> {
        self.db.call(|s| s.mini_apps()).await
    }

    pub async fn get(&self, id: &str) -> AppResult<MiniApp> {
        let id = id.to_string();
        self.db.call(move |s| s.mini_app(&id)).await
    }

    /// Creates the app (no id) or saves it; a new revision only when its
    /// fields or settings changed.
    pub async fn save(&self, draft: MiniAppDraft) -> AppResult<MiniApp> {
        let fields = match draft.fields {
            Value::Null => Value::Array(Vec::new()),
            f => f,
        };
        self.db
            .call(move |s| match &draft.id {
                None => s.create_mini_app(&draft.name, &draft.slug, &fields, &draft.settings),
                Some(id) => s.save_mini_app(id, &draft.name, &draft.slug, &fields, &draft.settings),
            })
            .await
    }

    /// Deletes an app with its records. Workflows can't use a mini app
    /// yet; when **Mini app submitted** and **Add to mini app** arrive
    /// (Phase 3), this refuses while one does.
    pub async fn delete(&self, id: &str) -> AppResult<MiniAppDeleted> {
        let id = id.to_string();
        let records = self.db.call(move |s| s.delete_mini_app(&id)).await?;
        Ok(MiniAppDeleted { records })
    }

    /// Adds a record from the app's page or **Try it**, checked against the
    /// current revision, and says what the guest sees next.
    pub async fn submit(&self, id: &str, values: Map<String, Value>) -> AppResult<Submitted> {
        let record = self.add(id, None, values, RecordSource::Page, None).await?;
        let rec = record.clone();
        let (settings, event) = self
            .db
            .call(move |s| {
                let settings = s
                    .mini_app_revision(&rec.app_id, Some(rec.revision))?
                    .settings;
                let event = match &rec.event_id {
                    Some(e) => Some(s.event(e)?),
                    None => None,
                };
                Ok((settings, event))
            })
            .await?;
        let message = match (record.status, &event) {
            (Some(RecordStatus::Full), Some(e)) => {
                flow_store::mini_apps::full_message(&e.name, record.reason)
            }
            _ => fill_thanks(&settings.thanks, &record, event.as_ref()),
        };
        Ok(Submitted {
            record,
            event,
            message,
        })
    }

    /// Adds a record checked against `revision` (the current one if
    /// `None`). Every source goes through here.
    pub async fn add(
        &self,
        id: &str,
        revision: Option<i64>,
        values: Map<String, Value>,
        source: RecordSource,
        source_run: Option<String>,
    ) -> AppResult<MiniAppRecord> {
        let id = id.to_string();
        self.db
            .call(move |s| {
                let revision = match revision {
                    Some(r) => r,
                    None => s.mini_app_revision(&id, None)?.revision,
                };
                s.add_record(
                    NewRecord {
                        app_id: &id,
                        revision,
                        values: &values,
                        source,
                        source_run: source_run.as_deref(),
                    },
                    &check,
                )
            })
            .await
    }

    pub async fn records(&self, id: &str, query: RecordQuery) -> AppResult<RecordPage> {
        let id = id.to_string();
        self.db
            .call(move |s| {
                let columns = record_columns(s, &id)?;
                let flow_store::mini_apps::RecordPage {
                    records,
                    next,
                    total,
                } = s.records(&id, &query)?;
                Ok(RecordPage {
                    records,
                    next,
                    total,
                    columns,
                })
            })
            .await
    }

    /// The records matching `query`'s filters as CSV, using the same
    /// columns as Records across every page and filter.
    pub async fn records_csv(&self, id: &str, query: RecordQuery) -> AppResult<String> {
        let id = id.to_string();
        let (columns, records) = self
            .db
            .call(move |s| Ok((record_columns(s, &id)?, s.all_records(&id, &query)?)))
            .await?;
        Ok(records_csv(&columns, &records))
    }

    pub async fn delete_record(&self, id: &str) -> AppResult<()> {
        let id = id.to_string();
        self.db.call(move |s| s.delete_record(&id)).await
    }
}

/// `confirmed`, `full (no seats)` or `full (closed)`; empty with no event.
pub fn status_text(r: &MiniAppRecord) -> String {
    match (r.status, r.reason) {
        (None, _) => String::new(),
        (Some(RecordStatus::Confirmed), _) => "confirmed".into(),
        (Some(RecordStatus::Full), Some(events::FullReason::NoSeats)) => "full (no seats)".into(),
        (Some(RecordStatus::Full), Some(events::FullReason::Closed)) => "full (closed)".into(),
        (Some(RecordStatus::Full), None) => "full".into(),
    }
}

/// Records as CSV: Confirmation, one column per field (by label), Status
/// when any record names an event, Source and Received (UTC). Fields a
/// record's revision didn't have are empty. Lines end in CRLF, as
/// spreadsheet apps expect.
fn records_csv(fields: &[RecordColumn], records: &[MiniAppRecord]) -> String {
    let status = records.iter().any(|r| r.status.is_some());
    let mut out = String::new();
    let mut header = vec!["Confirmation".to_string()];
    header.extend(fields.iter().map(|f| f.label.clone()));
    if status {
        header.push("Status".into());
    }
    header.extend(["Source".into(), "Received (UTC)".into()]);
    push_row(&mut out, &header);
    for r in records {
        let mut row = vec![r.confirmation.clone()];
        row.extend(fields.iter().map(|f| cell_text(r.values.get(&f.name))));
        if status {
            row.push(status_text(r));
        }
        row.push(
            serde_json::to_value(r.source)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
        );
        row.push(
            chrono::DateTime::from_timestamp_millis(r.created_at)
                .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_default(),
        );
        push_row(&mut out, &row);
    }
    out
}

/// An answer as a cell: choices joined with `, `, ticks as Yes or No.
pub fn cell_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => if *b { "Yes" } else { "No" }.into(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| cell_text(Some(x)))
            .collect::<Vec<_>>()
            .join(", "),
        Some(other) => other.to_string(),
    }
}

fn push_row(out: &mut String, cells: &[String]) {
    let line: Vec<String> = cells.iter().map(|c| csv_cell(c)).collect();
    out.push_str(&line.join(","));
    out.push_str("\r\n");
}

/// One CSV cell: quoted when it holds a comma, a quote or a line break
/// (quotes doubled). A cell a spreadsheet would run as a formula (`=…`,
/// `@…`, or `+`/`-` not starting a number) gets a leading `'`.
pub fn csv_cell(text: &str) -> String {
    let formula = match text.chars().next() {
        Some('=' | '@' | '\t' | '\r') => true,
        Some('+' | '-') => !text[1..]
            .trim_start()
            .starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '('),
        _ => false,
    };
    let text = if formula {
        format!("'{text}")
    } else {
        text.to_string()
    };
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_quoted_only_when_they_need_it() {
        assert_eq!(csv_cell("Ada"), "Ada");
        assert_eq!(csv_cell("Lee, Ada"), "\"Lee, Ada\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_cell("line one\nline two"), "\"line one\nline two\"");
        assert_eq!(csv_cell("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(csv_cell("+65 6123 4567"), "+65 6123 4567");
        assert_eq!(csv_cell("-cmd"), "'-cmd");
        assert_eq!(cell_text(Some(&serde_json::json!(["a", "b"]))), "a, b");
        assert_eq!(cell_text(Some(&serde_json::json!(true))), "Yes");
        assert_eq!(cell_text(Some(&serde_json::json!(3))), "3");
    }
}
