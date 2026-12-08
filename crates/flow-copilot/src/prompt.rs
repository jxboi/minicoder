//! What the model is told: the node catalog as compact text, the rules of
//! the graph, and the JSON Schemas its replies must match.
//!
//! The schemas suit strict structured output (OpenAI/OpenRouter `strict`,
//! Anthropic `output_config`): every property required, no free-form
//! objects. A node's config travels as JSON text for that reason.

use flow_core::{NodeDescriptor, Workflow};
use serde_json::{Value, json};

use crate::check::Catalog;

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 70 {
        format!("{}…", s.chars().take(70).collect::<String>())
    } else {
        s
    }
}

fn field_line(key: &str, f: &Value) -> String {
    let mut ty = f["type"].as_str().unwrap_or("any").to_string();
    if let Some(options) = f["enum"].as_array() {
        let list: Vec<&str> = options.iter().filter_map(Value::as_str).collect();
        ty = format!("one of {}", list.join(" | "));
    } else if ty == "array" {
        let items = &f["items"];
        ty = match items["properties"].as_object() {
            Some(props) => {
                let parts: Vec<String> = props
                    .iter()
                    .map(|(k, p)| match p["enum"].as_array() {
                        Some(o) => format!(
                            "{k}: {}",
                            o.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join("|")
                        ),
                        None => format!("{k}: {}", p["type"].as_str().unwrap_or("any")),
                    })
                    .collect();
                format!("list of {{{}}}", parts.join(", "))
            }
            None => format!("list of {}", items["type"].as_str().unwrap_or("any")),
        };
    } else if let (Some(min), Some(max)) = (f["minimum"].as_f64(), f["maximum"].as_f64()) {
        ty = format!("{ty} {min}–{max}");
    }
    let mut line = format!("    - {key} ({ty})");
    if let Some(d) = f.get("default") {
        line.push_str(&format!(" default {}", short(d)));
    }
    if let Some(desc) = f["description"].as_str() {
        line.push_str(&format!(": {desc}"));
    }
    line
}

fn ports(ps: &[flow_core::PortSpec]) -> String {
    if ps.is_empty() {
        return "none".into();
    }
    ps.iter()
        .map(|p| {
            let ty = serde_json::to_value(p.ty).unwrap_or_default();
            let many = if p.multiple { ", many edges" } else { "" };
            format!("`{}` ({}{many})", p.id, ty.as_str().unwrap_or("any"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One block per node type: kind, what it does, ports, settings.
pub(crate) fn catalog_text(catalog: &Catalog) -> String {
    let mut out = String::new();
    for d in &catalog.list {
        out.push_str(&describe_kind(d));
    }
    out
}

fn describe_kind(d: &NodeDescriptor) -> String {
    let mut outputs = ports(&d.outputs);
    if let Some(from) = &d.outputs_from {
        let ty = serde_json::to_value(from.ty).unwrap_or_default();
        outputs = format!(
            "one `{}<entry>` ({}) per entry of `{}`, then {outputs}",
            from.prefix,
            ty.as_str().unwrap_or("any"),
            from.field
        );
    }
    let mut out = format!(
        "- {} — {}: {}\n    inputs: {} · outputs: {}\n",
        d.kind,
        d.label,
        d.description,
        ports(&d.inputs),
        outputs
    );
    let props = &d.config_schema["properties"];
    let order = d.config_schema["x-order"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for key in order.iter().filter_map(Value::as_str) {
        out.push_str(&field_line(key, &props[key]));
        out.push('\n');
    }
    out
}

const RULES: &str = "\
How workflows work:
- A workflow is a directed acyclic graph. Data flows along edges from a node's output port to another node's input port.
- Port types: any, text, number, boolean, object, list. An input accepts its own type, `any` accepts everything, everything can go into a `text` input, and an `any` output fits every input. Otherwise add a node that converts (Transform, Parse JSON, Code).
- An input port takes one edge unless it says \"many edges\".
- Start with a trigger (usually trigger.manual, whose `fields` become the run's input form) and end with an output node (usually output.display) so results show on the Preview page. For an exact-text echo, use a text field and use data.set with value {{ input.<field> }} to pass its unchanged value to Display in text format. A Transform can parse JSON-looking strings and change their representation. Do not add file writes or other steps the user did not request.
- To collect answers from other people, start with trigger.form instead: `title`, `description`, `submitLabel`, `thanks`, `path` (served at /forms/<path> while triggers are on) and `fields`, a list of `{ label, name, type, required, options, placeholder, help, value }` where type is text, long_text, number, email, phone (a phone number), select (`options` one per line), checkbox, date, multiple (several of `options`; a list), rating (1–5), url or hidden (not shown; set by the link's `?<name>=…` or its test value), and `value` is the test value. Each submission is checked, then starts a run whose input is the answers keyed by `name` (`{{ input.<name> }}`; numbers and ratings typed, checkboxes true/false, multiple choices a list, empty optional answers \"\" or null). `respond` is `right away` (the `thanks` message) or `with the result` (the page shows what the run's Display nodes produced, within 30 s). `accessCode` and `maxPerMinute` protect a link shared beyond this machine. Include every requested field with the requested type and required flag. Use the thanks setting for a fixed thank-you and respond with the result when the guest must see a computed result. Build the calculation and matching Display using any example in the request to check your design. A fully specified form calls for a draft. Put respondent instructions in the form settings.
- Template fields (prompt, url, condition, template, value, body…) use minijinja: `{{ input }}` is the value arriving on the node's input; `{{ nodes.<id>.output.<port> }}` reads an earlier node's output; inside a loop branch, `{{ item }}` and `{{ index }}`. After a manual trigger, form fields are `{{ input.<field> }}`.
- logic.loop runs everything wired to its `item` port once per list item (or per batch of `batchSize` items, as a list), then emits all results on `done`. `continueOnError` keeps going past failed items, whose result becomes `{ error, item }`.
- Every node except triggers can set `\"onError\": true` in its config: it then has an extra `error` output, and a failure sends `{ error, input }` there instead of failing the run. Use it for steps that may fail (HTTP calls, files) when the workflow should carry on.
- logic.call_workflow runs another saved workflow (set `workflow` to its exact name) with its input as that workflow's form, and outputs what the workflow displayed. Wired to an agent's `tools` port, the agent can call the workflow as a tool.
- MCP servers (set up in Settings → MCP servers) give agents more tools: wire an ai.mcp_tools node (its `server` set to a server's exact name, `tools` empty for all or a list of tool names) to an agent's `tools` port. To call one MCP tool directly, use data.mcp_call with `server`, `tool` and JSON `arguments`.
- Built-in tools for agents: data.fetch_page reads a public web page as text (`{ url, title, text }`), data.list_dir lists a folder, data.read_file reads a file. Wire them to an agent's `tools` port, or use them as steps.
- Memory between runs: data.kv_get (Recall) reads a value stored under `key`, with `default` (e.g. `[]`) when nothing is stored yet; data.kv_set (Remember) stores its `value` under `key`. Both are scoped to the workflow unless `scope` is \"global\". A scheduled workflow uses them to \"only report new items\": Recall the seen ids, filter, then Remember the new list.
- ai.prompt and ai.agent take `attachments`: file paths (templates, e.g. `{{ input.path }}` after a trigger.file_watch) of images, PDFs or text files sent with the prompt.
- Agents have guardrails: `maxToolCalls`, `maxCost` (USD, 0 = none) and `askBefore` (tool names whose calls pause the run until someone allows or denies each one in Preview). Set `askBefore` for tools that change or delete things.
- Runs can pause for people and other systems, and stay paused across app restarts. logic.approve asks `message` (a template) and waits for someone to pick one of `options` (default Approve, Reject): it has one `choice:<option>` output per option, each carrying `{ choice, comment, via, input }`, and a `timeout` output (its input) taken after `timeoutMinutes` (0 = wait forever). Use it before steps that send, pay, publish or delete. logic.wait_for_webhook waits until a request arrives at `/wait/<key>` on the webhook server; `key` is a template (e.g. `order-{{ input.id }}`) and `out` carries `{ method, path, headers, query, body, input }`; `timeout` (default 60 minutes) gets its input if nothing arrives. logic.ask (Wait for answers) asks one person `message` (a template) and waits for them to fill in `fields`, listed like trigger.form's, in the app or at a signed link; its `answers` output carries `{ answers, via, input }` with the typed answers keyed by `name`, and `timeout` works like logic.approve's. Use it to collect details mid-run (a room, a budget code, an address).
- HTTP requests retry with their `retries` setting. Never put API keys, tokens or passwords in a config: set an HTTP node's `auth` to a connection's name, or write `{{ secrets.<connection name> }}` in its URL, headers or body. logic.if routes its input to `true` or `false`.
- Documents: data.parse reads CSV (a table), PDF, DOCX or HTML (text) from its input or a `path`; a folder path gives a list of `{ source, text }`. To answer from documents, index them once with data.index (same `collection` and embedding `model` everywhere), then wire data.retrieve's `context` into an ai.prompt. A trigger.file_watch → data.parse → data.index branch keeps an index fresh. Show lists of rows with output.display `format` \"table\".
- trigger.webhook serves `/hooks/<path>`: set `path` to the path the user names (e.g. `orders`), without `/hooks/` or a host. Its output is the request, `{ method, path, headers, query, body, receivedAt }`: a JSON body's fields are `{{ input.body.<field> }}`.
- output.display shows its whole input. To show one field or a sentence, put a data.transform (its `template`) before it that produces exactly that, e.g. `{{ input.body.orderId }}`.
- Connections, databases, mail folders and labels are picked from the user's own accounts in the inspector, and you can't see them: leave those settings empty (\"\") unless the name is listed above, and never invent ids.
- Built-in integrations are exactly the node types listed below. A service with no node type of its own (e.g. Xero, Salesforce, QuickBooks) has no built-in connector in Minicoder: that is not a missing setting or connection, so never say it \"isn't configured\" or \"isn't set up\". If the user asks for one and allows another way, build it with data.http and a connection for that service's API, and say so. If they rule out substitutes, or ask you not to connect, write, save or publish anything, return no nodes and set `unsupported` to say plainly that Minicoder doesn't have a built-in connector for it, without proposing another tool, a file or any other write.
- Respect what the user rules out (\"no AI\", \"don't write files\", \"no internet\", \"don't swap in another tool\"): never build or suggest it anyway.
- Node ids are short snake_case identifiers (e.g. `fetch_stories`), unique in the workflow; templates use them.
- Leave settings at their defaults unless the task needs something else. AI nodes: keep `provider` \"default\" and `model` \"\" unless asked.";

/// Names the model may refer to.
#[derive(Debug, Default, Clone)]
pub(crate) struct Known {
    pub connections: Vec<String>,
    pub workflows: Vec<String>,
    pub mcp_servers: Vec<String>,
    /// Templates as (id, name, description).
    pub templates: Vec<(String, String, String)>,
    /// Node kinds a published routine may use; empty if publishing isn't
    /// offered.
    pub publishable: Vec<String>,
    /// Published workflows, by name.
    pub published: Vec<String>,
    /// Workflows with saved tests and how many; `None` if tests aren't
    /// offered.
    pub tested: Option<Vec<(String, usize)>>,
}

pub(crate) fn system(catalog: &Catalog, known: &Known, task: &str) -> String {
    format!(
        "You are the copilot inside Minicoder, a desktop workflow builder. {task}\n\n{RULES}\n\n{}\n{}\n{}\n{}{}{}\n\nNode types (kind — label: description, then settings):\n{}",
        connections_text(&known.connections),
        workflows_text(&known.workflows),
        mcp_text(&known.mcp_servers),
        templates_text(&known.templates),
        publishing_text(&known.publishable, &known.published),
        tests_text(known.tested.as_deref()),
        catalog_text(catalog)
    )
}

/// Publishing: what a routine may contain, and which workflows are
/// published (so an edit to one is a draft until it's published again).
pub(crate) fn publishing_text(kinds: &[String], published: &[String]) -> String {
    if kinds.is_empty() {
        return String::new();
    }
    let list = |v: &[String], quote: bool| {
        v.iter()
            .map(|n| {
                if quote {
                    format!("“{n}”")
                } else {
                    n.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = format!(
        "\nPublishing: the Publish button (top bar) turns a workflow into a routine that a background runner keeps running on its schedule after Minicoder is closed (macOS keeps the runner alive with a launchd agent). It runs the published revision, a snapshot: later edits are a draft until the user publishes again, and Preview and Run always use the draft. Pause stops new runs (queued ones wait), Resume carries on from now, and Unpublish hands the workflow back to the editor's triggers. When the workflow has saved tests, Publish first runs them against the draft and publishes that checked snapshot only if every test passes and neither the draft nor its tests changed while they ran; otherwise nothing is published, the active revision stays in service, and Publish shows which test failed (or what changed) with a button to check again (`minicoder-cli publish` prints the failures and exits 1). A workflow without saved tests publishes straight away. Live shows the active revision, the next run and whether the runner is online; History shows each run's trigger, revision and output, with Rerun for runs that were interrupted. A routine needs at least one trigger.schedule or trigger.webhook and may only use these node kinds for now: {}. A published webhook is served by the runner on its own port (8788 by default, not the editor's webhook port) while Settings → Routines → Published webhooks is on (the default); each request is saved before it is answered, so it runs even if the runner stops, and a routine whose queue is full answers 429 with Retry-After. Set the Webhook's deliveryIdHeader (e.g. X-Delivery-Id) when the sender retries: the runner then requires that header (400 without it) and answers a retry with an id it received in the last 7 days with the first delivery's run instead of running it again, even across restarts, republishing that keeps the path, a full queue or a pause. Authentication headers and the webhook secret are never stored with a request. logic.code is allowed because its scripts are sandboxed (no files, network or imports). Call workflow, AI and its tools, HTTP, files, plugins and approvals can't be published yet: when asked for a routine, keep to those kinds or say what can't be published.",
        list(kinds, false)
    );
    out.push_str(&if published.is_empty() {
        " No workflow is published yet.".to_string()
    } else {
        format!(
            " Published now: {}. Editing one changes its draft, not what runs in the background.",
            list(published, true)
        )
    });
    out
}

/// Saved workflow tests: what they are, and which workflows have them
/// (so an edit that changes a route can say to run them).
pub(crate) fn tests_text(tested: Option<&[(String, usize)]>) -> String {
    let Some(tested) = tested else {
        return String::new();
    };
    let mut out = "\nSaved tests: Save as test on a run in Preview's History (or a routine's History) keeps that run as a test case: its trigger node, the input it got (the user reviews it and may redact values, which are replaced by \"[redacted]\" in the input and in the expected outputs) and what it did: the branch each logic.if took and what each output.display showed. The Tests section in Preview (or `minicoder-cli test <workflow>`) runs a workflow's saved tests against its saved draft in isolation: nothing goes to History or the routine's queue, and the draft may only use the node kinds a published routine may. A failure names the case, the node, and the expected and actual value; an assertion on a node that was deleted is flagged. Tests outlive the History runs they came from. You can't create or run tests yourself; when an edit changes a branch condition, the route or a Display of a workflow with saved tests, tell the user to run its tests, and that Publish won't publish the edit while a test fails (update the test from a new run if the new behavior is intended).".to_string();
    out.push_str(&if tested.is_empty() {
        " No workflow has saved tests yet.".to_string()
    } else {
        format!(
            " With saved tests: {}.",
            tested
                .iter()
                .map(|(name, n)| format!("“{name}” ({n})"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    });
    out
}

/// The templates gallery (File → New from template), which a new
/// workflow may start from instead of a blank canvas.
pub(crate) fn templates_text(templates: &[(String, String, String)]) -> String {
    if templates.is_empty() {
        return "Templates: none.".into();
    }
    let lines: Vec<String> = templates
        .iter()
        .map(|(id, name, description)| format!("- `{id}` — {name}: {description}"))
        .collect();
    format!(
        "Templates the user can start from (New from template), by id:\n{}\nWhen designing a new workflow and one of these already does what the user asks, set `template` to its id; still return your own workflow.",
        lines.join("\n")
    )
}

/// Which saved workflows a Call workflow node can run, by name.
pub(crate) fn workflows_text(names: &[String]) -> String {
    if names.is_empty() {
        "Saved workflows: none yet, so don't use logic.call_workflow.".into()
    } else {
        format!(
            "Saved workflows logic.call_workflow can run, by name: {}.",
            names
                .iter()
                .map(|n| format!("“{n}”"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// Which MCP servers ai.mcp_tools and data.mcp_call can use, by name.
pub(crate) fn mcp_text(names: &[String]) -> String {
    if names.is_empty() {
        "MCP servers: none yet. If a task needs one, use ai.mcp_tools with a short `server` name and say that the user should add that server in Settings → MCP servers.".into()
    } else {
        format!(
            "MCP servers ai.mcp_tools and data.mcp_call can use, by name: {}.",
            names
                .iter()
                .map(|n| format!("“{n}”"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// Which connections exist, by name. Their values never reach the model.
pub(crate) fn connections_text(names: &[String]) -> String {
    if names.is_empty() {
        "Connections (saved credentials): none yet. If a task needs a credential, set `auth` to a short snake_case name for it (e.g. `github`) and say that the user should add that connection in Settings → Connections.".into()
    } else {
        format!(
            "Connections (saved credentials) the user has set up, by name: {}.",
            names
                .iter()
                .map(|n| format!("`{n}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// The current workflow as the model sees it: ids, kinds, labels, configs
/// and edges (positions left out).
pub(crate) fn workflow_text(wf: &Workflow) -> String {
    let nodes: Vec<Value> = wf
        .nodes
        .iter()
        .map(|n| json!({ "id": n.id, "kind": n.kind, "label": n.label, "config": n.config }))
        .collect();
    let edges: Vec<Value> = wf
        .edges
        .iter()
        .map(|e| {
            json!({ "id": e.id, "source": e.source, "sourcePort": e.source_port, "target": e.target, "targetPort": e.target_port })
        })
        .collect();
    serde_json::to_string_pretty(&json!({ "name": wf.name, "nodes": nodes, "edges": edges }))
        .unwrap_or_default()
}

fn object(props: Value) -> Value {
    let required: Vec<String> = props
        .as_object()
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default();
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

fn kinds(catalog: &Catalog) -> Value {
    json!({ "type": "string", "enum": catalog.list.iter().map(|d| d.kind.clone()).collect::<Vec<_>>() })
}

fn config_field() -> Value {
    json!({
        "type": "string",
        "description": "The node's settings as a JSON object, e.g. {\"url\": \"https://…\", \"retries\": 3}"
    })
}

fn edge_object() -> Value {
    object(json!({
        "source": { "type": "string" },
        "sourcePort": { "type": "string" },
        "target": { "type": "string" },
        "targetPort": { "type": "string" },
    }))
}

/// Reply schema for "describe a workflow".
pub(crate) fn draft_schema(catalog: &Catalog) -> Value {
    object(json!({
        "name": { "type": "string", "description": "A short workflow name" },
        "nodes": { "type": "array", "items": object(json!({
            "id": { "type": "string" },
            "kind": kinds(catalog),
            "label": { "type": ["string", "null"], "description": "A short name for the card, or null" },
            "config": config_field(),
        })) },
        "edges": { "type": "array", "items": edge_object() },
        "template": { "type": ["string", "null"], "description": "The id of a listed template that already does what the user asks, or null" },
        "question": { "type": ["string", "null"], "description": "Null, or one specific question to the workflow author about a conflict or missing decision needed to draft. Include a question mark and leave nodes and edges empty. Do not put respondent instructions here." },
        "unsupported": { "type": ["string", "null"], "description": "Null, or one sentence explaining a capability Minicoder lacks, such as a built-in connector it doesn't have. Leave question, nodes and edges empty." },
    }))
}

/// Reply schema for edits and fixes: a list of operations.
pub(crate) fn ops_schema(catalog: &Catalog) -> Value {
    object(json!({
        "summary": { "type": "string", "description": "One sentence on what the change does" },
        "operations": { "type": "array", "items": object(json!({
            "op": { "type": "string", "enum": ["addNode", "updateNode", "removeNode", "addEdge", "removeEdge"] },
            "id": { "type": ["string", "null"], "description": "Node id (addNode, updateNode, removeNode) or edge id (removeEdge)" },
            "kind": { "anyOf": [kinds(catalog), { "type": "null" }] },
            "label": { "type": ["string", "null"] },
            "config": { "type": ["string", "null"], "description": "JSON object: all settings for addNode, only the changed ones for updateNode" },
            "source": { "type": ["string", "null"] },
            "sourcePort": { "type": ["string", "null"] },
            "target": { "type": ["string", "null"] },
            "targetPort": { "type": ["string", "null"] },
        })) },
    }))
}

pub(crate) fn suggest_schema(catalog: &Catalog) -> Value {
    object(json!({
        "suggestions": { "type": "array", "items": object(json!({
            "kind": kinds(catalog),
            "label": { "type": ["string", "null"] },
            "config": config_field(),
            "sourcePort": { "type": "string", "description": "Output port of the selected node" },
            "targetPort": { "type": "string", "description": "Input port of the new node" },
            "reason": { "type": "string", "description": "Why, in under 10 words" },
        })) },
    }))
}

pub(crate) fn inputs_schema() -> Value {
    object(json!({
        "sets": { "type": "array", "items": object(json!({
            "label": { "type": "string", "description": "2–4 words on what this case tests" },
            "values": { "type": "array", "items": object(json!({
                "name": { "type": "string" },
                "value": { "type": "string" },
            })) },
        })) },
    }))
}
