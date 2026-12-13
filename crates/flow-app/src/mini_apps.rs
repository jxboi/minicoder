//! Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): the list, the editor's
//! save, **Try it**, the Records tab and its CSV, for every adapter.
//!
//! Records are checked with the Form trigger's own rules
//! ([`flow_nodes::nodes::form::validate`]), so a mini app refuses exactly
//! what a Form trigger's page refuses, in the same words. An app linked to
//! events (Phase 1b) gets each record's event, status and seats from the
//! store, in the insert's own transaction.
//!
//! Phase 3 connects them to workflows. Every new record, from any source,
//! is written with the runs it owes each listening **Mini app submitted**
//! node (the store's starts), and [`dispatch`] hands those to the trigger
//! hub. [`MiniApps`] is also the [`MiniAppData`] the workflow nodes use.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use flow_core::Workflow;
use flow_nodes::kinds::{ASK, MINI_APP, MINI_APP_ADD, MINI_APP_EMAIL, MINI_APP_FIND};
use flow_nodes::mini_apps::{
    AddError, AppForm, EmailRequest, FieldError, MiniAppData, RunRef, submission,
};
use flow_nodes::nodes::form;
use flow_nodes::nodes::mini_app::SUBMITTED_PORTS;
use flow_store::Store;
pub use flow_store::mini_apps::{
    MiniApp, MiniAppDeleteResult, MiniAppDeleteState, MiniAppRecord, MiniAppSettings,
    MiniAppSummary, RecordQuery, RecordSource,
};
use flow_store::mini_apps::{NewRecord, PendingStart, StartOutcome};
use flow_trigger::{FireError, TriggerHub};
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

/// Fills `{{confirmation}}`, `{{customer_id}}`, `{{status}}`, `{{event.name}}`,
/// `{{event.starts}}`, `{{event.ends}}`, `{{event.location}}` and
/// `{{event.seats_left}}` in a thank-you message. Without an event the
/// event ones are empty.
pub fn fill_thanks(template: &str, record: &MiniAppRecord, event: Option<&Event>) -> String {
    let status = record.status.map(RecordStatus::as_str).unwrap_or("");
    let mut out = template
        .replace("{{confirmation}}", &record.confirmation)
        .replace(
            "{{customer_id}}",
            record.values["customer_id"].as_str().unwrap_or(""),
        )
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
    // The person's customer ID, when the form adds it (people, Phase 1).
    if current.settings.people.customer_id {
        seen.insert("customer_id".to_string());
        columns.push(RecordColumn {
            name: "customer_id".into(),
            label: "Customer ID".into(),
        });
    }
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

/// The mini apps service.
#[derive(Clone)]
pub struct MiniApps {
    pub(crate) db: Db,
    /// Where new records' runs start; set once the hub is built.
    hub: Arc<Mutex<Option<TriggerHub>>>,
    /// Where **Email the patron** queues its email (Phase 3b).
    outbox: Option<crate::outbox::Outbox>,
}

/// Checks `values` with the Form trigger's rules against a revision's
/// `fields`: the typed values, or each wrong field and what's wrong.
pub fn check(fields: &Value, values: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let fields = form::fields(&serde_json::json!({ "fields": fields }));
    form::validate(&fields, values).map_err(|wrong| form::describe(&fields, &wrong))
}

impl MiniApps {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            hub: Arc::default(),
            outbox: None,
        }
    }

    /// **Email the patron** sends through this outbox (the one Inbox
    /// approves from).
    pub fn with_outbox(mut self, outbox: crate::outbox::Outbox) -> Self {
        self.outbox = Some(outbox);
        self
    }

    /// The Email fields of `fields` (a revision's), in form order.
    pub fn email_fields(fields: &Value) -> Vec<form::FormField> {
        form::fields(&serde_json::json!({ "fields": fields }))
            .into_iter()
            .filter(|f| f.ty == "email")
            .collect()
    }

    async fn email_record(&self, req: EmailRequest) -> AppResult<flow_store::outbox::OutboxEmail> {
        let outbox = self
            .outbox
            .clone()
            .ok_or("sending mail isn't available here")?;
        let (app, record_id) = (req.app.clone(), req.record.clone());
        let (app, record, current, submission) = self
            .db
            .call(move |s| {
                let app = s.mini_app(&s.mini_app_id(&app)?)?;
                let record = s.record(&record_id)?;
                let current = s.mini_app_revision(&app.id, None)?;
                let (submission, _) = submission_of(s, &record)?;
                Ok((app, record, current, submission))
            })
            .await?;
        if record.app_id != app.id {
            return Err(format!(
                "that record isn't one of “{}”'s; connect the record from this app's Mini app submitted",
                app.name
            ));
        }
        // The address comes from the record's own Email field, and only
        // from there.
        let emails = Self::email_fields(&current.fields);
        let field = match req.to.as_str() {
            "" => emails
                .first()
                .ok_or_else(|| format!("“{}” has no Email field to send to", app.name))?,
            key => emails
                .iter()
                .find(|f| f.name == key)
                .ok_or_else(|| format!("To: “{}” has no Email field `{key}`", app.name))?,
        };
        let address = record.values[&field.name]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        if !flow_nodes::nodes::outlook::send::valid_address(&address) {
            return Err(format!(
                "record {} has no email address in {}",
                record.confirmation, field.label
            ));
        }
        let waitlisted = (
            if req.waitlist_subject.is_empty() {
                flow_nodes::nodes::mini_app::WAITLISTED_SUBJECT
            } else {
                &req.waitlist_subject
            },
            if req.waitlist_body.is_empty() {
                flow_nodes::nodes::mini_app::WAITLISTED_BODY
            } else {
                &req.waitlist_body
            },
        );
        let (subject, body) = flow_nodes::nodes::mini_app::compose_all(
            &submission,
            (&req.subject, &req.body),
            (&req.full_subject, &req.full_body),
            waitlisted,
        )
        .map_err(|e| e.0)?;
        let workflow = (!req.run.workflow_id.is_empty()).then_some(req.run.workflow_id);
        outbox
            .queue_for_record(crate::outbox::RecordEmail {
                key: format!(
                    "mini_app:{}:{}:{}:{}",
                    app.id,
                    record.id,
                    workflow.as_deref().unwrap_or(""),
                    req.node_id
                ),
                connection: req.connection,
                record_id: record.id,
                to: flow_store::outbox::Recipient {
                    name: String::new(),
                    address,
                },
                subject,
                body,
                workflow_id: workflow,
                run_id: (!req.run.run_id.is_empty()).then_some(req.run.run_id),
                approve: req.approve,
            })
            .await
    }

    /// Starts new records' runs on `hub` from now on.
    pub fn attach(&self, hub: TriggerHub) {
        *self.hub.lock().expect("hub") = Some(hub);
    }

    fn hub(&self) -> Option<TriggerHub> {
        self.hub.lock().expect("hub").clone()
    }

    /// Starts the runs owed so far (new records' and list changes'), once
    /// the hub is attached.
    pub async fn start_owed(&self) {
        if let Some(hub) = self.hub() {
            dispatch(&self.db, &hub).await;
        }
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

    pub async fn delete_state(&self, id: &str) -> AppResult<MiniAppDeleteState> {
        let id = id.to_string();
        self.db.call(move |s| s.mini_app_delete_state(&id)).await
    }

    /// Deletes the confirmed records and app, unless a workflow uses it.
    pub async fn delete(
        &self,
        id: &str,
        confirmed: MiniAppDeleteState,
    ) -> AppResult<MiniAppDeleteResult> {
        let id = id.to_string();
        self.db
            .call(move |s| {
                let users = s.mini_app_users(&id)?;
                if !users.is_empty() {
                    let name = s.mini_app(&id)?.name;
                    return Err(flow_store::StoreError::Invalid(in_use(&name, &users)));
                }
                s.delete_mini_app(&id, confirmed)
            })
            .await
    }

    /// Adds a practice record from **Try it**, checked against the
    /// current revision, and says what the guest sees next.
    pub async fn submit(&self, id: &str, values: Map<String, Value>) -> AppResult<Submitted> {
        let record = self
            .add(id, None, values, RecordSource::Practice, None)
            .await?;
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
        let position = match record.status {
            Some(RecordStatus::Waitlisted) => {
                let id = record.id.clone();
                self.db.call(move |s| s.waitlist_position(&id)).await?
            }
            _ => None,
        };
        let message = match (record.status, &event) {
            (Some(RecordStatus::Full), Some(e)) => {
                flow_store::mini_apps::full_message(&e.name, record.reason)
            }
            (Some(RecordStatus::Waitlisted), Some(e)) => waitlist_message(&e.name, position),
            _ => fill_thanks(&settings.thanks, &record, event.as_ref()),
        };
        Ok(Submitted {
            record,
            event,
            message,
        })
    }

    /// Adds a record checked against `revision` (the current one if
    /// `None`), and starts the runs it owes.
    pub async fn add(
        &self,
        id: &str,
        revision: Option<i64>,
        values: Map<String, Value>,
        source: RecordSource,
        source_run: Option<String>,
    ) -> AppResult<MiniAppRecord> {
        self.add_from(id, revision, values, source, source_run, None)
            .await
    }

    /// [`MiniApps::add`], from a run of `source_workflow`: its own
    /// **Mini app submitted** triggers don't start for the record. Every
    /// source goes through here.
    async fn add_from(
        &self,
        id: &str,
        revision: Option<i64>,
        values: Map<String, Value>,
        source: RecordSource,
        source_run: Option<String>,
        source_workflow: Option<String>,
    ) -> AppResult<MiniAppRecord> {
        let id = id.to_string();
        let record = self
            .db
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
                        source_workflow: source_workflow.as_deref(),
                    },
                    &check,
                )
            })
            .await?;
        if let Some(hub) = self.hub() {
            dispatch(&self.db, &hub).await;
        }
        Ok(record)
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
        self.db.call(move |s| s.delete_record(&id)).await?;
        // Promotions it made owe List changed runs.
        self.start_owed().await;
        Ok(())
    }
}

/// "*Gala RSVP* is used by *Register patron*: …": why it can't be deleted.
fn in_use(name: &str, users: &[String]) -> String {
    let list = match users {
        [one] => format!("“{one}”"),
        [rest @ .., last] => format!(
            "{} and “{last}”",
            rest.iter()
                .map(|u| format!("“{u}”"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        [] => String::new(),
    };
    format!(
        "“{name}” is used by {list}. Remove its Mini app nodes there first, or delete those workflows."
    )
}

/// An event as `{{event.*}}` sees it, plus its quota.
fn event_json(e: &Event) -> Value {
    let mut v = events::template_values(e);
    v["quota"] = serde_json::json!(e.quota);
    v
}

/// What **Mini app submitted** emits for `record` (see
/// [`flow_nodes::mini_apps::submission`]), and a line for History.
pub(crate) fn submission_of(
    s: &Store,
    record: &MiniAppRecord,
) -> flow_store::Result<(Value, String)> {
    let event = match &record.event_id {
        Some(id) => event_json(&s.event(id)?),
        None => Value::Null,
    };
    let whole = serde_json::to_value(record)?;
    let source = whole["source"].as_str().unwrap_or("").to_string();
    let detail = match &record.status {
        Some(status) => format!("{} from {source}, {}", record.confirmation, status.as_str()),
        None => format!("{} from {source}", record.confirmation),
    };
    let mut out = submission(&whole, event);
    // A waitlisted record's place in line (Phase 4), for templates.
    out["position"] = serde_json::json!(s.waitlist_position(&record.id)?);
    Ok((out, detail))
}

/// What a start's run gets as input, and its one-line detail: a record as
/// **Mini app submitted** emits it, or a list change as **List changed**
/// does.
pub fn start_input(
    s: &Store,
    id: &str,
    kind: flow_store::mini_apps::StartKind,
) -> flow_store::Result<(Value, String)> {
    match kind {
        flow_store::mini_apps::StartKind::Record => submission_of(s, &s.record(id)?),
        flow_store::mini_apps::StartKind::ListChange => {
            let (mut input, detail) = s.list_change_submission(id)?;
            // The event the record is for now: after a carry-over, the new one.
            input["event"] = match input["record"]["eventId"].as_str() {
                Some(e) => event_json(&s.event(e)?),
                None => Value::Null,
            };
            Ok((input, detail))
        }
    }
}

/// Starts the runs new records owe, on `hub`: each pending start is
/// claimed once and becomes a run of its workflow's **Mini app
/// submitted** node. One the hub can't take yet (too many runs going) is
/// tried again a second later; one whose workflow can't run is dropped
/// with the reason.
pub async fn dispatch(db: &Db, hub: &TriggerHub) {
    let claimed = match db.call(|s| s.claim_starts()).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("couldn't read the mini app runs to start: {e}");
            return;
        }
    };
    let mut retry = false;
    for start in claimed {
        let (record_id, kind) = (start.record_id.clone(), start.kind);
        let input = db.call(move |s| start_input(s, &record_id, kind)).await;
        let outcome = match input {
            Err(reason) => StartOutcome::Dropped { reason },
            Ok((input, detail)) => {
                match hub.fire(&start.workflow_id, &start.node_id, input, detail) {
                    Ok(run_id) => StartOutcome::Started { run_id },
                    Err(FireError::Busy) => {
                        retry = true;
                        StartOutcome::Retry
                    }
                    Err(e) => StartOutcome::Dropped {
                        reason: e.to_string(),
                    },
                }
            }
        };
        settle(db, start, outcome).await;
    }
    if retry {
        let (db, hub) = (db.clone(), hub.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            dispatch_boxed(db, hub).await;
        });
    }
}

fn dispatch_boxed(db: Db, hub: TriggerHub) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move { dispatch(&db, &hub).await })
}

async fn settle(db: &Db, start: PendingStart, outcome: StartOutcome) {
    if let Err(e) = db.call(move |s| s.settle_start(&start, &outcome)).await {
        eprintln!("couldn't save a mini app run's start: {e}");
    }
}

/// What's wrong with `workflow`'s mini app nodes, one line each: a mini
/// app that's gone, an edge to or from a field the app's current revision
/// doesn't have, or a template naming one (`{{ nodes.<id>.output.<key> }}`).
/// Turning triggers on refuses a workflow with any.
pub fn check_workflow(s: &Store, workflow: &Workflow) -> Vec<String> {
    let mut problems = Vec::new();
    for node in &workflow.nodes {
        let asks_app = node.kind == ASK
            && !node.config["miniApp"]
                .as_str()
                .unwrap_or("")
                .trim()
                .is_empty();
        if node.kind != MINI_APP
            && node.kind != MINI_APP_ADD
            && node.kind != MINI_APP_EMAIL
            && node.kind != MINI_APP_FIND
            && !asks_app
        {
            continue;
        }
        let label = node.label.clone().unwrap_or_else(|| node.id.clone());
        let bound = node.config["miniApp"].as_str().unwrap_or("").trim();
        if bound.is_empty() {
            problems.push(format!("{label}: pick a mini app"));
            continue;
        }
        let Ok(app) = s.mini_app_id(bound).and_then(|id| s.mini_app(&id)) else {
            problems.push(format!("{label}: there's no mini app “{bound}”"));
            continue;
        };
        let keys: Vec<String> = form::fields(&serde_json::json!({ "fields": app.fields }))
            .into_iter()
            .map(|f| f.name)
            .collect();
        if asks_app {
            continue;
        }
        if node.kind == MINI_APP_FIND {
            // Each filter must name one of the app's fields.
            let mut missing: Vec<String> = node.config["filters"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f["field"].as_str())
                .map(str::trim)
                .filter(|k| !k.is_empty() && !keys.iter().any(|key| key == k))
                .map(str::to_string)
                .collect();
            missing.sort();
            missing.dedup();
            for key in missing {
                problems.push(format!("{label}: “{}” has no field `{key}`", app.name));
            }
            continue;
        }
        if node.kind == MINI_APP_EMAIL {
            // Only to the record's own address: To must be an Email field.
            let emails = MiniApps::email_fields(&app.fields);
            match node.config["to"].as_str().unwrap_or("").trim() {
                "" if emails.is_empty() => problems.push(format!(
                    "{label}: “{}” has no Email field to send to",
                    app.name
                )),
                "" => {}
                to if !emails.iter().any(|f| f.name == to) => problems.push(format!(
                    "{label}: To must be one of “{}”'s Email fields, not `{to}`",
                    app.name
                )),
                _ => {}
            }
            continue;
        }
        let known = |port: &str| keys.iter().any(|k| k == port);
        let mut missing = Vec::new();
        for e in &workflow.edges {
            if e.source == node.id && !SUBMITTED_PORTS.contains(&e.source_port.as_str()) {
                missing.push(e.source_port.clone());
            }
            if e.target == node.id && e.target_port != "values" {
                missing.push(e.target_port.clone());
            }
        }
        if node.kind == MINI_APP {
            let prefix = format!("nodes.{}.output.", node.id);
            for other in &workflow.nodes {
                let text = other.config.to_string();
                for (at, _) in text.match_indices(&prefix) {
                    let key: String = text[at + prefix.len()..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if !SUBMITTED_PORTS.contains(&key.as_str()) {
                        missing.push(key);
                    }
                }
            }
        }
        missing.retain(|k| !known(k));
        missing.sort();
        missing.dedup();
        for key in missing {
            problems.push(format!("{label}: “{}” has no field `{key}`", app.name));
        }
    }
    problems
}

#[async_trait]
impl MiniAppData for MiniApps {
    async fn summary(&self, app: &str, event: &str) -> Result<Value, String> {
        self.node_summary(app, event).await
    }

    async fn add(
        &self,
        app: &str,
        values: Map<String, Value>,
        run: RunRef,
    ) -> Result<Value, AddError> {
        self.add_checked(app, None, values, run).await
    }

    async fn add_at(
        &self,
        app: &str,
        revision: i64,
        values: Map<String, Value>,
        run: RunRef,
    ) -> Result<Value, AddError> {
        self.add_checked(app, Some(revision), values, run).await
    }

    async fn find(&self, app: &str, query: Value) -> Result<Value, String> {
        let query: flow_store::mini_apps::FindQuery =
            serde_json::from_value(query).map_err(|e| format!("Find records: {e}"))?;
        let app = app.to_string();
        let found = self
            .db
            .call(move |s| {
                let id = s.mini_app_id(&app)?;
                s.find_records(&id, &query)
            })
            .await?;
        Ok(serde_json::json!({ "records": found.records, "count": found.count }))
    }

    async fn form(&self, app: &str) -> Result<AppForm, String> {
        let app = app.to_string();
        self.db
            .call(move |s| {
                let id = s.mini_app_id(&app)?;
                let found = s.mini_app(&id)?;
                // As the page asks it: a Guest picks Event field becomes a
                // choice of the events open now.
                let shown = page(s, &found)?;
                let mut aliases = Map::new();
                if let Some(choices) = &shown.event_choices {
                    let names: Map<String, Value> = choices
                        .names_by_id
                        .iter()
                        .map(|(id, name)| (name.trim().to_lowercase(), Value::String(id.clone())))
                        .collect();
                    aliases.insert(choices.field.clone(), Value::Object(names));
                }
                Ok(AppForm {
                    id: found.id,
                    name: found.name,
                    revision: found.revision,
                    fields: shown.config["fields"].clone(),
                    aliases,
                })
            })
            .await
    }

    async fn email(&self, req: EmailRequest) -> Result<Value, String> {
        let row = self.email_record(req).await?;
        serde_json::to_value(row).map_err(|e| e.to_string())
    }

    async fn list_change(
        &self,
        list: &str,
        add: bool,
        by: &str,
        who: &str,
        run: RunRef,
    ) -> Result<Value, String> {
        let out = crate::lists::change(&self.db, list, add, by, who, run).await?;
        self.start_owed().await;
        Ok(out)
    }

    async fn list_check(&self, list: &str, by: &str, who: &str) -> Result<Value, String> {
        crate::lists::check(&self.db, list, by, who).await
    }

    async fn list_members(&self, list: &str, limit: u32) -> Result<Value, String> {
        crate::lists::members(&self.db, list, limit).await
    }

    async fn list_latest(&self, list: &str) -> Result<Option<Value>, String> {
        crate::lists::latest(&self.db, list).await
    }

    async fn list_email(
        &self,
        req: flow_nodes::mini_apps::ListEmailRequest,
    ) -> Result<Value, String> {
        crate::lists::email(&self.db, self.outbox.as_ref(), req).await
    }

    async fn latest(&self, app: &str) -> Result<Option<Value>, String> {
        let app = app.to_string();
        self.db
            .call(move |s| {
                let id = s.mini_app_id(&app)?;
                match s.latest_record(&id)? {
                    Some(r) => Ok(Some(submission_of(s, &r)?.0)),
                    None => Ok(None),
                }
            })
            .await
    }

    async fn availability(&self, event: &str) -> Result<Value, String> {
        let all = self.db.call(|s| s.events()).await?;
        let e =
            events::match_event(event, &all).map_err(|e| e.replace("No open event", "No event"))?;
        Ok(serde_json::json!({
            "open": e.open,
            "quota": e.quota,
            "seats_taken": e.seats_taken,
            "seats_left": e.seats_left,
            "full": e.full(),
            "event": event_json(e),
        }))
    }
}

impl MiniApps {
    /// **Add to mini app** and **Ask with mini app**: checks `values`
    /// against `revision` (the current one if `None`) with the Form
    /// trigger's words, then adds the record with source `workflow`.
    async fn add_checked(
        &self,
        app: &str,
        revision: Option<i64>,
        values: Map<String, Value>,
        run: RunRef,
    ) -> Result<Value, AddError> {
        let app = app.to_string();
        let (id, fields) = self
            .db
            .call(move |s| {
                let id = s.mini_app_id(&app)?;
                let rev = s.mini_app_revision(&id, revision)?;
                Ok((id, rev))
            })
            .await
            .map(|(id, rev)| (id, (rev.revision, rev.fields)))
            .map_err(AddError::Failed)?;
        let (revision, fields) = fields;
        // The Form trigger's check first, for each field's message.
        let parsed = form::fields(&serde_json::json!({ "fields": fields }));
        if let Err(wrong) = form::validate(&parsed, &values) {
            return Err(AddError::Invalid(
                wrong
                    .into_iter()
                    .map(|(field, message)| FieldError {
                        label: parsed
                            .iter()
                            .find(|f| f.name == field)
                            .map_or(field.clone(), |f| f.label.clone()),
                        field,
                        message,
                    })
                    .collect(),
            ));
        }
        let record = self
            .add_from(
                &id,
                Some(revision),
                values,
                RecordSource::Workflow,
                (!run.run_id.is_empty()).then_some(run.run_id),
                (!run.workflow_id.is_empty()).then_some(run.workflow_id),
            )
            .await
            // What's left is the event's (an unknown event, no seat-taking
            // event left): the store says it in the page's words.
            .map_err(|message| {
                AddError::Invalid(vec![FieldError {
                    field: String::new(),
                    label: String::new(),
                    message,
                }])
            })?;
        self.db
            .call(move |s| submission_of(s, &record))
            .await
            .map(|(v, _)| v)
            .map_err(AddError::Failed)
    }
}

/// A mini app's page as the runner serves it at `/apps/<slug>` (Phase 5),
/// from its current revision: the Form trigger's page settings, with
/// **One event**'s name and dates above the description and a **Guest
/// picks** Event field as a Choice of the ticked events still open for
/// registration ("Gala Night · Sat 12 Jan 2027 · 4 seats left", or
/// "Full"). With **Full: refuse before submitting**, full events are
/// unavailable. When there is no eligible event, the page explains why.
pub fn page(s: &Store, app: &MiniApp) -> flow_store::Result<flow_trigger::admission::PublishedApp> {
    use flow_store::events::{EventMode, FullReason, WhenFull};
    use flow_trigger::admission::AppEventChoices;
    let settings = &app.settings;
    let mut description = settings.description.trim().to_string();
    let mut fields = app.fields.clone();
    let mut closed = None;
    let mut event_choices = None;
    match settings.event.mode {
        EventMode::None => {}
        EventMode::One => {
            let id = settings.event.event_id.as_deref().unwrap_or("").trim();
            if let Some(e) = match s.event(id) {
                Ok(event) => Some(event),
                Err(flow_store::StoreError::Invalid(_)) => None,
                Err(error) => return Err(error),
            } {
                let v = events::template_values(&e);
                let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
                let mut head = format!("{} · {}", e.name, text("starts"));
                if !e.all_day || text("ends") != text("starts") {
                    head = format!("{head} – {}", text("ends"));
                }
                if !e.location.trim().is_empty() {
                    head = format!("{head} · {}", e.location.trim());
                }
                description = if description.is_empty() {
                    head
                } else {
                    format!("{head}\n\n{description}")
                };
                if settings.event.when_full == WhenFull::Refuse && (!e.open || e.full()) {
                    let reason = if e.open {
                        FullReason::NoSeats
                    } else {
                        FullReason::Closed
                    };
                    closed = Some(flow_store::mini_apps::full_message(&e.name, Some(reason)));
                }
            } else {
                closed = Some("This form has no event available for registration.".into());
            }
        }
        EventMode::GuestPicks => {
            let mut linked: Vec<Event> = s
                .events()?
                .into_iter()
                .filter(|e| settings.event.event_ids.contains(&e.id))
                .collect();
            linked.sort_by_key(|e| e.starts_at);
            let eligible: Vec<_> = linked
                .iter()
                .filter(|e| e.open && (settings.event.when_full != WhenFull::Refuse || !e.full()))
                .collect();
            if eligible.is_empty() {
                closed = Some("No events are available for registration right now.".into());
            } else if let Some((key, _)) = flow_store::events::event_field(&app.fields) {
                for field in fields.as_array_mut().into_iter().flatten() {
                    if field["type"] == flow_store::events::EVENT_FIELD_TYPE {
                        field["name"] = Value::String(key.clone());
                        field["type"] = Value::String("select".into());
                        field["options"] =
                            Value::Array(eligible.iter().map(|e| e.id.clone().into()).collect());
                        field["optionLabels"] =
                            Value::Array(eligible.iter().map(|e| pick_label(e).into()).collect());
                    }
                }
                event_choices = Some(AppEventChoices {
                    field: key,
                    names_by_id: linked.into_iter().map(|e| (e.id, e.name)).collect(),
                });
            } else {
                closed = Some("This form has no event field for registration.".into());
            }
        }
    }
    Ok(flow_trigger::admission::PublishedApp {
        app_id: app.id.clone(),
        config: serde_json::json!({
            "title": app.name,
            "description": description,
            "fields": fields,
            "submitLabel": settings.submit_label,
            "thanks": settings.thanks,
            "respond": settings.respond,
            "contact": settings.contact.as_deref().unwrap_or(""),
            "accessCode": settings.access_code,
            "maxPerMinute": settings.max_per_minute,
        }),
        published: app.published,
        event_choices,
        closed,
    })
}

/// An event as a **Guest picks** choice: its name and day, and "N seats
/// left" when few are, or "Full" (the UI's `pickOptions`).
fn pick_label(e: &Event) -> String {
    let tz = events::time_zone(&e.time_zone).unwrap_or(chrono_tz::Tz::UTC);
    let day = events::format_ms(e.starts_at, tz, true);
    let extra = match (e.quota, e.seats_left) {
        (_, Some(0)) => " · Full".to_string(),
        (Some(q), Some(left)) if left <= 10.max((q + 4) / 5) => {
            format!(
                " · {left} {} left",
                if left == 1 { "seat" } else { "seats" }
            )
        }
        _ => String::new(),
    };
    format!("{} · {day}{extra}", e.name)
}

/// Adds a page submission (source `page`) to a published app, in the
/// store, with the thank-you message the guest sees. `Ok(None)`: the app
/// isn't published. `Err(Ok(why))`: refused by the app's own rules (its
/// event is full and refuses, or unknown); `Err(Err(e))`: saving failed.
#[allow(clippy::type_complexity)]
pub fn add_from_page(
    s: &Store,
    app_id: &str,
    answers: &Map<String, Value>,
) -> Result<Option<(MiniAppRecord, String)>, Result<String, String>> {
    let fail = |e: flow_store::StoreError| match e {
        flow_store::StoreError::Invalid(why) => Ok(why),
        other => Err(other.to_string()),
    };
    let app = s.mini_app(app_id).map_err(fail)?;
    if !app.published {
        return Ok(None);
    }
    let record = s
        .add_record(
            NewRecord {
                app_id,
                revision: app.revision,
                values: answers,
                source: RecordSource::Page,
                source_run: None,
                source_workflow: None,
            },
            &check,
        )
        .map_err(fail)?;
    let event = match &record.event_id {
        Some(id) => s.event(id).ok(),
        None => None,
    };
    let message = match (record.status, &event) {
        (Some(RecordStatus::Full), Some(e)) => {
            flow_store::mini_apps::full_message(&e.name, record.reason)
        }
        (Some(RecordStatus::Waitlisted), Some(e)) => {
            waitlist_message(&e.name, s.waitlist_position(&record.id).ok().flatten())
        }
        _ => fill_thanks(&app.settings.thanks, &record, event.as_ref()),
    };
    Ok(Some((record, message)))
}

/// What a guest is told when their sign-up joined the waitlist.
pub fn waitlist_message(event: &str, position: Option<i64>) -> String {
    match position {
        Some(n) => format!(
            "{event} is full, so you're on the waitlist: number {n} in line. We'll let you know if a seat frees up."
        ),
        None => format!("{event} is full, so you're on the waitlist."),
    }
}

/// `confirmed`, `full (no seats)`, `full (closed)` or `waitlisted`; empty
/// with no event.
pub fn status_text(r: &MiniAppRecord) -> String {
    match (r.status, r.reason) {
        (None, _) => String::new(),
        (Some(RecordStatus::Confirmed), _) => "confirmed".into(),
        (Some(RecordStatus::Full), Some(events::FullReason::NoSeats)) => "full (no seats)".into(),
        (Some(RecordStatus::Full), Some(events::FullReason::Closed)) => "full (closed)".into(),
        (Some(RecordStatus::Full), None) => "full".into(),
        (Some(RecordStatus::Waitlisted), _) => "waitlisted".into(),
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
