//! Lists in a workflow (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2): **List
//! changed** starts a run when someone joins, leaves, is promoted or
//! expires; **Add to list** and **Remove from list** change membership;
//! **Is on list** and **List members** read it; **Email list members**
//! sends each active member one email through the outbox's limits.
//!
//! Each names its list in `list` (its id or name). The person comes from
//! the `who` input, or from the `who` template when nothing's connected,
//! read the way `by` says: a person's id, a customer ID, an email, or a
//! record (its person).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::scope_with_input;
use crate::mini_apps::{ListEmailRequest, MiniAppData, RunRef};
use crate::{NodeContext, NodeError, NodeExecutor, Ports, template};

/// How `who` names a person.
pub const BY: &[&str] = &["email", "record", "customer_id", "person"];
/// What **List changed** fires on.
pub const CHANGES: &[&str] = &["any", "joined", "left", "promoted", "expired"];
/// **List changed**'s outputs.
pub const CHANGED_PORTS: &[&str] = &[
    "change", "person", "list", "position", "record", "event", "reason",
];

fn list_of(config: &Value) -> Result<&str, NodeError> {
    match config["list"].as_str().map(str::trim) {
        Some(list) if !list.is_empty() => Ok(list),
        _ => Err(NodeError("Pick a list".into())),
    }
}

fn by_of(config: &Value) -> Result<&str, NodeError> {
    let by = config["by"].as_str().unwrap_or("email");
    let by = if by.is_empty() { "email" } else { by };
    if BY.contains(&by) {
        Ok(by)
    } else {
        Err(NodeError(format!(
            "“{by}” isn't a way to find a person: use email, record, customer_id or person"
        )))
    }
}

/// The text naming the person: the `who` input (a string, or an object
/// such as a record or a person), else the `who` template.
fn who_of(
    inputs: &Ports,
    config: &Value,
    ctx: &NodeContext,
    by: &str,
) -> Result<String, NodeError> {
    let from_object = |o: &Value| -> Option<String> {
        let keys: &[&str] = match by {
            "record" => &["id", "recordId", "record_id"],
            "person" => &["personId", "person_id", "id"],
            "customer_id" => &["customer_id", "customerId"],
            _ => &["email"],
        };
        keys.iter()
            .find_map(|k| o[*k].as_str().map(str::to_string))
            .or_else(|| match by {
                "record" => o["record"]["id"].as_str().map(str::to_string),
                "person" => o["person"]["id"].as_str().map(str::to_string),
                "customer_id" => o["record"]["values"]["customer_id"]
                    .as_str()
                    .or(o["person"]["customerId"].as_str())
                    .map(str::to_string),
                _ => o["person"]["email"].as_str().map(str::to_string),
            })
    };
    let given = match inputs.get("who") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(o @ Value::Object(_)) => from_object(o),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string()),
    };
    let text = match given {
        Some(t) => t,
        None => {
            let scope = scope_with_input(&ctx.scope, inputs);
            template::render(config["who"].as_str().unwrap_or(""), &scope)?
        }
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err(NodeError(format!(
            "No one to look up: connect Who, or fill it in ({by})"
        )));
    }
    Ok(text)
}

fn run_of(ctx: &NodeContext) -> RunRef {
    RunRef {
        run_id: ctx.run_id.clone(),
        workflow_id: ctx.workflow_id.clone(),
    }
}

/// **List changed**: emits the change that started the run, or, run by
/// hand, the list's latest change.
pub struct ListChanged(pub Arc<dyn MiniAppData>);

#[async_trait]
impl NodeExecutor for ListChanged {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let list = list_of(config)?;
        let change = if ctx.run_input["change"].is_string() && ctx.run_input["list"].is_object() {
            ctx.run_input.clone()
        } else {
            self.0
                .list_latest(list)
                .await
                .map_err(NodeError)?
                .ok_or_else(|| {
                    NodeError("This list has no changes yet: add someone to it first".into())
                })?
        };
        let mut ports = Ports::new();
        for port in CHANGED_PORTS {
            ports.insert(
                (*port).into(),
                change.get(*port).cloned().unwrap_or(Value::Null),
            );
        }
        Ok(ports)
    }
}

/// **Add to list** (`add`) or **Remove from list**.
pub struct ListChange {
    pub data: Arc<dyn MiniAppData>,
    pub add: bool,
}

#[async_trait]
impl NodeExecutor for ListChange {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let list = list_of(config)?;
        let by = by_of(config)?;
        let who = who_of(&inputs, config, ctx, by)?;
        let result = self
            .data
            .list_change(list, self.add, by, &who, run_of(ctx))
            .await
            .map_err(NodeError)?;
        let changed = result["changed"].as_bool().unwrap_or(false);
        let name = result["member"]["person"]["name"].as_str().unwrap_or("");
        ctx.log(match (self.add, changed) {
            (true, true) => format!("Added {name} to {list}"),
            (true, false) => format!("{name} was already on {list}"),
            (false, true) => format!("Removed {name} from {list}"),
            (false, false) => format!("{who} wasn't on {list}"),
        });
        let mut ports = Ports::new();
        ports.insert("member".into(), result["member"].clone());
        ports.insert("changed".into(), json!(changed));
        Ok(ports)
    }
}

/// **Is on list**: `on` and the member's `position`.
pub struct ListCheck(pub Arc<dyn MiniAppData>);

#[async_trait]
impl NodeExecutor for ListCheck {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let list = list_of(config)?;
        let by = by_of(config)?;
        let who = who_of(&inputs, config, ctx, by)?;
        let found = self.0.list_check(list, by, &who).await.map_err(NodeError)?;
        let mut ports = Ports::new();
        for port in ["on", "position", "member"] {
            ports.insert(port.into(), found[port].clone());
        }
        Ok(ports)
    }
}

/// **List members**: active members in order, at most `limit`.
pub struct ListMembers(pub Arc<dyn MiniAppData>);

/// Members a run reads at most, and when no limit is set.
pub const MEMBERS_MAX: u32 = 1_000;
pub const MEMBERS_DEFAULT: u32 = 100;

fn limit_of(config: &Value, default: u32) -> u32 {
    match config["limit"].as_f64() {
        Some(n) if n.is_finite() && n >= 1.0 => (n as u32).min(MEMBERS_MAX),
        _ => default,
    }
}

#[async_trait]
impl NodeExecutor for ListMembers {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let list = list_of(config)?;
        let found = self
            .0
            .list_members(list, limit_of(config, MEMBERS_DEFAULT))
            .await
            .map_err(NodeError)?;
        let count = found["count"].as_i64().unwrap_or(0);
        ctx.log(format!(
            "{count} {}",
            if count == 1 { "member" } else { "members" }
        ));
        let mut ports = Ports::new();
        ports.insert("members".into(), found["members"].clone());
        ports.insert("count".into(), json!(count));
        Ok(ports)
    }
}

pub const LIST_SUBJECT: &str = "News from {{ list.name }}";
pub const LIST_BODY: &str = "Hi {{ name }},\n\n";

/// **Email list members**: one email per active member, at most once per
/// member for this node, through the outbox's sending limits.
pub struct ListEmail(pub Arc<dyn MiniAppData>);

#[async_trait]
impl NodeExecutor for ListEmail {
    async fn execute(
        &self,
        _inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let list = list_of(config)?;
        let text = |k: &str| config[k].as_str().unwrap_or("").to_string();
        let connection = text("connection");
        if connection.trim().is_empty() {
            return Err(NodeError(
                "Choose an Outlook connection with mail sending enabled".into(),
            ));
        }
        let result = self
            .0
            .list_email(ListEmailRequest {
                list: list.into(),
                connection,
                subject: text("subject"),
                body: text("body"),
                approve: config["approve"].as_bool().unwrap_or(false),
                limit: limit_of(config, MEMBERS_MAX),
                run: run_of(ctx),
                node_id: ctx.node_id.clone(),
            })
            .await
            .map_err(NodeError)?;
        let sent = result["sent"].as_i64().unwrap_or(0);
        ctx.log(format!(
            "{sent} {} queued or sent",
            if sent == 1 { "email" } else { "emails" }
        ));
        let mut ports = Ports::new();
        ports.insert("sent".into(), json!(sent));
        ports.insert("emails".into(), result["emails"].clone());
        Ok(ports)
    }
}

pub(super) fn builtins() -> Vec<crate::Builtin> {
    use crate::Builtin;
    use crate::kinds::{LIST_ADD, LIST_CHANGED, LIST_CHECK, LIST_EMAIL, LIST_MEMBERS, LIST_REMOVE};
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;

    let list = || {
        about(
            json!({ "type": "string", "title": "List", "default": "", "x-widget": "list" }),
            "A list from the Lists page, by name.",
        )
    };
    let by = || {
        about(
            choice("Find the person by", BY, "email"),
            "How Who names them: an email, a record (its person), a customer ID such as C-0042, or a person's id.",
        )
    };
    let who = || {
        about(
            text("Who", "", Some("template")),
            "Used when nothing is connected to Who, e.g. {{ nodes.trigger.output.email }}.",
        )
    };
    let member_out = || {
        vec![
            port("member", "Member", Object),
            port("changed", "Changed", Boolean),
        ]
    };
    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        LIST_CHANGED,
                        "List changed",
                        Trigger,
                        "Run when someone joins, leaves, is promoted or expires on a list",
                        "list-checks",
                    ),
                    vec![],
                    vec![
                        port("change", "Change", Text),
                        port("person", "Person", Object),
                        port("list", "List", Object),
                        port("position", "Position", Number),
                        port("record", "Record", Object),
                        port("event", "Event", Object),
                        port("reason", "Reason", Text),
                    ],
                ),
                vec![
                    ("list", list()),
                    (
                        "changes",
                        about(
                            choice("On", CHANGES, "any"),
                            "Which changes start a run: any, or one of joined, left, promoted (moved off a waitlist into a seat) or expired.",
                        ),
                    ),
                ],
            )
            .summary("list"),
            |deps| Arc::new(ListChanged(deps.mini_apps.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(LIST_ADD, "Add to list", Output, "Put a person on a list; already on, nothing changes", "list-plus"),
                    vec![port("who", "Who", Any)],
                    member_out(),
                ),
                vec![("list", list()), ("by", by()), ("who", who())],
            )
            .summary("list"),
            |deps| Arc::new(ListChange { data: deps.mini_apps.clone(), add: true }),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(LIST_REMOVE, "Remove from list", Output, "Take a person off a list", "list-minus"),
                    vec![port("who", "Who", Any)],
                    member_out(),
                ),
                vec![("list", list()), ("by", by()), ("who", who())],
            )
            .summary("list"),
            |deps| Arc::new(ListChange { data: deps.mini_apps.clone(), add: false }),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(LIST_CHECK, "Is on list", Data, "Whether a person is on a list, and where", "list-filter"),
                    vec![port("who", "Who", Any)],
                    vec![
                        port("on", "On list", Boolean),
                        port("position", "Position", Number),
                        port("member", "Member", Object),
                    ],
                ),
                vec![("list", list()), ("by", by()), ("who", who())],
            )
            .summary("list"),
            |deps| Arc::new(ListCheck(deps.mini_apps.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(LIST_MEMBERS, "List members", Data, "A list's active members, in order", "list"),
                    vec![port("in", "Input", Any)],
                    vec![port("members", "Members", List), port("count", "Count", Number)],
                ),
                vec![
                    ("list", list()),
                    (
                        "limit",
                        about(
                            number("Limit", 1.0, MEMBERS_MAX as f64, MEMBERS_DEFAULT as f64),
                            "At most this many members, for For each and send steps.",
                        ),
                    ),
                ],
            )
            .summary("list"),
            |deps| Arc::new(ListMembers(deps.mini_apps.clone())),
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        LIST_EMAIL,
                        "Email list members",
                        Output,
                        "Email each active member once through Outlook, within the sending limits",
                        "mails",
                    ),
                    vec![port("in", "Input", Any)],
                    vec![port("sent", "Sent", Number), port("emails", "Emails", List)],
                ),
                vec![
                    ("list", list()),
                    (
                        "connection",
                        about(
                            placeholder(text("Outlook connection", "", Some("connection")), "Choose"),
                            "An Outlook connection with Also send mail (Settings → Connections). Each member gets their own email; no CC or BCC.",
                        ),
                    ),
                    (
                        "approve",
                        about(
                            boolean("Approve each email in the Inbox", false),
                            "Off: send automatically, at most once per member for this step. On: each waits in the Inbox.",
                        ),
                    ),
                    (
                        "subject",
                        about(
                            text("Subject", LIST_SUBJECT, Some("template")),
                            "Use {{ name }}, {{ email }}, {{ customer_id }} and {{ list.name }}.",
                        ),
                    ),
                    (
                        "body",
                        about(
                            text("Message", LIST_BODY, Some("textarea")),
                            "Plain text or simple Markdown. Values are escaped.",
                        ),
                    ),
                    (
                        "limit",
                        about(
                            number("At most", 1.0, MEMBERS_MAX as f64, MEMBERS_MAX as f64),
                            "Members emailed this run; the rest get theirs the next time it runs.",
                        ),
                    ),
                ],
            )
            .summary("list"),
            |deps| Arc::new(ListEmail(deps.mini_apps.clone())),
        ),
    ]
}

/// One member's email, from the node's templates: `{{ name }}`,
/// `{{ email }}`, `{{ customer_id }}`, `{{ list.name }}`.
pub fn compose_for_member(
    member: &Value,
    list: &Value,
    subject: &str,
    body: &str,
) -> Result<(String, String), NodeError> {
    let person = &member["person"];
    let scope = json!({
        "name": person["name"],
        "email": person["email"],
        "customer_id": person["customerId"],
        "position": member["position"],
        "list": list,
    });
    super::mini_app::compose(&scope, (subject, body), (subject, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake(Mutex<Vec<String>>);

    #[async_trait]
    impl MiniAppData for Fake {
        async fn summary(&self, _: &str, _: &str) -> Result<Value, String> {
            unreachable!()
        }
        async fn add(
            &self,
            _: &str,
            _: serde_json::Map<String, Value>,
            _: RunRef,
        ) -> Result<Value, crate::mini_apps::AddError> {
            unreachable!()
        }
        async fn latest(&self, _: &str) -> Result<Option<Value>, String> {
            unreachable!()
        }
        async fn availability(&self, _: &str) -> Result<Value, String> {
            unreachable!()
        }
        async fn list_change(
            &self,
            list: &str,
            add: bool,
            by: &str,
            who: &str,
            _: RunRef,
        ) -> Result<Value, String> {
            self.0
                .lock()
                .unwrap()
                .push(format!("{add} {list} {by} {who}"));
            Ok(json!({ "member": { "person": { "name": "Ann" } }, "changed": true }))
        }
    }

    #[tokio::test]
    async fn who_comes_from_the_input_or_the_template() {
        let fake = Arc::new(Fake(Mutex::new(vec![])));
        let node = ListChange {
            data: fake.clone(),
            add: true,
        };
        let ctx = NodeContext::detached(json!({}));
        let mut inputs = Ports::new();
        inputs.insert("who".into(), json!({ "id": "rec-1", "values": {} }));
        let out = node
            .execute(inputs, &json!({ "list": "VIP", "by": "record" }), &ctx)
            .await
            .unwrap();
        assert_eq!(out["changed"], json!(true));
        node.execute(
            Ports::new(),
            &json!({ "list": "VIP", "who": "ann@x.io" }),
            &ctx,
        )
        .await
        .unwrap();
        let mut inputs = Ports::new();
        inputs.insert(
            "who".into(),
            json!({ "record": { "values": { "customer_id": "C-0042" } } }),
        );
        node.execute(inputs, &json!({ "list": "VIP", "by": "customer_id" }), &ctx)
            .await
            .unwrap();
        assert_eq!(
            *fake.0.lock().unwrap(),
            [
                "true VIP record rec-1",
                "true VIP email ann@x.io",
                "true VIP customer_id C-0042"
            ]
        );
        let e = node
            .execute(Ports::new(), &json!({ "list": "VIP" }), &ctx)
            .await
            .unwrap_err();
        assert!(e.0.contains("No one to look up"), "{e:?}");
    }

    #[test]
    fn member_emails_fill_the_person_and_list() {
        let (subject, body) = compose_for_member(
            &json!({ "person": { "name": "**Ann**", "email": "a@x.io", "customerId": "C-0042" }, "position": null }),
            &json!({ "name": "Newsletter" }),
            "{{ list.name }} for {{ name }}",
            "Your ID is {{ customer_id }}, {{ name }}",
        )
        .unwrap();
        assert_eq!(subject, "Newsletter for **Ann**");
        assert!(
            body.contains("C-0042") && !body.contains("**Ann**"),
            "names are escaped in the body: {body}"
        );
    }
}
