use std::sync::{Arc, Mutex};

use flow_ai::testing::Scripted;
use flow_ai::{AiError, Output, Role};
use flow_core::Position;
use serde_json::{Value, json};

use super::*;

fn copilot(replies: Scripted) -> (Copilot, Arc<Scripted>) {
    let scripted = Arc::new(replies);
    let ai = Arc::new(Ai::with_provider(scripted.clone()));
    (Copilot::new(ai), scripted)
}

fn reply(v: Value) -> String {
    v.to_string()
}

fn quiet() -> impl Fn(Progress) + Send + Sync {
    |_| {}
}

fn node(id: &str, kind: &str, config: Value) -> Node {
    let d = flow_nodes::catalog()
        .into_iter()
        .find(|d| d.kind == kind)
        .unwrap();
    let mut full = d.default_config();
    if let (Some(full), Some(cfg)) = (full.as_object_mut(), config.as_object()) {
        full.extend(cfg.clone());
    }
    Node {
        id: id.into(),
        kind: kind.into(),
        label: None,
        position: Position { x: 1.0, y: 2.0 },
        config: full,
        pinned: None,
    }
}

fn edge(id: &str, s: &str, sp: &str, t: &str, tp: &str) -> Edge {
    Edge {
        id: id.into(),
        source: s.into(),
        source_port: sp.into(),
        target: t.into(),
        target_port: tp.into(),
    }
}

/// Manual → HTTP → Display.
fn fetch_flow() -> Workflow {
    Workflow {
        id: "wf".into(),
        name: "Fetch".into(),
        frames: Vec::new(),
        nodes: vec![
            node("start", "trigger.manual", json!({})),
            node(
                "fetch",
                "data.http",
                json!({ "url": "https://api.example.com/items" }),
            ),
            node("show", "output.display", json!({})),
        ],
        edges: vec![
            edge("e1", "start", "out", "fetch", "in"),
            edge("e2", "fetch", "out", "show", "in"),
        ],
    }
}

fn summarize_draft() -> Value {
    json!({
        "name": "Summarize a page",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "label": "Start", "config": "{\"fields\":[{\"name\":\"url\",\"type\":\"text\",\"value\":\"https://example.com\"}]}" },
            { "id": "fetch", "kind": "data.http", "label": null, "config": "{\"url\":\"{{ input.url }}\"}" },
            { "id": "summary", "kind": "ai.summarize", "label": "Summarize", "config": "{\"length\":\"short\"}" },
            { "id": "show", "kind": "output.display", "label": null, "config": "" }
        ],
        "edges": [
            { "source": "start", "sourcePort": "out", "target": "fetch", "targetPort": "in" },
            { "source": "fetch", "sourcePort": "out", "target": "summary", "targetPort": "in" },
            { "source": "summary", "sourcePort": "out", "target": "show", "targetPort": "in" }
        ]
    })
}

#[tokio::test]
async fn describe_builds_a_valid_graph_with_defaults() {
    let (c, scripted) = copilot(Scripted::new().text(&reply(summarize_draft())));
    let stages = Mutex::new(Vec::new());
    let progress = |p: Progress| {
        if !matches!(p, Progress::Drafting { chars, .. } if chars > 0) {
            stages.lock().unwrap().push(p);
        }
    };
    let draft = c.describe("Summarize a web page", &progress).await.unwrap();

    assert_eq!(draft.name, "Summarize a page");
    assert_eq!(draft.attempts, 1);
    assert_eq!(draft.nodes.len(), 4);
    assert_eq!(draft.edges.len(), 3);
    assert_eq!(draft.edges[0].id, "e_start_fetch");
    let fetch = &draft.nodes[1];
    assert_eq!(fetch.config["url"], "{{ input.url }}");
    assert_eq!(fetch.config["method"], "GET", "defaults are filled in");
    assert_eq!(fetch.config["retries"], 0);
    assert_eq!(draft.nodes[3].config["title"], "Result");
    assert_eq!(draft.nodes[2].label.as_deref(), Some("Summarize"));
    assert!(draft.notes.is_empty(), "{:?}", draft.notes);
    assert_eq!(
        *stages.lock().unwrap(),
        vec![
            Progress::Drafting {
                attempt: 1,
                chars: 0
            },
            Progress::Validating
        ]
    );

    let req = &scripted.requests()[0];
    assert_eq!(req.model, "anthropic/claude-sonnet-5.5");
    let system = req.system.as_deref().unwrap();
    assert!(
        system.contains("- data.http — HTTP request"),
        "the catalog is in the prompt"
    );
    assert!(system.contains("retries (integer 0–10) default 0"));
    assert!(system.contains("{{ nodes.<id>.output.<port> }}"));
    assert!(system.contains("Connections (saved credentials): none yet."));
    assert_eq!(req.messages[0].text(), "Summarize a web page");
    let Output::Json(schema) = &req.output else {
        panic!("structured output expected")
    };
    let kinds = schema["properties"]["nodes"]["items"]["properties"]["kind"]["enum"]
        .as_array()
        .unwrap();
    assert!(kinds.contains(&json!("ai.summarize")));
}

#[tokio::test]
async fn small_mistakes_are_repaired_in_place() {
    let messy = json!({
        "name": "",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "label": "", "config": { "fields": [{ "name": "q" }] } },
            { "id": "call api", "kind": "data.http", "label": null, "config": "{\"method\":\"post\",\"retries\":\"3\",\"timeoutSeconds\":9999,\"verbose\":true,\"failOnError\":\"false\"}" },
            { "id": "start", "kind": "output.display", "label": null, "config": "{\"title\": 42}" }
        ],
        "edges": [
            { "source": "start", "sourcePort": "output", "target": "call api", "targetPort": "input" },
            { "source": "call api", "sourcePort": "out", "target": "start_2", "targetPort": "value" }
        ]
    });
    let (c, _) = copilot(Scripted::new().text(&reply(messy)));
    let draft = c.describe("anything", &quiet()).await.unwrap();

    assert_eq!(draft.name, "Untitled workflow");
    let ids: Vec<&str> = draft.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["start", "call_api", "start_2"]);
    assert_eq!(draft.nodes[0].label, None);
    assert_eq!(
        draft.nodes[0].config["fields"][0],
        json!({ "name": "q", "type": "text", "value": "" })
    );
    let http = &draft.nodes[1].config;
    assert_eq!(http["method"], "POST");
    assert_eq!(http["retries"], 3);
    assert_eq!(http["timeoutSeconds"], 600);
    assert_eq!(http["failOnError"], false);
    assert!(http.get("verbose").is_none());
    assert_eq!(draft.nodes[2].config["title"], "42");
    assert_eq!(draft.edges[0].source_port, "out");
    assert_eq!(draft.edges[0].target_port, "in");
    assert_eq!(draft.edges[1].target_port, "in");
    let notes = draft.notes.join("\n");
    for expected in [
        "dropped unknown setting `verbose`",
        "clamped to 600",
        "renamed node `call api`",
    ] {
        assert!(notes.contains(expected), "{notes}");
    }
}

#[tokio::test]
async fn switch_case_ports_come_from_its_config() {
    let draft = json!({
        "name": "Triage",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "label": null, "config": "{}" },
            { "id": "route", "kind": "logic.switch", "label": null, "config": "{\"value\":\"{{ input.kind }}\",\"cases\":[\"bug\",\"idea\"]}" },
            { "id": "bugs", "kind": "output.display", "label": null, "config": "{}" },
            { "id": "rest", "kind": "output.display", "label": null, "config": "{}" }
        ],
        "edges": [
            { "source": "start", "sourcePort": "out", "target": "route", "targetPort": "in" },
            { "source": "route", "sourcePort": "case:bug", "target": "bugs", "targetPort": "in" },
            { "source": "route", "sourcePort": "default", "target": "rest", "targetPort": "in" }
        ]
    });
    let (c, _) = copilot(Scripted::new().text(&reply(draft)));
    let draft = c.describe("anything", &quiet()).await.unwrap();
    assert_eq!(draft.edges[1].source_port, "case:bug");
    assert_eq!(draft.attempts, 1, "the first reply was valid");
    let catalog = prompt::catalog_text(&Catalog::new(flow_nodes::catalog()));
    assert!(
        catalog.contains("one `case:<entry>` (any) per entry of `cases`"),
        "{catalog}"
    );
}

#[tokio::test]
async fn invalid_replies_are_retried_once_with_the_problems() {
    let mut bad = summarize_draft();
    bad["nodes"][2]["config"] = json!("{\"length\":\"tiny\"}");
    bad["edges"][1]["sourcePort"] = json!("body");
    bad["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "id": "branch", "kind": "logic.if", "label": null, "config": "{}" }));
    bad["edges"].as_array_mut().unwrap().push(
        json!({ "source": "branch", "sourcePort": "yes", "target": "show", "targetPort": "in" }),
    );
    let (c, scripted) = copilot(
        Scripted::new()
            .text(&reply(bad))
            .text(&reply(summarize_draft())),
    );
    let repairing = Mutex::new(Vec::new());
    let progress = |p: Progress| {
        if let Progress::Repairing { issues } = p {
            repairing.lock().unwrap().extend(issues);
        }
    };
    let draft = c.describe("Summarize a web page", &progress).await.unwrap();
    assert_eq!(draft.attempts, 2);
    assert_eq!(draft.nodes.len(), 4);

    let issues = repairing.lock().unwrap().clone();
    // `body` was repaired (HTTP has one output); `yes` can't be (If has two).
    assert_eq!(
        issues,
        [
            "edge `e_branch_show` uses missing port `yes` on node `branch`",
            "node `summary`: setting `length` must be one of short, medium, long, not \"tiny\"",
        ]
    );

    let second = &scripted.requests()[1];
    assert_eq!(second.messages.len(), 3);
    assert_eq!(second.messages[1].role, Role::Assistant);
    let follow_up = second.messages[2].text();
    assert!(
        follow_up.starts_with("Your reply has these problems:"),
        "{follow_up}"
    );
    assert!(follow_up.contains("missing port `yes`"));
}

#[tokio::test]
async fn gives_up_after_the_second_invalid_reply() {
    let cyclic = json!({
        "name": "Loop",
        "nodes": [
            { "id": "a", "kind": "data.transform", "label": null, "config": "{}" },
            { "id": "b", "kind": "data.transform", "label": null, "config": "{}" }
        ],
        "edges": [
            { "source": "a", "sourcePort": "out", "target": "b", "targetPort": "in" },
            { "source": "b", "sourcePort": "out", "target": "a", "targetPort": "in" }
        ]
    });
    let (c, _) = copilot(
        Scripted::new()
            .text(&reply(cyclic.clone()))
            .text("Sorry, here you go: not json"),
    );
    let err = c.describe("x", &quiet()).await.unwrap_err();
    let CopilotError::Invalid { message, issues } = err else {
        panic!("{err:?}")
    };
    assert_eq!(
        message,
        "The model's reply still had 1 problem after a second try."
    );
    assert_eq!(issues, ["the reply wasn't a JSON object"]);
}

#[tokio::test]
async fn missing_key_is_its_own_error() {
    let c = Copilot::new(Arc::new(Ai::offline()));
    let err = c
        .describe("Summarize my email", &quiet())
        .await
        .unwrap_err();
    assert_eq!(
        err,
        CopilotError::MissingKey {
            provider: ProviderKind::Openrouter,
            message: "No API key for OpenRouter. Add one in Settings → AI providers.".into()
        }
    );
    let wire = serde_json::to_value(&err).unwrap();
    assert_eq!(wire["kind"], "missingKey");
    assert_eq!(wire["provider"], "openrouter");

    let (c, _) = copilot(Scripted::new().error(AiError::Http {
        provider: "OpenRouter",
        status: 429,
        message: "rate limited".into(),
    }));
    let err = c.describe("x", &quiet()).await.unwrap_err();
    assert_eq!(err.to_string(), "OpenRouter returned 429: rate limited");
}

#[tokio::test]
async fn edit_proposes_a_reviewable_diff() {
    let ops = json!({
        "summary": "Retry the request and log failures to a file.",
        "operations": [
            { "op": "updateNode", "id": "fetch", "kind": null, "label": null, "config": "{\"retries\":3,\"failOnError\":false}", "source": null, "sourcePort": null, "target": null, "targetPort": null },
            { "op": "addNode", "id": "ok", "kind": "logic.if", "label": "Succeeded?", "config": "{\"condition\":\"{{ input.status < 400 }}\"}", "source": null, "sourcePort": null, "target": null, "targetPort": null },
            { "op": "addNode", "id": "log", "kind": "output.write_file", "label": "Log failures", "config": "{\"path\":\"~/failures.log\",\"append\":true}", "source": null, "sourcePort": null, "target": null, "targetPort": null },
            { "op": "addEdge", "id": null, "kind": null, "label": null, "config": null, "source": "fetch", "sourcePort": "out", "target": "ok", "targetPort": "in" },
            { "op": "addEdge", "id": null, "kind": null, "label": null, "config": null, "source": "ok", "sourcePort": "true", "target": "show", "targetPort": "in" },
            { "op": "addEdge", "id": null, "kind": null, "label": null, "config": null, "source": "ok", "sourcePort": "false", "target": "log", "targetPort": "in" }
        ]
    });
    let (c, scripted) = copilot(Scripted::new().text(&reply(ops)));
    let wf = fetch_flow();
    let p = c
        .edit(&wf, "add a retry and send failures to a file", &quiet())
        .await
        .unwrap();

    assert_eq!(p.summary, "Retry the request and log failures to a file.");
    let added: Vec<&str> = p.added_nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(added, ["ok", "log"]);
    assert_eq!(p.added_nodes[1].config["append"], true);
    assert_eq!(p.updated_nodes.len(), 1);
    assert_eq!(p.updated_nodes[0].node.id, "fetch");
    assert_eq!(p.updated_nodes[0].fields, ["failOnError", "retries"]);
    assert_eq!(
        p.updated_nodes[0].node.position,
        Position { x: 1.0, y: 2.0 },
        "kept"
    );
    assert_eq!(p.removed_nodes, Vec::<String>::new());
    // fetch → show is replaced: the display's input takes one edge.
    assert_eq!(p.removed_edges, ["e2"]);
    assert_eq!(p.added_edges.len(), 3);
    let lines: Vec<(ChangeKind, &str)> = p
        .items
        .iter()
        .map(|i| (i.change, i.text.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (ChangeKind::Changed, "Update HTTP request"),
            (ChangeKind::Added, "Add Succeeded?"),
            (ChangeKind::Added, "Add Log failures"),
            (ChangeKind::Added, "Connect HTTP request → Succeeded?"),
            (ChangeKind::Added, "Connect Succeeded? → Display"),
            (ChangeKind::Added, "Connect Succeeded? → Log failures"),
            (ChangeKind::Removed, "Disconnect HTTP request → Display"),
        ]
    );
    assert_eq!(
        p.items[0].detail.as_deref(),
        Some("failOnError: true → false · retries: 0 → 3")
    );

    let requests = scripted.requests();
    assert_eq!(requests[0].model, "anthropic/claude-sonnet-5.5");
    let user = requests[0].messages[0].text();
    assert!(user.contains("\"id\": \"fetch\""), "{user}");
    assert!(user.ends_with("Change request: add a retry and send failures to a file"));
}

#[tokio::test]
async fn edit_ignores_problems_the_workflow_already_had() {
    let mut wf = fetch_flow();
    // Pre-existing: a list input fed an object.
    wf.nodes.push(node("each", "logic.loop", json!({})));
    wf.edges.push(edge("e3", "fetch", "out", "each", "in"));
    let ops = json!({ "summary": "Rename", "operations": [
        { "op": "updateNode", "id": "show", "label": "Show items", "config": null }
    ]});
    let (c, _) = copilot(Scripted::new().text(&reply(ops)));
    let p = c.edit(&wf, "rename the display", &quiet()).await.unwrap();
    assert_eq!(p.updated_nodes[0].fields, ["label"]);
    assert_eq!(p.items[0].detail.as_deref(), Some("name → \"Show items\""));
}

#[tokio::test]
async fn edit_ops_that_miss_are_sent_back() {
    let first = json!({ "summary": "x", "operations": [
        { "op": "removeNode", "id": "ghost" },
        { "op": "addNode", "id": "x", "kind": "data.nope" },
        { "op": "explode" }
    ]});
    let second = json!({ "summary": "Remove the display", "operations": [{ "op": "removeNode", "id": "show" }]});
    let (c, scripted) = copilot(Scripted::new().text(&reply(first)).text(&reply(second)));
    let p = c
        .edit(&fetch_flow(), "remove the display", &quiet())
        .await
        .unwrap();
    assert_eq!(p.attempts, 2);
    assert_eq!(p.removed_nodes, ["show"]);
    assert_eq!(p.removed_edges, ["e2"]);
    assert_eq!(p.items.len(), 1, "the edge goes with its node");
    let follow_up = scripted.requests()[1].messages[2].text();
    assert!(follow_up.contains("operation 1 (removeNode): there is no node `ghost`"));
    assert!(follow_up.contains("operation 2 (addNode): needs a known `kind`"));
    assert!(follow_up.contains("operation 3: unknown op `explode`"));
}

#[tokio::test]
async fn new_ids_never_clash_with_existing_ones() {
    let ops = json!({ "summary": "Another display", "operations": [
        { "op": "addNode", "id": "show", "kind": "output.display", "config": "{\"title\":\"Raw\"}" },
        { "op": "addEdge", "source": "fetch", "sourcePort": "out", "target": "show", "targetPort": "in" }
    ]});
    let (c, _) = copilot(Scripted::new().text(&reply(ops)));
    let p = c
        .edit(&fetch_flow(), "also show the raw response", &quiet())
        .await
        .unwrap();
    assert_eq!(p.added_nodes[0].id, "show_2");
    assert_eq!(
        p.added_edges[0].target, "show_2",
        "later ops follow the rename"
    );
    assert!(p.removed_edges.is_empty());
}

#[tokio::test]
async fn fix_sends_the_validation_errors() {
    let mut wf = fetch_flow();
    wf.nodes.push(node("each", "logic.loop", json!({})));
    wf.edges.push(edge("e3", "fetch", "out", "each", "in"));
    let ops = json!({ "summary": "Pull the items list out first.", "operations": [
        { "op": "removeEdge", "id": "e3" },
        { "op": "addNode", "id": "items", "kind": "data.transform", "config": "{\"template\":\"{{ input.body.items }}\"}" },
        { "op": "addEdge", "source": "fetch", "sourcePort": "out", "target": "items", "targetPort": "in" },
        { "op": "addEdge", "source": "items", "sourcePort": "out", "target": "each", "targetPort": "in" }
    ]});
    let (c, scripted) = copilot(Scripted::new().text(&reply(ops)));

    let issues = c.validate(&wf);
    assert_eq!(
        issues,
        [Issue {
            node: None,
            message: "edge `e3` connects incompatible port types".into()
        }]
    );
    let p = c.fix(&wf, &quiet()).await.unwrap();
    assert_eq!(p.removed_edges, ["e3"]);
    assert_eq!(p.added_nodes[0].id, "items");
    let user = scripted.requests()[0].messages[0].text();
    assert!(
        user.ends_with("Validation errors:\n- edge `e3` connects incompatible port types"),
        "{user}"
    );

    let err = c.fix(&fetch_flow(), &quiet()).await.unwrap_err();
    assert!(matches!(err, CopilotError::BadRequest { .. }), "{err:?}");
}

#[test]
fn validate_names_nodes_by_label() {
    let (c, _) = copilot(Scripted::new());
    let mut wf = fetch_flow();
    wf.nodes[1].label = Some("Get items".into());
    wf.nodes[1].config["method"] = json!("FETCH");
    wf.nodes[2].config["format"] = json!(3);
    let issues = c.validate(&wf);
    let messages: Vec<&str> = issues.iter().map(|i| i.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "“Get items”: setting `method` must be one of GET, POST, PUT, PATCH, DELETE, not \"FETCH\"",
            "“Display”: setting `format` must be text, not a number",
        ]
    );
    assert_eq!(issues[0].node.as_deref(), Some("fetch"));
}

#[tokio::test]
async fn suggestions_get_ports_that_fit_and_full_configs() {
    let s = json!({ "suggestions": [
        { "kind": "ai.extract", "label": "Pull fields", "config": "{\"instructions\":\"titles\"}", "sourcePort": "body", "targetPort": "in", "reason": "Turn the response into data" },
        { "kind": "data.made_up", "label": null, "config": "{}", "sourcePort": "out", "targetPort": "in", "reason": "?" },
        { "kind": "logic.loop", "label": null, "config": "{}", "sourcePort": "out", "targetPort": "in", "reason": "object can't feed a list" },
        { "kind": "logic.if", "label": "OK?", "config": "{\"condition\": 5}", "sourcePort": "out", "targetPort": "x", "reason": "Check the status" }
    ]});
    let next = reply(json!({ "suggestions": [{
        "kind": "output.notion_create_page", "label": null, "config": "{}",
        "sourcePort": "display", "targetPort": "in", "reason": "Archive the result after review"
    }] }));
    let (c, scripted) = copilot(Scripted::new().text(&reply(s)).text(&next));
    let list = c.suggest(&fetch_flow(), "fetch").await.unwrap();
    assert_eq!(scripted.requests()[0].model, "anthropic/claude-haiku-5.5");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].kind, "ai.extract");
    assert_eq!(list[0].source_port, "out");
    assert_eq!(list[0].config["instructions"], "titles");
    assert_eq!(list[0].config["provider"], "default");
    assert_eq!(list[1].target_port, "in");
    assert_eq!(list[1].config["condition"], "5");

    let after_display = c.suggest(&fetch_flow(), "show").await.unwrap();
    assert_eq!(after_display[0].kind, "output.notion_create_page");
    assert_eq!(after_display[0].source_port, "display");

    let mut terminal = fetch_flow();
    terminal.nodes[2].kind = "output.write_file".into();
    terminal.nodes[2].label = Some("Write file".into());
    let err = c.suggest(&terminal, "show").await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "“Write file” has no outputs to connect to."
    );
}

#[tokio::test]
async fn suggestions_use_haiku_on_anthropic_and_keep_custom_defaults() {
    let suggestion = reply(json!({ "suggestions": [{
        "kind": "output.display", "label": null, "config": "{}",
        "sourcePort": "out", "targetPort": "in", "reason": "Show the response"
    }]}));
    let (c, scripted) = copilot(
        Scripted::new()
            .text(&suggestion)
            .text(&suggestion)
            .text(&suggestion),
    );
    let mut settings = c.ai.settings();
    settings.default_provider = ProviderKind::Anthropic;
    c.ai.set_settings(settings.clone());
    c.suggest(&fetch_flow(), "fetch").await.unwrap();

    settings.default_provider = ProviderKind::Openrouter;
    settings.openrouter_model = "openai/gpt-5-mini".into();
    c.ai.set_settings(settings.clone());
    c.suggest(&fetch_flow(), "fetch").await.unwrap();

    settings.default_provider = ProviderKind::Ollama;
    c.ai.set_settings(settings);
    c.suggest(&fetch_flow(), "fetch").await.unwrap();

    assert_eq!(
        scripted
            .requests()
            .into_iter()
            .map(|r| r.model)
            .collect::<Vec<_>>(),
        ["claude-haiku-5-5", "openai/gpt-5-mini", "llama3.2"]
    );
}

#[tokio::test]
async fn explain_uses_names_not_ids() {
    let (c, scripted) =
        copilot(Scripted::new().text("Calls the API, then passes `fetch`'s response to `show`."));
    let text = c.explain(&fetch_flow(), "fetch").await.unwrap();
    assert_eq!(
        text,
        "Calls the API, then passes “HTTP request”'s response to “Display”."
    );
    assert_eq!(scripted.requests()[0].output, Output::Text);
    let err = c.explain(&fetch_flow(), "nope").await.unwrap_err();
    assert!(matches!(err, CopilotError::BadRequest { .. }));
}

#[tokio::test]
async fn test_inputs_fit_the_form() {
    let mut wf = fetch_flow();
    wf.nodes[0].config["fields"] = json!([
        { "name": "topic", "type": "text", "value": "" },
        { "name": "count", "type": "number", "value": "5" },
        { "name": "draft", "type": "boolean", "value": "" }
    ]);
    let sets = json!({ "sets": [
        { "label": "Typical", "values": [{ "name": "topic", "value": "Rust" }, { "name": "count", "value": "5" }, { "name": "draft", "value": "false" }] },
        { "label": "Missing one", "values": [{ "name": "topic", "value": "x" }] },
        { "label": "Edge case", "values": [{ "name": "topic", "value": "" }, { "name": "count", "value": "0" }, { "name": "draft", "value": "true" }] }
    ]});
    let (c, _) = copilot(Scripted::new().text(&reply(sets)));
    let out = c.test_inputs(&wf).await.unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].label, "Typical");
    assert_eq!(
        Value::Object(out[0].values.clone()),
        json!({ "topic": "Rust", "count": "5", "draft": false })
    );
    assert_eq!(out[1].values["draft"], true);

    let mut none = fetch_flow();
    none.nodes.remove(0);
    let err = c.test_inputs(&none).await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "This workflow has no Manual trigger, so it takes no input."
    );
}

/// Strict structured output (OpenAI, OpenRouter) needs every object closed
/// and every property required.
#[test]
fn reply_schemas_suit_strict_mode() {
    fn walk(v: &Value, path: &str) {
        if v["type"] == "object" {
            assert_eq!(v["additionalProperties"], false, "{path}");
            let props: Vec<&String> = v["properties"].as_object().unwrap().keys().collect();
            let required: Vec<&str> = v["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap())
                .collect();
            assert_eq!(props.len(), required.len(), "{path}");
            for (k, p) in v["properties"].as_object().unwrap() {
                walk(p, &format!("{path}.{k}"));
            }
        }
        if let Some(items) = v.get("items") {
            walk(items, &format!("{path}[]"));
        }
        for (i, branch) in v["anyOf"].as_array().into_iter().flatten().enumerate() {
            walk(branch, &format!("{path}.anyOf[{i}]"));
        }
    }
    let catalog = Catalog::new(flow_nodes::catalog());
    walk(&prompt::draft_schema(&catalog), "draft");
    walk(&prompt::ops_schema(&catalog), "ops");
    walk(&prompt::suggest_schema(&catalog), "suggest");
    walk(&prompt::inputs_schema(), "inputs");
    let kind =
        &prompt::ops_schema(&catalog)["properties"]["operations"]["items"]["properties"]["kind"];
    assert_eq!(
        kind,
        &json!({ "anyOf": [
            { "type": "string", "enum": catalog.list.iter().map(|node| &node.kind).collect::<Vec<_>>() },
            { "type": "null" }
        ] })
    );
}

/// The copilot learns connection names (never values) for each request.
#[tokio::test]
async fn connections_are_offered_by_name() {
    let scripted = Arc::new(Scripted::new().text(&reply(summarize_draft())));
    let ai = Arc::new(Ai::with_provider(scripted.clone()));
    let names = Arc::new(Mutex::new(vec!["github".to_string()]));
    let c = Copilot::new(ai).with_connections({
        let names = names.clone();
        Arc::new(move || names.lock().unwrap().clone())
    });
    c.describe("Star counts", &quiet()).await.unwrap();
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(system.contains("by name: `github`."), "{system}");
    assert!(system.contains("set an HTTP node's `auth` to a connection's name"));
}

/// The copilot can call saved workflows by name and keeps error outputs.
#[tokio::test]
async fn saved_workflows_are_offered_and_error_outputs_survive_repair() {
    let draft = json!({
        "name": "Resilient",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "label": null, "config": "{}" },
            { "id": "fetch", "kind": "data.http", "label": null, "config": "{\"url\":\"https://example.com\",\"onError\":\"true\"}" },
            { "id": "summary", "kind": "logic.call_workflow", "label": null, "config": "{\"workflow\":\"Summarize page\"}" },
            { "id": "show", "kind": "output.display", "label": null, "config": "{}" },
            { "id": "oops", "kind": "output.display", "label": null, "config": "{}" }
        ],
        "edges": [
            { "source": "start", "sourcePort": "out", "target": "fetch", "targetPort": "in" },
            { "source": "fetch", "sourcePort": "out", "target": "summary", "targetPort": "in" },
            { "source": "summary", "sourcePort": "out", "target": "show", "targetPort": "in" },
            { "source": "fetch", "sourcePort": "error", "target": "oops", "targetPort": "in" }
        ]
    });
    let scripted = Arc::new(Scripted::new().text(&reply(draft)));
    let ai = Arc::new(Ai::with_provider(scripted.clone()));
    let c = Copilot::new(ai).with_workflows(Arc::new(|| vec!["Summarize page".to_string()]));
    let draft = c.describe("Fetch and summarize", &quiet()).await.unwrap();
    assert_eq!(draft.attempts, 1, "the first reply was valid");
    assert_eq!(draft.nodes[1].config["onError"], json!(true));
    assert_eq!(draft.edges[3].source_port, "error");
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(system.contains("by name: “Summarize page”."), "{system}");
    assert!(system.contains("`\"onError\": true`"), "{system}");
}

/// The copilot knows the MCP servers by name and the Phase 4 nodes: an
/// agent with an MCP server's tools and a web page reader, whose answer
/// is remembered for the next run.
#[tokio::test]
async fn mcp_servers_are_offered_and_agent_reach_nodes_validate() {
    let draft = json!({
        "name": "Researcher",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "label": null, "config": "{}" },
            { "id": "agent", "kind": "ai.agent", "label": null, "config": "{\"maxToolCalls\":10,\"askBefore\":[\"delete_issue\"],\"attachments\":[\"{{ input.path }}\"]}" },
            { "id": "github", "kind": "ai.mcp_tools", "label": "GitHub", "config": "{\"server\":\"github\",\"tools\":[\"search_issues\"]}" },
            { "id": "page", "kind": "data.fetch_page", "label": null, "config": "{}" },
            { "id": "seen", "kind": "data.kv_get", "label": null, "config": "{\"key\":\"seen\",\"default\":\"[]\"}" },
            { "id": "save", "kind": "data.kv_set", "label": null, "config": "{\"key\":\"seen\"}" },
            { "id": "show", "kind": "output.display", "label": null, "config": "{}" }
        ],
        "edges": [
            { "source": "start", "sourcePort": "out", "target": "seen", "targetPort": "in" },
            { "source": "seen", "sourcePort": "out", "target": "agent", "targetPort": "in" },
            { "source": "agent", "sourcePort": "tools", "target": "github", "targetPort": "in" },
            { "source": "agent", "sourcePort": "tools", "target": "page", "targetPort": "in" },
            { "source": "agent", "sourcePort": "out", "target": "save", "targetPort": "in" },
            { "source": "save", "sourcePort": "out", "target": "show", "targetPort": "in" }
        ]
    });
    let scripted = Arc::new(Scripted::new().text(&reply(draft)));
    let ai = Arc::new(Ai::with_provider(scripted.clone()));
    let c = Copilot::new(ai).with_mcp_servers(Arc::new(|| vec!["github".to_string()]));
    let draft = c.describe("Research new issues", &quiet()).await.unwrap();
    assert_eq!(draft.attempts, 1, "the first reply was valid");
    assert_eq!(draft.nodes[1].config["askBefore"], json!(["delete_issue"]));
    assert_eq!(draft.nodes[2].config["tools"], json!(["search_issues"]));
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(system.contains("can use, by name: “github”."), "{system}");
    for kind in [
        "ai.mcp_tools",
        "data.mcp_call",
        "data.fetch_page",
        "data.list_dir",
        "data.kv_get",
        "data.kv_set",
    ] {
        assert!(
            system.contains(&format!("- {kind} — ")),
            "{kind} missing from the catalog"
        );
    }
    assert!(system.contains("`askBefore`"), "{system}");
}

/// Phase 5: approvals branch on their options, and webhook waits validate.
#[tokio::test]
async fn approval_branches_come_from_its_options() {
    let draft = json!({
        "name": "Refund",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "label": null, "config": "{}" },
            { "id": "ok", "kind": "logic.approve", "label": null, "config": "{\"message\":\"Refund {{ input.amount }}?\",\"options\":[\"Refund\",\"Refuse\"],\"timeoutMinutes\":1440}" },
            { "id": "paid", "kind": "logic.wait_for_webhook", "label": null, "config": "{\"key\":\"refund-{{ input.choice }}\"}" },
            { "id": "done", "kind": "output.display", "label": null, "config": "{}" },
            { "id": "no", "kind": "output.display", "label": null, "config": "{}" },
            { "id": "late", "kind": "output.display", "label": null, "config": "{}" }
        ],
        "edges": [
            { "source": "start", "sourcePort": "out", "target": "ok", "targetPort": "in" },
            { "source": "ok", "sourcePort": "choice:Refund", "target": "paid", "targetPort": "in" },
            { "source": "ok", "sourcePort": "choice:Refuse", "target": "no", "targetPort": "in" },
            { "source": "ok", "sourcePort": "timeout", "target": "late", "targetPort": "in" },
            { "source": "paid", "sourcePort": "out", "target": "done", "targetPort": "in" }
        ]
    });
    let scripted = Arc::new(Scripted::new().text(&reply(draft)));
    let c = Copilot::new(Arc::new(Ai::with_provider(scripted.clone())));
    let draft = c
        .describe("Refunds need a manager", &quiet())
        .await
        .unwrap();
    assert_eq!(draft.attempts, 1, "the first reply was valid");
    assert_eq!(draft.edges[1].source_port, "choice:Refund");
    assert_eq!(
        draft.nodes[2].config["timeoutMinutes"],
        json!(60.0),
        "defaults filled in"
    );
    let system = scripted.requests()[0].system.clone().unwrap();
    for kind in ["logic.approve", "logic.wait_for_webhook"] {
        assert!(
            system.contains(&format!("- {kind} — ")),
            "{kind} missing from the catalog"
        );
    }
    assert!(
        system.contains("one `choice:<entry>` (object) per entry of `options`"),
        "{system}"
    );
}

/// The templates gallery is in the prompt, and "describe" passes on the
/// template the model points to, but only one that exists.
#[tokio::test]
async fn describe_can_point_to_a_template() {
    let template = flow_core::Template {
        id: "page-summary".into(),
        name: "Page summary".into(),
        description: "Summarizes a web page".into(),
        requires: Default::default(),
        node_count: 4,
        outlook_message_text: false,
        gmail_message_text: false,
        sub_workflows: vec![],
    };
    let mut draft = summarize_draft();
    draft["template"] = json!("page-summary");
    let mut made_up = summarize_draft();
    made_up["template"] = json!("not-a-template");
    let (c, scripted) = copilot(
        Scripted::new()
            .text(&reply(draft))
            .text(&reply(made_up))
            .text(&reply(summarize_draft())),
    );
    let c = c.with_templates(Arc::new(move || vec![template.clone()]));

    let d = c.describe("Summarize a web page", &quiet()).await.unwrap();
    assert_eq!(d.template.as_deref(), Some("page-summary"));
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(
        system.contains("- `page-summary` — Page summary: Summarizes a web page"),
        "{system}"
    );
    let Output::Json(schema) = &scripted.requests()[0].output else {
        panic!("structured output expected")
    };
    assert!(schema["properties"]["template"].is_object());

    let d = c.describe("Summarize a web page", &quiet()).await.unwrap();
    assert_eq!(d.template, None, "an unknown id is dropped");
    let d = c.describe("Summarize a web page", &quiet()).await.unwrap();
    assert_eq!(d.template, None);
}

/// Published routines (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 3): the
/// copilot knows what Publish does, what a routine may contain, and which
/// workflows are published, so it can say an edit is only a draft.
#[tokio::test]
async fn the_copilot_knows_about_publishing() {
    let draft = json!({
        "name": "Pulse",
        "nodes": [
            { "id": "clock", "kind": "trigger.schedule", "label": null, "config": "{\"cron\":\"0 9 * * *\",\"timezone\":\"Asia/Singapore\"}" },
            { "id": "show", "kind": "output.display", "label": null, "config": "{}" }
        ],
        "edges": [{ "source": "clock", "sourcePort": "out", "target": "show", "targetPort": "in" }]
    });
    let scripted = Arc::new(Scripted::new().text(&reply(draft)));
    let ai = Arc::new(Ai::with_provider(scripted.clone()));
    let c = Copilot::new(ai).with_publishing(
        &["trigger.schedule", "trigger.webhook", "output.display"],
        Arc::new(|| vec!["Singapore Shift Brief".to_string()]),
    );
    c.describe("A morning pulse that keeps running", &quiet())
        .await
        .unwrap();
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(
        system.contains("Publishing: the Publish button"),
        "{system}"
    );
    assert!(
        system.contains("Publish first runs them against the draft"),
        "{system}"
    );
    assert!(
        system.contains(
            "may only use these node kinds for now: trigger.schedule, trigger.webhook, output.display."
        ),
        "{system}"
    );
    // Phases 4 and 5: published webhooks, on by default, and retries
    // deduplicated by the delivery-id header.
    assert!(
        system.contains("Settings → Routines → Published webhooks is on (the default)"),
        "{system}"
    );
    assert!(system.contains("deliveryIdHeader"), "{system}");
    assert!(!system.contains("development"), "{system}");
    assert!(system.contains("answers 429"), "{system}");
    assert!(
        system.contains("Call workflow, AI and its tools"),
        "{system}"
    );
    assert!(
        system.contains("Published now: “Singapore Shift Brief”."),
        "{system}"
    );

    // Without publishing, nothing is said about it.
    let scripted = Arc::new(Scripted::new().text(&reply(json!({
        "name": "x", "nodes": [{ "id": "a", "kind": "trigger.manual", "label": null, "config": "{}" }], "edges": []
    }))));
    let c = Copilot::new(Arc::new(Ai::with_provider(scripted.clone())));
    let _ = c.describe("x", &quiet()).await;
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(!system.contains("Publishing:"), "{system}");
    assert!(!system.contains("Saved tests:"), "{system}");
}

/// Saved workflow tests (Phase 6): the copilot knows what they are and
/// which workflows have them, so it can say to run them after an edit.
#[tokio::test]
async fn the_copilot_knows_about_saved_tests() {
    let scripted = Arc::new(Scripted::new().text(&reply(json!({
        "name": "x", "nodes": [{ "id": "a", "kind": "trigger.manual", "label": null, "config": "{}" }], "edges": []
    }))));
    let c = Copilot::new(Arc::new(Ai::with_provider(scripted.clone())))
        .with_tests(Arc::new(|| vec![("Shipment Intake".to_string(), 2)]));
    let _ = c.describe("x", &quiet()).await;
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(system.contains("Saved tests: Save as test"), "{system}");
    assert!(
        system.contains("Publish won't publish the edit while a test fails"),
        "{system}"
    );
    assert!(system.contains("minicoder-cli test <workflow>"), "{system}");
    assert!(system.contains("nothing goes to History"), "{system}");
    assert!(
        system.contains("With saved tests: “Shipment Intake” (2)."),
        "{system}"
    );
}

/// Small local models write configs as JavaScript objects (#105).
#[test]
fn loose_configs_are_read() {
    let read = |s: &str| ops::parse_config(Value::String(s.into()), "node `x`").unwrap();
    assert_eq!(
        read("{prompt: '你好，{{ input.name }}！', maxTokens: 200,}"),
        json!({ "prompt": "你好，{{ input.name }}！", "maxTokens": 200 })
    );
    assert_eq!(
        read("{'fields': [{'name': 'name', 'type': 'text', 'value': \"小安\"},], 'x': True}"),
        json!({ "fields": [{ "name": "name", "type": "text", "value": "小安" }], "x": true })
    );
    assert_eq!(read("title: 'Greeting'"), json!({ "title": "Greeting" }));
    assert_eq!(
        read("\"{\\\"title\\\": \\\"Hi\\\"}\""),
        json!({ "title": "Hi" })
    );
    assert_eq!(
        read("```json\n{\"title\": \"Hi\"}\n```"),
        json!({ "title": "Hi" })
    );
    assert_eq!(
        read("{note: 'it\\'s \"quoted\"'}"),
        json!({ "note": "it's \"quoted\"" })
    );
    assert!(ops::parse_config(Value::String("greeting".into()), "node `x`").is_err());
}

/// The second reply settles: a node whose settings still can't be read
/// keeps its defaults instead of failing the whole draft (#105).
#[tokio::test]
async fn unreadable_configs_fall_back_to_defaults_on_the_last_try() {
    let bad = json!({
        "name": "问候",
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "label": null, "config": "{fields: [{name: 'name', type: 'text', value: '小安'}]}" },
            { "id": "show", "kind": "output.display", "label": null, "config": "显示问候" },
        ],
        "edges": [{ "source": "start", "sourcePort": "out", "target": "show", "targetPort": "in" }],
        "template": null,
        "question": null,
    });
    let (c, scripted) = copilot(Scripted::new().text(&reply(bad.clone())).text(&reply(bad)));
    let draft = c
        .describe("手动输入名字并显示问候", &quiet())
        .await
        .unwrap();
    assert_eq!(scripted.requests().len(), 2);
    assert_eq!(draft.attempts, 2);
    assert_eq!(draft.nodes[0].config["fields"][0]["value"], "小安");
    assert_eq!(draft.nodes[1].config["title"], "Result");
    assert!(
        draft
            .notes
            .iter()
            .any(|n| n.contains("node `show`") && n.contains("default settings")),
        "{:?}",
        draft.notes
    );
}

/// Ids the copilot can't know are cleared, the missing trigger is added,
/// and the draft says what to set up (#106).
#[tokio::test]
async fn invented_notion_bindings_are_cleared_and_need_setup() {
    let config = json!({
        "connection": "notion_test",
        "workspace": "notion_test",
        "dataSource": "notion_test",
        "dataSourceName": "Tasks",
        "hours": 168,
    })
    .to_string();
    let draft = json!({
        "name": "Recent Notion pages",
        "nodes": [
            { "id": "read", "kind": "data.notion_query", "label": "Read Notion database", "config": config },
            { "id": "show", "kind": "output.display", "label": null, "config": "{}" },
        ],
        "edges": [{ "source": "read", "sourcePort": "out", "target": "show", "targetPort": "in" }],
        "template": null,
        "question": null,
    });
    let (c, _) = copilot(Scripted::new().text(&reply(draft)));
    let d = c
        .describe(
            "Read pages edited in the last 7 days when I press Run",
            &quiet(),
        )
        .await
        .unwrap();
    let read = d.nodes.iter().find(|n| n.id == "read").unwrap();
    for key in ["connection", "workspace", "dataSource", "dataSourceName"] {
        assert_eq!(read.config[key], "", "{key}");
    }
    assert_eq!(read.config["hours"], 168);
    assert_eq!(d.nodes[0].kind, "trigger.manual");
    assert!(
        d.edges
            .iter()
            .any(|e| e.source == d.nodes[0].id && e.target == "read")
    );
    assert_eq!(
        d.setup,
        vec!["“Read Notion database”: choose its connection and database in the inspector"]
    );
    assert!(
        d.notes.iter().any(|n| n.contains("`notion_test`")),
        "{:?}",
        d.notes
    );
    assert!(
        c.validate(&Workflow {
            id: "wf".into(),
            name: d.name,
            frames: vec![],
            nodes: d.nodes,
            edges: d.edges
        })
        .is_empty()
    );
}

/// A connection the user has, and ids an edit leaves alone, are kept.
#[tokio::test]
async fn real_bindings_survive_an_edit() {
    let mut wf = fetch_flow();
    wf.nodes.push(node(
        "read",
        "data.notion_query",
        json!({ "connection": "notion", "dataSource": "0123456789abcdef0123456789abcdef", "dataSourceName": "Tasks" }),
    ));
    let ops = json!({
        "summary": "Look back two days",
        "operations": [{ "op": "updateNode", "id": "read", "kind": null, "label": null, "config": "{\"hours\": 48}", "source": null, "sourcePort": null, "target": null, "targetPort": null }],
    });
    let scripted = Arc::new(Scripted::new().text(&reply(ops)));
    let c = Copilot::new(Arc::new(Ai::with_provider(scripted)))
        .with_connections(Arc::new(|| vec!["notion".to_string()]));
    let p = c.edit(&wf, "look back two days", &quiet()).await.unwrap();
    let read = &p.updated_nodes[0].node;
    assert_eq!(read.config["connection"], "notion");
    assert_eq!(
        read.config["dataSource"],
        "0123456789abcdef0123456789abcdef"
    );
    assert_eq!(read.config["hours"], 48);
}

/// The path the user asked for survives under another name (#108), and
/// the copilot is told how to show one field of the request.
#[tokio::test]
async fn a_webhook_keeps_the_requested_path() {
    let draft = json!({
        "name": "Order ids",
        "nodes": [
            { "id": "hook", "kind": "trigger.webhook", "label": null, "config": "{\"endpoint\": \"http://127.0.0.1:8787/hooks/orders/\"}" },
            { "id": "pick", "kind": "data.transform", "label": null, "config": "{\"template\": \"{{ input.body.orderId }}\"}" },
            { "id": "show", "kind": "output.display", "label": null, "config": "{}" },
        ],
        "edges": [
            { "source": "hook", "sourcePort": "out", "target": "pick", "targetPort": "in" },
            { "source": "pick", "sourcePort": "out", "target": "show", "targetPort": "in" },
        ],
        "template": null,
        "question": null,
    });
    let (c, scripted) = copilot(Scripted::new().text(&reply(draft)));
    let d = c
        .describe(
            "A webhook at /hooks/orders that shows the order id",
            &quiet(),
        )
        .await
        .unwrap();
    assert_eq!(d.nodes[0].config["path"], "orders");
    assert!(d.nodes[0].config.get("endpoint").is_none());
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(system.contains("`{{ input.body.<field> }}`"), "{system}");
    assert!(system.contains("output.display shows its whole input"));
}

/// A contradictory request gets a question back, not a guess (#109).
#[tokio::test]
async fn describe_can_ask_instead_of_guessing() {
    let q = json!({
        "name": "",
        "nodes": [],
        "edges": [],
        "template": null,
        "question": "Should it run on a schedule or only when you press Run? You asked for both “never automatically” and “every hour”.",
    });
    let (c, scripted) = copilot(Scripted::new().text(&reply(q)));
    let err = c
        .describe("Run every hour but never run automatically", &quiet())
        .await
        .unwrap_err();
    assert_eq!(
        err,
        CopilotError::Question {
            message: "Should it run on a schedule or only when you press Run? You asked for both “never automatically” and “every hour”.".into()
        }
    );
    assert_eq!(scripted.requests().len(), 1);
    let schema = &prompt::draft_schema(&Catalog::new(flow_nodes::catalog()));
    assert_eq!(
        schema["properties"]["question"]["type"],
        json!(["string", "null"])
    );
}

#[tokio::test]
async fn respondent_instructions_retry_instead_of_asking_the_organizer() {
    let instructions = json!({
        "question": "Please enter your name and email, and provide any dietary notes if necessary.",
        "nodes": [],
        "edges": [],
    });
    let form = json!({
        "name": "Workshop signup",
        "nodes": [{
            "id": "form",
            "kind": "trigger.form",
            "config": {
                "fields": [
                    { "name": "name", "label": "Name", "type": "text", "required": true },
                    { "name": "email", "label": "Email", "type": "email", "required": true },
                    { "name": "dietary_notes", "label": "Dietary notes", "type": "long_text", "required": false }
                ],
                "thanks": "Thanks for signing up."
            }
        }],
        "edges": [],
    });
    let prompt =
        "Create a workshop signup form with required Name and Email and optional dietary notes.";
    let (c, _) = copilot(
        Scripted::new()
            .text(&reply(instructions.clone()))
            .text(&reply(form)),
    );
    let draft = c.describe(prompt, &quiet()).await.unwrap();
    assert_eq!(draft.attempts, 2);
    assert_eq!(draft.nodes[0].config["fields"].as_array().unwrap().len(), 3);
    assert!(draft.warnings.is_empty(), "{:?}", draft.warnings);

    let (c, _) = copilot(
        Scripted::new()
            .text(&reply(instructions.clone()))
            .text(&reply(instructions)),
    );
    let error = c.describe(prompt, &quiet()).await.unwrap_err();
    assert!(matches!(error, CopilotError::Invalid { .. }), "{error:?}");
}

#[tokio::test]
async fn an_exact_echo_warns_about_object_output_and_writes() {
    let incomplete = json!({
        "nodes": [
            { "id": "start", "kind": "trigger.manual", "config": {
                "fields": [{ "name": "message", "label": "Message", "type": "text", "required": true }]
            }},
            { "id": "show", "kind": "output.display" },
            { "id": "file", "kind": "output.write_file" }
        ],
        "edges": [
            { "source": "start", "sourcePort": "out", "target": "show", "targetPort": "in" },
            { "source": "start", "sourcePort": "out", "target": "file", "targetPort": "in" }
        ],
    });
    let (c, _) = copilot(Scripted::new().text(&reply(incomplete)));
    let draft = c.describe(
        "I want a little tool where I type a message, hit Run and see the exact same thing back. Keep it local; no AI.",
        &quiet(),
    ).await.unwrap();
    assert!(
        draft
            .warnings
            .iter()
            .any(|warning| warning.contains("whole input"))
    );
    assert!(
        draft
            .warnings
            .iter()
            .any(|warning| warning.contains("writes a file"))
    );
}

#[tokio::test]
async fn an_rsvp_draft_warns_about_missing_fields_calculation_and_response_mode() {
    let incomplete = json!({
        "nodes": [
            { "id": "form", "kind": "trigger.form", "config": {
                "respond": "right away",
                "fields": [
                    { "name": "name", "label": "Name", "type": "text", "required": true },
                    { "name": "email", "label": "Email", "type": "email", "required": false }
                ]
            }},
            { "id": "calculate", "kind": "logic.code", "config": { "script": "// Calculate total\ninput" } },
            { "id": "show", "kind": "output.display" }
        ],
        "edges": [
            { "source": "form", "sourcePort": "out", "target": "calculate", "targetPort": "in" },
            { "source": "calculate", "sourcePort": "out", "target": "show", "targetPort": "in" }
        ],
    });
    let (c, _) = copilot(Scripted::new().text(&reply(incomplete)));
    let draft = c.describe(
        "Build a form with required Name (text), required Email (email), and required Guests (number of additional people). Show the calculated total on the page after submission. Example: Maya with 2 guests should see a total of 3.",
        &quiet(),
    ).await.unwrap();
    let warnings = draft.warnings.join("\n");
    for expected in [
        "leaves it optional",
        "“guests” field",
        "passes the submitted answers through unchanged",
        "respond with the result",
        "Maya with 2 guests should see a total of 3",
    ] {
        assert!(warnings.contains(expected), "{warnings}");
    }
}

/// #119: a service with no node type is unsupported, not unconfigured, and
/// a request that rules out substitutes gets no file or tool swapped in.
#[tokio::test]
async fn describe_says_an_unsupported_connector_is_not_built_in() {
    let says = "Minicoder doesn't have a built-in Xero connector.";
    let q = json!({ "name": "", "nodes": [], "edges": [], "template": null, "question": null, "unsupported": says });
    let (c, scripted) = copilot(Scripted::new().text(&reply(q)));
    let err = c
        .describe(
            "Record a new invoice in Xero with a built-in Xero connection. If Xero isn't available, say so and don't swap in another tool. Do not connect, write or publish anything.",
            &quiet(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        CopilotError::Question {
            message: says.into()
        }
    );
    let system = scripted.requests()[0].system.clone().unwrap();
    assert!(system.contains(
        "has no built-in connector in Minicoder: that is not a missing setting or connection"
    ));
    assert!(system.contains("without proposing another tool, a file or any other write"));
    assert!(system.contains("Respect what the user rules out"));
    let schema = prompt::draft_schema(&Catalog::new(flow_nodes::catalog()));
    assert!(
        schema["properties"]["unsupported"]["description"]
            .as_str()
            .unwrap()
            .contains("built-in connector it doesn't have")
    );
}

/// A model that never answers, and notes when its request is dropped.
struct Hanging(Arc<std::sync::atomic::AtomicBool>);

struct DropFlag(Arc<std::sync::atomic::AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl flow_ai::Provider for Hanging {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
    }

    async fn chat(
        &self,
        _req: &ChatRequest,
        _on_delta: flow_ai::OnDelta<'_>,
    ) -> Result<flow_ai::ChatResponse, AiError> {
        let _guard = DropFlag(self.0.clone());
        futures::future::pending().await
    }
}

/// Cancel stops the model request itself, not only the UI's wait (#102).
#[tokio::test]
async fn cancel_drops_the_model_request() {
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ai = Arc::new(Ai::with_provider(Arc::new(Hanging(dropped.clone()))));
    let c = Arc::new(Copilot::new(ai));
    let task = tokio::spawn({
        let c = c.clone();
        async move {
            let progress = |_: Progress| {};
            c.tracked(Some("r1"), c.describe("Greet Maya", &progress))
                .await
        }
    });
    while !c.cancel("r1") {
        tokio::task::yield_now().await;
    }
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .expect("cancel returns promptly")
        .unwrap();
    assert!(
        matches!(result, Err(CopilotError::Cancelled { .. })),
        "{result:?}"
    );
    assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        !c.cancel("r1"),
        "a finished request can't be cancelled again"
    );
}

/// An edit that adds a Notion reader says, in its own list, what the new
/// step still needs, not only in the repair notes (#114).
#[tokio::test]
async fn an_added_notion_reader_needs_setup_in_the_proposal() {
    let config =
        json!({ "connection": "notion_main", "dataSource": "abc", "hours": 168 }).to_string();
    let ops = json!({
        "summary": "Read recent Notion pages",
        "operations": [
            { "op": "addNode", "id": "read", "kind": "data.notion_query", "label": "Read Notion database", "config": config, "source": null, "sourcePort": null, "target": null, "targetPort": null },
            { "op": "addEdge", "id": null, "kind": null, "label": null, "config": null, "source": "start", "sourcePort": "out", "target": "read", "targetPort": "in" },
        ],
    });
    let mut wf = fetch_flow();
    // An existing step that already needed setup isn't this change's to report.
    wf.nodes.push(node("old", "data.notion_query", json!({})));
    let (c, _) = copilot(Scripted::new().text(&reply(ops)));
    let p = c
        .edit(
            &wf,
            "Add a read-only Notion reader for the last 7 days",
            &quiet(),
        )
        .await
        .unwrap();
    let read = &p.added_nodes[0];
    assert_eq!(read.config["connection"], "");
    assert_eq!(
        p.setup,
        vec!["“Read Notion database”: choose its connection and database in the inspector"]
    );
    assert!(
        p.notes.iter().all(|n| !n.contains("in the inspector")),
        "{:?}",
        p.notes
    );
}

/// A draft that lost what was asked says so (#113): a schedule at the
/// wrong time and zone, a Display that fell back to defaults, and AI in a
/// draft that asked for none. Harmless repairs stay in `notes`.
#[tokio::test]
async fn drafts_warn_about_what_they_lost() {
    let bad = json!({
        "name": "Review reminder",
        "nodes": [
            { "id": "when", "kind": "trigger.schedule", "label": "Weekdays", "config": "{\"cron\":\"0 9 * * 1-5\",\"timezone\":\"local\"}" },
            { "id": "ask", "kind": "ai.prompt", "label": null, "config": "{}" },
            { "id": "show", "kind": "output.display", "label": "Reminder", "config": "show 'Time to review'" },
        ],
        "edges": [
            { "source": "when", "sourcePort": "out", "target": "ask", "targetPort": "in" },
            { "source": "ask", "sourcePort": "out", "target": "show", "targetPort": "in" },
        ],
        "template": null,
        "question": null,
    });
    let (c, _) = copilot(Scripted::new().text(&reply(bad.clone())).text(&reply(bad)));
    let d = c
        .describe(
            "Every weekday at 9:30 a.m. Singapore time show ‘Time to review’. No real notifications, network calls, AI, or publication; just draft it.",
            &quiet(),
        )
        .await
        .unwrap();
    let w = d.warnings.join("\n");
    assert!(
        w.contains("“Reminder”: its settings couldn't be read"),
        "{w}"
    );
    assert!(
        w.contains("You asked for no AI, but the draft uses “Prompt”"),
        "{w}"
    );
    assert!(
        w.contains("You asked for 9:30 AM, but “Weekdays” runs at 9:00 AM"),
        "{w}"
    );
    assert!(
        w.contains("You asked for Singapore time, but “Weekdays” uses this computer's time zone"),
        "{w}"
    );
}

/// Nothing to warn about when the draft does what was asked.
#[tokio::test]
async fn drafts_that_keep_the_request_have_no_warnings() {
    let good = json!({
        "name": "Review reminder",
        "nodes": [
            { "id": "when", "kind": "trigger.schedule", "label": null, "config": "{\"cron\":\"30 9 * * 1-5\",\"timezone\":\"Asia/Singapore\"}" },
            { "id": "show", "kind": "output.display", "label": null, "config": "{\"title\":\"Time to review\"}" },
        ],
        "edges": [{ "source": "when", "sourcePort": "out", "target": "show", "targetPort": "in" }],
        "template": null,
        "question": null,
    });
    let (c, _) = copilot(Scripted::new().text(&reply(good)));
    let d = c
        .describe(
            "Every weekday at 9:30 a.m. Singapore time show ‘Time to review’. No AI.",
            &quiet(),
        )
        .await
        .unwrap();
    assert!(d.warnings.is_empty(), "{:?}", d.warnings);
}
