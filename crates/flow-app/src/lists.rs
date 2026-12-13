//! Lists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2): the Lists page, and
//! what the list nodes ask of the store and the outbox.

pub use flow_store::lists::{
    Change, ChangeContext, List, ListRule, Member, MemberChange, MemberResult, MemberSource,
    MemberState, Membership, Who,
};

use flow_nodes::mini_apps::{ListEmailRequest, RunRef};
use serde_json::{Value, json};

use crate::db::{AppResult, Db};
use crate::outbox::{MemberEmail, Outbox};

/// `who` read the way a node's `by` says.
pub fn who(by: &str, value: &str) -> Result<Who, String> {
    let v = value.trim().to_string();
    Ok(match by {
        "" | "email" => Who::Email(v),
        "record" => Who::Record(v),
        "customer_id" => Who::CustomerId(v),
        "person" => Who::Person(v),
        other => return Err(format!("“{other}” isn't a way to find a person")),
    })
}

/// The lists service, for the Lists page.
#[derive(Clone)]
pub struct Lists {
    db: Db,
    /// Starts the **List changed** runs a change owes.
    apps: crate::mini_apps::MiniApps,
}

impl Lists {
    pub fn new(db: Db, apps: crate::mini_apps::MiniApps) -> Self {
        Self { db, apps }
    }

    pub async fn list(&self) -> AppResult<Vec<List>> {
        self.db.call(|s| s.lists()).await
    }

    pub async fn get(&self, id: &str) -> AppResult<List> {
        let id = id.to_string();
        self.db.call(move |s| s.get_list(&id)).await
    }

    /// Creates a list (no id) or renames it and sets whether it's ordered.
    pub async fn save(&self, id: Option<String>, name: String, ordered: bool) -> AppResult<List> {
        self.db
            .call(move |s| match id {
                Some(id) => s.update_list(&id, &name, ordered),
                None => s.create_list(&name, ordered),
            })
            .await
    }

    /// Makes a list follow `rule` (Phase 6), or by hand again with none.
    pub async fn save_rule(&self, id: &str, rule: Option<ListRule>) -> AppResult<List> {
        let id = id.to_string();
        let list = self.db.call(move |s| s.save_list_rule(&id, rule)).await?;
        self.apps.start_owed().await;
        Ok(list)
    }

    pub async fn delete(&self, id: &str) -> AppResult<()> {
        let id = id.to_string();
        self.db.call(move |s| s.delete_list(&id)).await
    }

    /// Active members in order, then (with `all`) everyone who left.
    pub async fn members(&self, id: &str, all: bool) -> AppResult<Vec<Member>> {
        let id = id.to_string();
        self.db.call(move |s| s.list_members(&id, all, None)).await
    }

    /// Adds a person by hand.
    pub async fn add(&self, id: &str, who: Who) -> AppResult<MemberResult> {
        let id = id.to_string();
        let out = self
            .db
            .call(move |s| {
                s.add_to_list(
                    &id,
                    &who,
                    MemberSource::Hand,
                    &ChangeContext {
                        reason: "added by hand",
                        ..Default::default()
                    },
                )
            })
            .await?;
        self.apps.start_owed().await;
        Ok(out)
    }

    /// Removes a person by hand.
    pub async fn remove(&self, id: &str, person: &str) -> AppResult<Option<MemberResult>> {
        let (id, person) = (id.to_string(), person.to_string());
        let out = self
            .db
            .call(move |s| {
                s.remove_from_list(
                    &id,
                    &Who::Person(person),
                    &ChangeContext {
                        reason: "removed by hand",
                        ..Default::default()
                    },
                )
            })
            .await?;
        self.apps.start_owed().await;
        Ok(out)
    }

    /// Drags a member of an ordered list to `position`.
    pub async fn move_member(
        &self,
        id: &str,
        person: &str,
        position: i64,
    ) -> AppResult<Vec<Member>> {
        let (id, person) = (id.to_string(), person.to_string());
        self.db
            .call(move |s| s.move_member(&id, &person, position))
            .await
    }

    /// The list's history, newest first; one person's when given.
    pub async fn history(&self, id: &str, person: Option<String>) -> AppResult<Vec<MemberChange>> {
        let id = id.to_string();
        self.db
            .call(move |s| s.list_history(&id, person.as_deref(), 200))
            .await
    }
}

/// **Add to list** / **Remove from list** for a run.
pub async fn change(
    db: &Db,
    list: &str,
    add: bool,
    by: &str,
    value: &str,
    run: RunRef,
) -> Result<Value, String> {
    let who = who(by, value)?;
    let list = list.to_string();
    let result = db
        .call(move |s| {
            let ctx = ChangeContext {
                reason: if add {
                    "added by a workflow"
                } else {
                    "removed by a workflow"
                },
                run_id: (!run.run_id.is_empty()).then_some(run.run_id.as_str()),
                workflow_id: (!run.workflow_id.is_empty()).then_some(run.workflow_id.as_str()),
            };
            if add {
                s.add_to_list(&list, &who, MemberSource::Workflow, &ctx)
                    .map(Some)
            } else {
                s.remove_from_list(&list, &who, &ctx)
            }
        })
        .await?;
    Ok(match result {
        Some(r) => json!({ "member": r.member, "changed": r.changed }),
        None => json!({ "member": null, "changed": false }),
    })
}

/// **Is on list** for a run.
pub async fn check(db: &Db, list: &str, by: &str, value: &str) -> Result<Value, String> {
    let who = who(by, value)?;
    let list = list.to_string();
    let member = db.call(move |s| s.list_member(&list, &who)).await?;
    Ok(json!({
        "on": member.is_some(),
        "position": member.as_ref().and_then(|m| m.position),
        "member": member,
    }))
}

/// **List members** for a run.
pub async fn members(db: &Db, list: &str, limit: u32) -> Result<Value, String> {
    let list = list.to_string();
    let (members, count) = db
        .call(move |s| {
            let all = s.get_list(&list)?;
            Ok((s.list_members(&all.id, false, Some(limit))?, all.members))
        })
        .await?;
    Ok(json!({ "members": members, "count": count }))
}

/// **List changed** run by hand: the latest change, as the trigger emits it.
pub async fn latest(db: &Db, list: &str) -> Result<Option<Value>, String> {
    let list = list.to_string();
    db.call(move |s| {
        let latest = s.list_history(&list, None, 1)?;
        match latest.first() {
            Some(c) => Ok(Some(s.list_change_submission(&c.id)?.0)),
            None => Ok(None),
        }
    })
    .await
}

/// **Email list members**: one email per active member with an address,
/// keyed by list, person, workflow and node, so a re-run or restart sends
/// none twice.
pub async fn email(
    db: &Db,
    outbox: Option<&Outbox>,
    req: ListEmailRequest,
) -> Result<Value, String> {
    let outbox = outbox.ok_or("sending mail isn't available here")?;
    let name = req.list.clone();
    let limit = req.limit.max(1);
    let (list, members) = db
        .call(move |s| {
            let list = s.get_list(&name)?;
            let members = s.list_members(&list.id, false, Some(limit))?;
            Ok((list, members))
        })
        .await?;
    let list_json = json!({ "id": list.id, "name": list.name });
    let workflow = (!req.run.workflow_id.is_empty()).then(|| req.run.workflow_id.clone());
    let mut emails = Vec::new();
    let mut skipped = Vec::new();
    for m in members {
        let Some(address) = m
            .person
            .email
            .clone()
            .filter(|a| flow_nodes::nodes::outlook::send::valid_address(a))
        else {
            skipped.push(m.person.customer_id.clone());
            continue;
        };
        let member = serde_json::to_value(&m).map_err(|e| e.to_string())?;
        let (subject, body) = flow_nodes::nodes::lists::compose_for_member(
            &member,
            &list_json,
            &req.subject,
            &req.body,
        )
        .map_err(|e| e.0)?;
        let row = outbox
            .queue_for_member(MemberEmail {
                key: format!(
                    "list:{}:{}:{}:{}",
                    list.id,
                    m.person.id,
                    workflow.as_deref().unwrap_or(""),
                    req.node_id
                ),
                connection: req.connection.clone(),
                person_id: m.person.id.clone(),
                to: flow_store::outbox::Recipient {
                    name: m.person.name.clone(),
                    address,
                },
                subject,
                body,
                workflow_id: workflow.clone(),
                run_id: (!req.run.run_id.is_empty()).then(|| req.run.run_id.clone()),
                approve: req.approve,
            })
            .await?;
        emails.push(row);
    }
    Ok(json!({ "sent": emails.len(), "emails": emails, "skipped": skipped }))
}
