use std::sync::Arc;

use async_trait::async_trait;
use flow_core::run::{Wait, WaitKind};
use reqwest::{Method, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Client, NOTION_API, same_id, sign_in, valid_id};
use crate::schema::*;
use crate::{Builtin, NodeContext, NodeError, NodeExecutor, Ports, RunPolicy, Secrets, template};

pub const CREATE: &str = "output.notion_create_page";
pub const UPDATE: &str = "output.notion_update_page";

// Manual approvals are infrequent. Serialize the final read and send in this
// process so one approved update can't race another local approved update.
static DISPATCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const UNCERTAIN: &str = "Notion delivery is uncertain. Check the target in Notion. MiniCoder will not resend this action.";

#[async_trait]
pub trait Journal: Send + Sync {
    /// Checks the saved workflow and records the action before any request.
    /// A previously claimed action returns its stored result, if known.
    async fn claim(
        &self,
        run: &str,
        node: &str,
        key: &str,
        action: Value,
    ) -> Result<Option<Value>, String>;
    async fn finish(&self, key: &str, result: Value) -> Result<(), String>;
}

struct WritePage {
    create: bool,
    api: String,
    secrets: Secrets,
    journal: Option<Arc<dyn Journal>>,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Config {
    connection: String,
    target: String,
    workspace: String,
    target_kind: String,
    title: String,
    content: String,
    change: String,
    property: String,
    value: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            connection: String::new(),
            target: String::new(),
            workspace: String::new(),
            target_kind: "page".into(),
            title: String::new(),
            content: String::new(),
            change: "append content".into(),
            property: String::new(),
            value: String::new(),
        }
    }
}

struct Target {
    id: String,
    object: Value,
}

impl Target {
    async fn fetch(client: &Client, kind: &str, id: &str) -> Result<Self, NodeError> {
        let collection = if kind == "page" {
            "pages"
        } else {
            "data_sources"
        };
        let answer = client
            .send(Method::GET, &format!("/{collection}/{id}"), None)
            .await
            .map_err(NodeError)?;
        if !answer.status.is_success() {
            return Err(NodeError(format!(
                "Couldn't read the selected Notion target ({}). Check that it is shared with your integration.",
                answer.status
            )));
        }
        let object: Value = serde_json::from_str(&answer.text)
            .map_err(|_| NodeError::new("Notion returned an invalid target"))?;
        if object["object"] != kind
            || !object["id"]
                .as_str()
                .is_some_and(|actual| same_id(actual, id))
            || (kind == "page"
                && object["last_edited_time"]
                    .as_str()
                    .is_none_or(str::is_empty))
            || ["archived", "in_trash"]
                .iter()
                .any(|field| object[*field] == true)
        {
            return Err(NodeError::new(
                "The selected Notion target changed, was archived, or could not be identified",
            ));
        }
        Ok(Self {
            id: id.to_string(),
            object,
        })
    }

    fn title(&self) -> String {
        target_title(&self.object)
    }

    fn revision(&self) -> Value {
        json!({
            "edited": self.object["last_edited_time"],
            "parent": self.object["parent"],
            "title": self.title(),
        })
    }
}

fn target_title(object: &Value) -> String {
    let title = object["title"].as_array().or_else(|| {
        object["properties"]
            .as_object()?
            .values()
            .find(|property| property["type"] == "title")?["title"]
            .as_array()
    });
    title
        .into_iter()
        .flatten()
        .filter_map(|part| part["plain_text"].as_str())
        .collect()
}

fn rich_text(text: &str) -> Value {
    let mut parts = Vec::new();
    let mut chunk = String::new();
    for ch in text.chars() {
        chunk.push(ch);
        if chunk.len() >= 1800 {
            parts.push(json!({"type":"text","text":{"content":std::mem::take(&mut chunk)}}));
        }
    }
    if !chunk.is_empty() {
        parts.push(json!({"type":"text","text":{"content":chunk}}));
    }
    Value::Array(parts)
}

fn paragraphs(text: &str) -> Value {
    Value::Array(text.split('\n').map(|line| {
        json!({"object":"block","type":"paragraph","paragraph":{"rich_text":rich_text(line)}})
    }).collect())
}

fn hash(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string()))
}

fn is_allowed_api(api: &str) -> bool {
    api == NOTION_API
        || Url::parse(api).is_ok_and(|url| {
            url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
                && url.path() == "/v1"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedTarget {
    pub id: String,
    pub name: String,
    pub workspace: String,
    pub workspace_name: String,
    pub target_kind: String,
}

fn target_id(input: &str) -> Result<String, String> {
    let input = input.trim();
    if valid_id(input) {
        return Ok(input.replace('-', "").to_ascii_lowercase());
    }
    let url = Url::parse(input).map_err(|_| "Paste a Notion link or an ID".to_string())?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.host_str().is_some_and(|host| {
            matches!(
                host,
                "notion.so" | "www.notion.so" | "app.notion.com" | "notion.site"
            ) || host.ends_with(".notion.site")
        })
    {
        return Err("Paste a Notion HTTPS link or an ID".into());
    }
    let last = url
        .path()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    [36, 32]
        .into_iter()
        .filter_map(|len| {
            last.len()
                .checked_sub(len)
                .and_then(|start| last.get(start..))
        })
        .find(|id| valid_id(id))
        .map(|id| id.replace('-', "").to_ascii_lowercase())
        .ok_or_else(|| "The Notion link does not contain a page or database ID".into())
}

pub async fn resolve_target(
    api: &str,
    secrets: &Secrets,
    connection: &str,
    input: &str,
    allow_database: bool,
) -> Result<ResolvedTarget, String> {
    if !is_allowed_api(api) {
        return Err("Notion writes require Notion’s API or a loopback stand-in".into());
    }
    let id = target_id(input)?;
    let (connection, token) = sign_in(secrets, connection, api, &crate::Redactor::default(), None)
        .map_err(|error| error.to_string())?;
    if token.write_grant.is_none() || !valid_id(&token.workspace_id) {
        return Err("Choose a connection with approved Notion writes enabled".into());
    }
    let client = Client::new(
        &connection,
        &token.token,
        api,
        tokio_util::sync::CancellationToken::new(),
    )
    .map_err(|error| error.to_string())?;
    let page = Target::fetch(&client, "page", &id).await;
    let (target, kind) = match page {
        Ok(page) => (page, "page"),
        Err(error) if !allow_database => return Err(error.0),
        Err(_) => match Target::fetch(&client, "data_source", &id).await {
            Ok(source) => (source, "data_source"),
            Err(_) => {
                let answer = client
                    .send(Method::GET, &format!("/databases/{id}"), None)
                    .await?;
                if !answer.status.is_success() {
                    return Err("Couldn't find a shared page or database for that link".into());
                }
                let database: Value = serde_json::from_str(&answer.text)
                    .map_err(|_| "Notion returned an invalid database")?;
                if database["object"] != "database"
                    || !database["id"]
                        .as_str()
                        .is_some_and(|actual| same_id(actual, &id))
                {
                    return Err("Notion returned the wrong database".into());
                }
                let sources = database["data_sources"]
                    .as_array()
                    .ok_or("The database has no readable data sources")?;
                let [source] = sources.as_slice() else {
                    return Err("This database has multiple data sources. Paste the ID of the specific data source.".into());
                };
                let source = source["id"]
                    .as_str()
                    .filter(|id| valid_id(id))
                    .ok_or("Notion did not return a valid data source ID")?;
                (
                    Target::fetch(&client, "data_source", source)
                        .await
                        .map_err(|e| e.0)?,
                    "data_source",
                )
            }
        },
    };
    let name = target.title();
    Ok(ResolvedTarget {
        id: target.id,
        name: if name.trim().is_empty() {
            "Untitled".into()
        } else {
            name
        },
        workspace: token.workspace_id,
        workspace_name: token.workspace_name,
        target_kind: kind.into(),
    })
}

struct Mutation {
    method: Method,
    path: String,
    body: Value,
    proposed: String,
    create_title: Option<String>,
}

#[derive(serde::Serialize)]
struct ParentCandidate {
    id: String,
    kind: &'static str,
    label: String,
}

async fn discover_parent(
    client: &Client,
    token: &super::Token,
    ctx: &NodeContext,
) -> Result<Option<ParentCandidate>, NodeError> {
    let mut candidates = Vec::new();
    let mut cursor = None;
    for _ in 0..super::MAX_SEARCH_PAGES {
        let mut body = json!({"page_size": super::PAGE_SIZE});
        if let Some(cursor) = cursor {
            body["start_cursor"] = json!(cursor);
        }
        let answer = client
            .send(Method::POST, "/search", Some(&body))
            .await
            .map_err(NodeError)?;
        if !answer.status.is_success() {
            return Err(NodeError(format!(
                "Couldn't find Notion destinations ({})",
                answer.status
            )));
        }
        let response: Value = serde_json::from_str(&answer.text)
            .map_err(|_| NodeError::new("Notion returned an invalid search response"))?;
        let results = response["results"]
            .as_array()
            .ok_or_else(|| NodeError::new("Notion returned an invalid search response"))?;
        for object in results {
            let (kind, description) = match object["object"].as_str() {
                Some("page") => ("page", "Page"),
                Some("data_source") => ("data_source", "Database"),
                _ => continue,
            };
            let Some(id) = object["id"].as_str().filter(|id| valid_id(id)) else {
                continue;
            };
            let id = id.replace('-', "").to_ascii_lowercase();
            if object["archived"] == true || object["in_trash"] == true {
                continue;
            }
            let title = target_title(object);
            let title = title.trim();
            let title = if title.is_empty() { "Untitled" } else { title };
            let label = format!("{title} · {description} · {id}");
            candidates.push(ParentCandidate { id, kind, label });
        }
        if response["has_more"] != true {
            break;
        }
        cursor = Some(
            response["next_cursor"]
                .as_str()
                .filter(|next| !next.is_empty())
                .ok_or_else(|| NodeError::new("Notion returned an invalid search cursor"))?
                .to_string(),
        );
    }
    candidates.sort_unstable_by(|left, right| left.label.cmp(&right.label));
    candidates.dedup_by(|left, right| left.id == right.id && left.kind == right.kind);
    match candidates.len() {
        0 => {
            return Err(NodeError::new(
                "Share a page or database with your Notion integration to create a page",
            ));
        }
        1 => return Ok(candidates.pop()),
        _ => {}
    }
    let choice_key = hash(&json!([token.workspace_id, token.write_grant, candidates]));
    let mut options: Vec<_> = candidates
        .iter()
        .map(|parent| parent.label.clone())
        .collect();
    options.push("Cancel".into());
    let answer = ctx
        .wait(Wait {
            key: ctx.wait_key(Some(&format!("notion-write:destination:{choice_key}"))),
            node: String::new(),
            iteration: None,
            kind: WaitKind::Approval,
            message: format!(
                "Choose where to create the new page in {}. You'll review the write next.",
                token.workspace_name
            ),
            options,
            correlation: None,
            fields: Value::Null,
            since: crate::now_ms(),
            deadline: None,
            mini_app: None,
        })
        .await;
    let choice = answer.and_then(|answer| answer.choice);
    Ok(candidates
        .into_iter()
        .find(|parent| Some(&parent.label) == choice.as_ref()))
}

impl WritePage {
    fn mutation(
        &self,
        config: &Config,
        target: &Target,
        target_kind: &str,
        ctx: &NodeContext,
        inputs: &Ports,
    ) -> Result<Mutation, NodeError> {
        let scope = crate::nodes::scope_with_input(&ctx.scope, inputs);
        let render = |text: &str| -> Result<String, NodeError> {
            let value = template::render(text, &scope)?;
            if value.len() > 32_000 || value.lines().count() > 95 {
                return Err(NodeError::new("Notion text must fit in 32 KB and 95 lines"));
            }
            if ctx.redactor.mask(&value) != value {
                return Err(NodeError::new(
                    "Remove resolved secrets from the proposed Notion write",
                ));
            }
            Ok(value)
        };
        if self.create {
            let title = render(&config.title)?;
            let content = render(&config.content)?;
            if title.trim().is_empty() || title.chars().count() > 180 {
                return Err(NodeError::new("Enter a page title of 1 to 180 characters"));
            }
            let (parent_key, title_key) = if target_kind == "data_source" {
                let properties = target.object["properties"].as_object().ok_or_else(|| {
                    NodeError::new("The selected database has no readable properties")
                })?;
                let (key, _) = properties
                    .iter()
                    .find(|(_, p)| p["type"] == "title")
                    .ok_or_else(|| NodeError::new("The selected database has no title property"))?;
                ("data_source_id", key.as_str())
            } else {
                ("page_id", "title")
            };
            let mut body = json!({
                "parent": { (parent_key): target.id },
                "properties": { (title_key): { "title": rich_text(&title) } }
            });
            if !content.is_empty() {
                body["children"] = paragraphs(&content);
            }
            return Ok(Mutation {
                method: Method::POST,
                path: "/pages".into(),
                body,
                proposed: format!("Title: {title}\n\nContent (literal text):\n{content}"),
                create_title: Some(title),
            });
        }
        if config.change == "append content" {
            let content = render(&config.content)?;
            if content.trim().is_empty() {
                return Err(NodeError::new("Enter text to append to the Notion page"));
            }
            return Ok(Mutation {
                method: Method::PATCH,
                path: format!("/blocks/{}/children", target.id),
                body: json!({"children": paragraphs(&content)}),
                proposed: format!("Append literal text:\n{content}"),
                create_title: None,
            });
        }
        let property = config.property.trim();
        let before = &target.object["properties"][property];
        let expected = match config.change.as_str() {
            "set title" => "title",
            "set text" => "rich_text",
            "set status" => "status",
            _ => return Err(NodeError::new("Choose an update operation")),
        };
        if before["type"] != expected {
            return Err(NodeError::new(
                "Choose an existing Notion property that matches this operation",
            ));
        }
        let value = render(&config.value)?;
        if value.len() > 1800 || (expected != "rich_text" && value.trim().is_empty()) {
            return Err(NodeError::new(
                "Enter a valid property value of at most 1800 bytes",
            ));
        }
        let update = if expected == "status" {
            json!({"name": value})
        } else {
            rich_text(&value)
        };
        let old_value = if expected == "status" {
            before[expected]["name"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        } else {
            before[expected]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| part["plain_text"].as_str())
                .collect()
        };
        Ok(Mutation {
            method: Method::PATCH,
            path: format!("/pages/{}", target.id),
            body: json!({"properties": { (property): { (expected): update } }}),
            proposed: format!(
                "Property: {property}\nCurrent value: {old_value}\nNew value: {value}"
            ),
            create_title: None,
        })
    }

    async fn send_once(client: &Client, mutation: &Mutation) -> Result<super::Answer, String> {
        // A mutation has no retry budget (including transport retries and redirects).
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|e| e.to_string())?;
        client.pace().await?;
        let response = http
            .request(
                mutation.method.clone(),
                format!("{}{}", client.base, mutation.path),
            )
            .header(reqwest::header::AUTHORIZATION, client.auth.clone())
            .header("Notion-Version", super::NOTION_VERSION)
            .timeout(super::TIMEOUT)
            .json(&mutation.body)
            .send()
            .await
            .map_err(|_| UNCERTAIN.to_string())?;
        let status = response.status();
        let text = response.text().await.map_err(|_| UNCERTAIN.to_string())?;
        Ok(super::Answer { status, text })
    }
}

#[async_trait]
impl NodeExecutor for WritePage {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let journal = self.journal.as_ref().ok_or_else(|| {
            NodeError::new("Notion writes require a local profile with durable History")
        })?;
        if ctx.parent.is_some() || ctx.iteration.is_some() {
            return Err(NodeError::new(
                "Run Notion writes directly from the editor, outside loops and child workflows",
            ));
        }
        if !is_allowed_api(&self.api) {
            return Err(NodeError::new(
                "Notion writes require Notion's API or a loopback stand-in",
            ));
        }
        let cfg: Config = crate::config::parse(config)?;
        let configured_kind = if self.create {
            cfg.target_kind.as_str()
        } else {
            "page"
        };
        let discover = self.create && cfg.target.trim().is_empty();
        if !discover
            && (!valid_id(&cfg.target) || !matches!(configured_kind, "page" | "data_source"))
        {
            return Err(NodeError::new(
                "Enter a fixed Notion page or data source ID",
            ));
        }
        let authorized = || {
            let (connection, token) = sign_in(
                &self.secrets,
                &cfg.connection,
                &self.api,
                &ctx.redactor,
                None,
            )
            .map_err(|e| NodeError(e.to_string()))?;
            if !valid_id(&token.workspace_id) || token.write_grant.is_none() {
                return Err(NodeError::new(
                    "Enable approved Notion writes for this connection in Settings",
                ));
            }
            if !(discover && cfg.workspace.is_empty())
                && (!valid_id(&cfg.workspace) || !same_id(&cfg.workspace, &token.workspace_id))
            {
                return Err(NodeError::new(
                    "Set the Workspace ID shown on the selected Notion connection in Settings",
                ));
            }
            let client = Client::new(&connection, &token.token, &self.api, ctx.cancel.clone())
                .map_err(|e| NodeError(e.to_string()))?;
            Ok((connection, token, client))
        };
        let (connection, token, client) = authorized()?;
        let (id, target_kind) = if discover {
            let Some(parent) = discover_parent(&client, &token, ctx).await? else {
                ctx.log(flow_core::run::NOTION_DESTINATION_CANCELLED_LOG);
                return Ok(super::super::out("out", json!({"status":"rejected"})));
            };
            (parent.id, parent.kind)
        } else {
            (
                cfg.target.replace('-', "").to_ascii_lowercase(),
                configured_kind,
            )
        };
        let target = Target::fetch(&client, target_kind, &id).await?;
        let mut mutation = self.mutation(&cfg, &target, target_kind, ctx, &inputs)?;
        let mut action = json!({
            "workspace": token.workspace_id, "target": id, "targetType": target_kind,
            "method": mutation.method.as_str(), "path": mutation.path,
        });
        // A retried digest may re-read its inputs. A title under a fixed
        // parent identifies one creation intent even if its content changed.
        let intent = mutation
            .create_title
            .as_ref()
            .map_or_else(|| hash(&mutation.body), |title| hash(&json!(title)));
        let delivery = hash(&json!([action, intent]));
        let marker = format!("MiniCoder action: {delivery}");
        let approval = hash(&json!([
            delivery,
            mutation.body,
            connection.id,
            token.write_grant,
            target.revision(),
            config
        ]));
        let operation = if self.create {
            "Create one Notion page under"
        } else {
            "Update Notion page"
        };
        let message = format!(
            "{operation} “{}”\nWorkspace: {} ({})\nTarget: {} ({target_kind})\n\n{}",
            target.title(),
            token.workspace_name,
            token.workspace_id,
            id,
            mutation.proposed
        );
        let message = if self.create {
            format!("{message}\n\nTracking block: {marker}")
        } else {
            message
        };
        let answer = ctx
            .wait(Wait {
                key: ctx.wait_key(Some(&format!("notion-write:{approval}"))),
                node: String::new(),
                iteration: None,
                kind: WaitKind::Approval,
                message,
                options: vec!["Approve".into(), "Reject".into()],
                correlation: None,
                fields: Value::Null,
                since: crate::now_ms(),
                deadline: None,
                mini_app: None,
            })
            .await;
        if answer.and_then(|answer| answer.choice).as_deref() != Some("Approve") {
            ctx.log("Rejected Notion write. Nothing was written.");
            return Ok(super::super::out("out", json!({"status":"rejected"})));
        }
        ctx.log(flow_core::run::NOTION_WRITE_APPROVED_LOG);

        let _dispatch = DISPATCH.lock().await;
        let (current, credential, client) = authorized()?;
        if current.id != connection.id || credential != token {
            return Err(NodeError::new(
                "The Notion connection changed. Run again to review the write.",
            ));
        }
        let latest = Target::fetch(&client, target_kind, &id).await?;
        let latest_mutation = self.mutation(&cfg, &latest, target_kind, ctx, &inputs)?;
        if latest.revision() != target.revision()
            || latest_mutation.body != mutation.body
            || latest_mutation.proposed != mutation.proposed
        {
            return Err(NodeError::new(
                "The Notion target changed. Run again to review a fresh proposal.",
            ));
        }
        if ctx.cancel.is_cancelled() {
            return Err(NodeError::new("Notion write cancelled"));
        }
        if self.create {
            let mut children = mutation.body["children"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            children.insert(0, paragraphs(&marker)[0].clone());
            mutation.body["children"] = Value::Array(children);
        }
        // The journal remembers the exact request's fingerprint without retaining
        // a second copy of private content beyond workflow History.
        action["payloadSha256"] = json!(hash(&mutation.body));
        if let Some(mut previous) = journal
            .claim(&ctx.run_id, &ctx.node_id, &delivery, action)
            .await
            .map_err(NodeError)?
        {
            if previous["status"] == "sending" {
                if self.create
                    && let Some(page_id) = find_created(&client, target_kind, &id, &marker).await
                {
                    let result = written(&page_id);
                    journal
                        .finish(&delivery, result.clone())
                        .await
                        .map_err(NodeError)?;
                    ctx.log("Recovered the previously created Notion page.");
                    return Ok(super::super::out("out", result));
                }
                return Err(NodeError::new(UNCERTAIN));
            }
            if previous["status"] == "failed" {
                return Err(NodeError(
                    previous["message"].as_str().unwrap_or_default().to_string(),
                ));
            }
            ctx.log("This Notion action already completed. No new write was sent.");
            previous["duplicate"] = Value::Bool(true);
            return Ok(super::super::out("out", previous));
        }
        let response = Self::send_once(&client, &mutation)
            .await
            .map_err(NodeError)?;
        if !response.status.is_success() {
            if matches!(response.status.as_u16(), 400 | 401 | 403 | 404 | 429) {
                let message = format!(
                    "Notion refused the write ({}). Check sharing and Insert content or Update content in the integration.",
                    response.status
                );
                journal
                    .finish(&delivery, json!({"status":"failed","message":message}))
                    .await
                    .map_err(NodeError)?;
                return Err(NodeError(message));
            }
            return Err(NodeError::new(UNCERTAIN));
        }
        let reply: Value =
            serde_json::from_str(&response.text).map_err(|_| NodeError::new(UNCERTAIN))?;
        let page_id = if self.create {
            reply["id"]
                .as_str()
                .filter(|id| valid_id(id))
                .ok_or_else(|| NodeError::new(UNCERTAIN))?
        } else {
            &id
        };
        let result = written(page_id);
        journal
            .finish(&delivery, result.clone())
            .await
            .map_err(NodeError)?;
        ctx.log(if self.create {
            "Notion page created."
        } else {
            "Notion page updated."
        });
        Ok(super::super::out("out", result))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        RunPolicy {
            timeout: None,
            retries: 0,
            ..RunPolicy::from_config(config)
        }
    }
}

fn written(page_id: &str) -> Value {
    json!({"status":"written","pageId":page_id,"url":format!("https://www.notion.so/{}",page_id.replace('-', ""))})
}

async fn list(
    client: &Client,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Option<Vec<Value>> {
    let response = client.send(method, path, body).await.ok()?;
    if !response.status.is_success() {
        return None;
    }
    let parsed: Value = serde_json::from_str(&response.text).ok()?;
    parsed["results"].as_array().cloned()
}

/// Reconcile within the selected parent; an incomplete search never grants
/// permission to send again.
async fn find_created(
    client: &Client,
    target_kind: &str,
    id: &str,
    marker: &str,
) -> Option<String> {
    let candidates = if target_kind == "page" {
        list(
            client,
            Method::GET,
            &format!("/blocks/{id}/children?page_size=10"),
            None,
        )
        .await?
    } else {
        list(client, Method::POST, &format!("/data_sources/{id}/query"),
            Some(&json!({"page_size":10,"sorts":[{"timestamp":"created_time","direction":"descending"}]}))).await?
    };
    for candidate in candidates.into_iter().take(10) {
        if candidate["type"] != "child_page" && candidate["object"] != "page" {
            continue;
        }
        let Some(page_id) = candidate["id"].as_str().filter(|id| valid_id(id)) else {
            continue;
        };
        let Some(blocks) = list(
            client,
            Method::GET,
            &format!("/blocks/{page_id}/children?page_size=1"),
            None,
        )
        .await
        else {
            continue;
        };
        if blocks
            .first()
            .and_then(|block| block["paragraph"]["rich_text"][0]["plain_text"].as_str())
            == Some(marker)
        {
            return Some(page_id.to_string());
        }
    }
    None
}

fn executor(deps: &crate::NodeDeps, create: bool) -> Arc<dyn NodeExecutor> {
    Arc::new(WritePage {
        create,
        api: deps.notion_api.clone(),
        secrets: deps.secrets.clone(),
        journal: deps.notion_writes.clone(),
    })
}
pub(in crate::nodes) fn builtins() -> Vec<Builtin> {
    use flow_core::{NodeCategory::Output, PortType::*};
    [
        (CREATE, "Create Notion page", true),
        (UPDATE, "Update Notion page", false),
    ]
    .into_iter()
    .map(|(kind, label, create)| {
        let mut fields = vec![
            ("workspace", hidden(text("Workspace ID", "", None))),
            ("connection", text("Connection", "", Some("connection"))),
            (
                "target",
                text(
                    "Notion target",
                    "",
                    Some(if create {
                        "notion_create_target"
                    } else {
                        "notion_update_target"
                    }),
                ),
            ),
        ];
        fields.push(("targetName", hidden(text("Target name", "", None))));
        if create {
            fields.push(("targetKind", hidden(text("Parent type", "page", None))));
            fields.push(("title", text("Title", "", None)));
        } else {
            fields.push((
                "change",
                choice(
                    "Change",
                    &["append content", "set title", "set text", "set status"],
                    "append content",
                ),
            ));
            fields.push(("property", text("Property name", "", None)));
            fields.push(("value", text("New value", "", None)));
        }
        fields.push((
            "content",
            text(
                "Content",
                if create { "{{ input }}" } else { "" },
                Some("textarea"),
            ),
        ));
        let spec = cfg(
            io(
                def(
                    kind,
                    label,
                    Output,
                    "Write to one Notion target after approval",
                    "database",
                ),
                vec![port("in", "Input", Any)],
                vec![port("out", "Result", Object)],
            ),
            fields,
        );
        Builtin::runs(
            spec,
            if create {
                |deps| executor(deps, true)
            } else {
                |deps| executor(deps, false)
            },
        )
    })
    .collect()
}

#[cfg(test)]
mod target_tests {
    use super::target_id;

    #[test]
    fn resolves_only_ids_and_notion_https_links() {
        let id = "5ce2251ec83148789df0885c5888197c";
        assert_eq!(target_id(id).unwrap(), id);
        assert_eq!(
            target_id(&format!(
                "https://www.notion.so/workspace/Private-Digest-{id}?v=ignored#block"
            ))
            .unwrap(),
            id
        );
        assert_eq!(
            target_id("https://sample.notion.site/Private-5ce2251e-c831-4878-9df0-885c5888197c")
                .unwrap(),
            id
        );
        assert!(target_id(&format!("https://notion.so.example.test/{id}")).is_err());
        assert!(target_id(&format!("http://notion.so/{id}")).is_err());
        assert!(target_id("https://www.notion.so/no-id").is_err());
    }
}
