use std::sync::{Arc, Mutex};

use flow_core::{Connection, ConnectionKind};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

type Handler = Arc<dyn Fn(&str, &str) -> (u16, String) + Send + Sync>;

/// A local stand-in for Notion's API: answers each request with
/// `handler(request line, body)` and records each request's head and body.
async fn fake(handler: Handler) -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let (handler, log) = (handler.clone(), log.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = vec![0; 8192];
                loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len = text[..end]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf).into_owned();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                log.lock()
                    .unwrap()
                    .push((head.to_string(), body.to_string()));
                let line = head.lines().next().unwrap_or_default();
                let (status, body) = handler(line, body);
                let retry = if status == 429 {
                    "retry-after: 0\r\n"
                } else {
                    ""
                };
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{retry}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (base, seen)
}

const DS: &str = "2f1e9c4a-0b7d-4c1e-9a55-3d2b8e6f7a10";
const OTHER_DS: &str = "9a9a9a9a-0b7d-4c1e-9a55-3d2b8e6f7a10";
const WS: &str = "ws-acme";
const TOKEN: &str = "ntn_s3cret_token";

fn token() -> Token {
    Token {
        token: TOKEN.into(),
        workspace_id: WS.into(),
        workspace_name: "Acme".into(),
        bot_id: "bot-1".into(),
        bot_name: "MiniCoder".into(),
        write_grant: None,
    }
}

fn connection(kind: ConnectionKind, hosts: &[&str]) -> Connection {
    Connection {
        id: "c-notion".into(),
        name: "notion".into(),
        kind,
        header: None,
        host_allowlist: hosts.iter().map(|h| h.to_string()).collect(),
    }
}

fn secrets_with(c: Connection, value: Option<&str>) -> Secrets {
    let mut keys = flow_ai::MemoryKeys::default();
    if let Some(v) = value {
        keys = keys.with_secret("c-notion", v);
    }
    Secrets::new(Arc::new(vec![c]), Arc::new(keys))
}

fn secrets() -> Secrets {
    secrets_with(
        connection(ConnectionKind::Notion, &["127.0.0.1"]),
        Some(&token().to_value()),
    )
}

fn config() -> Value {
    json!({
        "connection": "notion",
        "workspace": WS,
        "workspaceName": "Acme",
        "dataSource": DS,
        "dataSourceName": "Customer Feedback",
        "hours": 168,
    })
}

fn page(id: &str, title: &str, status: &str) -> Value {
    json!({
        "object": "page",
        "id": id,
        "url": format!("https://www.notion.so/{id}"),
        "last_edited_time": "2026-12-04T09:30:00.000Z",
        "parent": { "type": "data_source_id", "data_source_id": DS, "database_id": "db-1" },
        "properties": {
            "Name": { "id": "title", "type": "title", "title": [
                { "type": "text", "plain_text": title }
            ] },
            "Status": { "id": "s", "type": "status", "status": { "name": status } },
        },
    })
}

/// Collects the faults a step reports.
fn ctx() -> (NodeContext, Arc<Mutex<Vec<flow_core::Fault>>>) {
    let faults = Arc::new(Mutex::new(Vec::new()));
    let f = faults.clone();
    let ctx = NodeContext::new(
        "run",
        "node",
        Value::Null,
        json!({}),
        tokio_util::sync::CancellationToken::new(),
        Arc::new(move |s| {
            if let crate::NodeSignal::Fault(fault) = s {
                f.lock().unwrap().push(fault);
            }
        }),
    );
    (ctx, faults)
}

async fn run(api: &str, secrets: Secrets) -> (Result<Ports, NodeError>, Vec<flow_core::Fault>) {
    let (ctx, faults) = ctx();
    let result = NotionQuery::new(secrets, api)
        .with_max_wait(Duration::from_millis(10))
        .execute(Ports::new(), &config(), &ctx)
        .await;
    let faults = faults.lock().unwrap().clone();
    (result, faults)
}

#[test]
fn bindings_are_fixed_and_checked() {
    let b = binding(&config()).unwrap();
    assert_eq!(b.data_source, DS);
    assert_eq!(b.data_source_name, "Customer Feedback");
    assert_eq!(b.workspace, WS);
    for bad in [
        json!({ "connection": "notion", "dataSource": "" }),
        json!({ "connection": "", "dataSource": DS }),
        json!({ "connection": "notion", "dataSource": "{{ input.db }}" }),
        json!({ "connection": "{{ input.c }}", "dataSource": DS }),
        json!({ "connection": "notion", "dataSource": DS, "workspace": "{{ x }}" }),
        json!({ "connection": "notion", "dataSource": "../pages/x" }),
        json!({ "connection": "notion", "dataSource": format!("{DS}?x=1") }),
        json!({ "connection": "notion", "dataSource": DS, "hours": 0 }),
        json!({ "connection": "notion", "dataSource": DS, "hours": 100000 }),
    ] {
        assert!(binding(&bad).is_err(), "{bad}");
    }
    assert!(valid_id("2f1e9c4a0b7d4c1e9a553d2b8e6f7a10"));
}

#[test]
fn properties_flatten_to_plain_values() {
    let props = json!({
        "Name": { "type": "title", "title": [] },
        "Notes": { "type": "rich_text", "rich_text": [
            { "plain_text": "Checkout " }, { "plain_text": "fails" }
        ] },
        "Area": { "type": "select", "select": { "name": "Billing" } },
        "Unset": { "type": "select", "select": null },
        "Tags": { "type": "multi_select", "multi_select": [{ "name": "bug" }, { "name": "ios" }] },
        "Status": { "type": "status", "status": { "name": "Urgent" } },
        "Due": { "type": "date", "date": { "start": "2026-12-08", "end": null } },
        "Window": { "type": "date", "date": { "start": "2026-12-08", "end": "2026-12-10" } },
        "Owner": { "type": "people", "people": [{ "id": "u1", "name": "Ada" }, { "id": "u2" }] },
        "Done": { "type": "checkbox", "checkbox": true },
        "Votes": { "type": "number", "number": 12 },
        "Link": { "type": "url", "url": "https://example.com/t/1" },
        "Formula": { "type": "formula", "formula": { "type": "string", "string": "x" } },
    });
    let (title, out) = flatten(&props);
    // An empty title is still a row, with an empty title.
    assert_eq!(title, "");
    assert_eq!(out["Name"], json!(""));
    assert_eq!(out["Notes"], json!("Checkout fails"));
    assert_eq!(out["Area"], json!("Billing"));
    assert_eq!(out["Unset"], Value::Null);
    assert_eq!(out["Tags"], json!(["bug", "ios"]));
    assert_eq!(out["Status"], json!("Urgent"));
    assert_eq!(out["Due"], json!("2026-12-08"));
    assert_eq!(out["Window"], json!("2026-12-08 → 2026-12-10"));
    assert_eq!(out["Owner"], json!(["Ada", "u2"]));
    assert_eq!(out["Done"], json!(true));
    assert_eq!(out["Votes"], json!(12));
    assert_eq!(out["Link"], json!("https://example.com/t/1"));
    // Types not read yet are left out.
    assert!(!out.contains_key("Formula"));

    let md = markdown(
        "Customer Feedback",
        168,
        "2026-11-28T00:00:00Z",
        &[row(
            &json!({ "id": "p", "url": "https://www.notion.so/p", "last_edited_time": "2026-12-04T09:30:00Z", "properties": props }),
        )],
        true,
        None,
    );
    assert!(md.contains("**1 entry** in **Customer Feedback**"), "{md}");
    assert!(md.contains("[(untitled)](https://www.notion.so/p)"), "{md}");
}

#[test]
fn stored_values_parse() {
    let t = token();
    assert_eq!(Token::parse(&t.to_value()), Some(t.clone()));
    assert_eq!(
        account_of(&t.to_value()).as_deref(),
        Some("Acme · MiniCoder")
    );
    assert_eq!(Token::parse("ntn_bare").unwrap().token, "ntn_bare");
    assert_eq!(Token::parse("{\"token\":\"\"}"), None);
    assert_eq!(Token::parse(""), None);
}

#[tokio::test]
async fn reads_every_page_of_one_data_source_latest_first() {
    let (api, seen) = fake(Arc::new(|line: &str, body: &str| {
        assert!(line.starts_with(&format!("POST /v1/data_sources/{DS}/query ")), "{line}");
        let b: Value = serde_json::from_str(body).unwrap();
        match b["start_cursor"].as_str() {
            None => (
                200,
                json!({ "object": "list", "results": [page("p1", "Checkout fails", "Urgent"), page("p2", "", "New")],
                        "has_more": true, "next_cursor": "cur-2" })
                .to_string(),
            ),
            Some("cur-2") => {
                let mut stray = page("p9", "Other source", "New");
                stray["parent"]["data_source_id"] = json!(OTHER_DS);
                (
                    200,
                    json!({ "object": "list", "results": [page("p3", "Dark mode", "New"), stray],
                            "has_more": false, "next_cursor": null })
                    .to_string(),
                )
            }
            Some(c) => panic!("unexpected cursor {c}"),
        }
    }))
    .await;
    let (result, faults) = run(&api, secrets()).await;
    let o = result.unwrap()["out"].clone();
    assert!(faults.is_empty());
    assert_eq!(o["complete"], true);
    assert_eq!(o["pages"], 2);
    assert_eq!(o["count"], 3);
    let titles: Vec<_> = o["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["title"].clone())
        .collect();
    assert_eq!(
        titles,
        vec![json!("Checkout fails"), json!(""), json!("Dark mode")]
    );
    assert_eq!(o["rows"][0]["url"], "https://www.notion.so/p1");
    assert_eq!(o["rows"][0]["properties"]["Status"], "Urgent");
    assert_eq!(o["rows"][0]["lastEdited"], "2026-12-04T09:30:00.000Z");
    assert_eq!(o["workspace"], "Acme");
    let md = o["markdown"].as_str().unwrap();
    assert!(
        md.contains("**3 entries** in **Customer Feedback**"),
        "{md}"
    );
    assert!(md.contains("(untitled)"), "{md}");

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for (head, body) in seen.iter() {
        let head = head.to_ascii_lowercase();
        assert!(head.contains("notion-version: 2025-09-03"), "{head}");
        assert!(
            head.contains(&format!("authorization: bearer {TOKEN}")),
            "{head}"
        );
        let b: Value = serde_json::from_str(body).unwrap();
        assert_eq!(
            b["sorts"][0],
            json!({ "timestamp": "last_edited_time", "direction": "descending" })
        );
        assert_eq!(b["filter"]["timestamp"], "last_edited_time");
        assert!(b["filter"]["last_edited_time"]["on_or_after"].is_string());
    }
}

#[tokio::test]
async fn an_empty_result_is_not_a_failure() {
    let (api, _) = fake(Arc::new(|_: &str, _: &str| {
        (
            200,
            json!({ "object": "list", "results": [], "has_more": false, "next_cursor": null })
                .to_string(),
        )
    }))
    .await;
    let (result, faults) = run(&api, secrets()).await;
    let o = result.unwrap()["out"].clone();
    assert!(faults.is_empty());
    assert_eq!(o["complete"], true);
    assert_eq!(o["count"], 0);
    assert!(
        o["markdown"]
            .as_str()
            .unwrap()
            .starts_with("**No entries** in **Customer Feedback**")
    );
}

#[tokio::test]
async fn a_failed_first_page_fails_the_step_and_a_later_one_keeps_what_came_before() {
    let (api, _) = fake(Arc::new(|_: &str, _: &str| {
        (
            500,
            json!({ "object": "error", "code": "internal_server_error", "message": "boom" })
                .to_string(),
        )
    }))
    .await;
    let (result, faults) = run(&api, secrets()).await;
    let err = result.unwrap_err();
    assert!(err.0.contains("Couldn't read Customer Feedback"), "{err}");
    assert!(err.0.contains("boom"), "{err}");
    assert!(faults.is_empty());

    let (api, _) = fake(Arc::new(|_: &str, body: &str| {
        if body.contains("start_cursor") {
            (502, "bad gateway".into())
        } else {
            (200, json!({ "results": [page("p1", "A", "New")], "has_more": true, "next_cursor": "c2" }).to_string())
        }
    }))
    .await;
    let o = run(&api, secrets()).await.0.unwrap()["out"].clone();
    assert_eq!(o["complete"], false);
    assert_eq!(o["count"], 1);
    assert!(o["error"].as_str().unwrap().starts_with("Page 2 failed"));
    assert!(
        o["markdown"]
            .as_str()
            .unwrap()
            .starts_with("> **Incomplete read.**")
    );
}

#[tokio::test]
async fn a_refused_token_or_unshared_database_asks_to_reauthorize() {
    for (status, code) in [(401, "unauthorized"), (404, "object_not_found")] {
        let (api, _) = fake(Arc::new(move |_: &str, _: &str| {
            (
                status,
                json!({ "object": "error", "status": status, "code": code, "message": "nope" })
                    .to_string(),
            )
        }))
        .await;
        let (result, faults) = run(&api, secrets()).await;
        let err = result.unwrap_err();
        assert!(
            err.0.contains("Notion refused connection `notion`"),
            "{err}"
        );
        assert!(err.0.contains(&status.to_string()), "{err}");
        assert_eq!(faults, vec![flow_core::Fault::reauthorize("c-notion")]);
        // The token never shows in what the step reports.
        assert!(!err.0.contains(TOKEN));
    }
    // No token saved: reauthorize too, without reaching Notion.
    let (result, faults) = run(
        "http://127.0.0.1:9/v1",
        secrets_with(connection(ConnectionKind::Notion, &["127.0.0.1"]), None),
    )
    .await;
    assert!(result.unwrap_err().0.contains("no Notion token saved"));
    assert_eq!(faults, vec![flow_core::Fault::reauthorize("c-notion")]);
}

#[tokio::test]
async fn rate_limits_wait_for_retry_after_five_times_a_run() {
    let calls = Arc::new(Mutex::new(0));
    let c = calls.clone();
    let (api, _) = fake(Arc::new(move |_: &str, _: &str| {
        let mut n = c.lock().unwrap();
        *n += 1;
        if *n <= 2 {
            (
                429,
                json!({ "code": "rate_limited", "message": "slow down" }).to_string(),
            )
        } else {
            (
                200,
                json!({ "results": [page("p1", "A", "New")], "has_more": false }).to_string(),
            )
        }
    }))
    .await;
    let o = run(&api, secrets()).await.0.unwrap()["out"].clone();
    assert_eq!(*calls.lock().unwrap(), 3);
    assert_eq!(o["retries"], 2);
    assert_eq!(o["count"], 1);

    // Always throttled: five waits, then the step fails.
    let calls = Arc::new(Mutex::new(0));
    let c = calls.clone();
    let (api, _) = fake(Arc::new(move |_: &str, _: &str| {
        *c.lock().unwrap() += 1;
        (
            429,
            json!({ "code": "rate_limited", "message": "slow down" }).to_string(),
        )
    }))
    .await;
    let (result, faults) = run(&api, secrets()).await;
    let err = result.unwrap_err();
    assert!(err.0.contains("429"), "{err}");
    assert!(faults.is_empty());
    assert_eq!(*calls.lock().unwrap(), 1 + MAX_RETRIES as usize);
}

#[tokio::test]
async fn the_token_goes_only_to_notion_through_notion_steps() {
    // Not a Notion connection.
    let (result, faults) = run(
        "http://127.0.0.1:9/v1",
        secrets_with(
            connection(ConnectionKind::Bearer, &["127.0.0.1"]),
            Some(TOKEN),
        ),
    )
    .await;
    assert!(result.unwrap_err().0.contains("isn't a Notion connection"));
    assert!(faults.is_empty());
    // A Notion connection pointed at a host it may not go to.
    let (result, _) = run(
        "http://127.0.0.1:9/v1",
        secrets_with(
            connection(ConnectionKind::Notion, &["api.notion.com"]),
            Some(&token().to_value()),
        ),
    )
    .await;
    assert!(
        result
            .unwrap_err()
            .0
            .contains("may only be sent to api.notion.com")
    );

    // HTTP nodes, templates, MCP servers and plugins resolve connections
    // through `Secrets::resolve` and `SecretTemplates`, which refuse it.
    let s = secrets();
    let err = s.resolve("notion", &Redactor::default()).err().unwrap();
    assert!(err.0.contains("only Notion steps can use it"), "{err}");
    let t = crate::secrets::SecretTemplates::new(s.clone(), Redactor::default());
    let err = t
        .render("Bearer {{ secrets.notion }}", &json!({}))
        .unwrap_err();
    assert!(err.0.contains("only Notion steps can use it"), "{err}");
    let http = crate::nodes::Http::new(s);
    let (ctx, _) = ctx();
    let err = http
        .execute(
            Ports::new(),
            &json!({ "method": "GET", "url": "http://127.0.0.1:9/v1/users/me", "auth": "notion" }),
            &ctx,
        )
        .await
        .unwrap_err();
    assert!(err.0.contains("only Notion steps can use it"), "{err}");
}

#[tokio::test]
async fn a_token_moved_to_another_workspace_is_refused() {
    let mut other = token();
    other.workspace_id = "ws-other".into();
    other.workspace_name = "Other".into();
    let (result, faults) = run(
        "http://127.0.0.1:9/v1",
        secrets_with(
            connection(ConnectionKind::Notion, &["127.0.0.1"]),
            Some(&other.to_value()),
        ),
    )
    .await;
    let err = result.unwrap_err();
    assert!(err.0.contains("now for workspace Other"), "{err}");
    assert!(faults.is_empty());
}

#[tokio::test]
async fn the_picker_lists_data_sources_and_the_check_names_the_workspace() {
    let (api, seen) = fake(Arc::new(|line: &str, body: &str| {
        if line.starts_with("GET /v1/users/me ") {
            return (
                200,
                json!({ "object": "user", "id": "bot-1", "type": "bot", "name": "MiniCoder",
                        "bot": { "workspace_name": "Acme", "workspace_id": WS, "owner": { "type": "workspace" } } })
                .to_string(),
            );
        }
        assert!(line.starts_with("POST /v1/search "), "{line}");
        let b: Value = serde_json::from_str(body).unwrap();
        assert_eq!(b["filter"], json!({ "property": "object", "value": "data_source" }));
        (
            200,
            json!({ "results": [
                { "object": "data_source", "id": DS, "title": [{ "plain_text": "Customer Feedback" }],
                  "database_parent": { "title": [{ "plain_text": "Feedback" }] } },
                { "object": "data_source", "id": OTHER_DS, "title": [] },
                { "object": "page", "id": "1f1e9c4a-0b7d-4c1e-9a55-3d2b8e6f7a10" },
            ], "has_more": false })
            .to_string(),
        )
    }))
    .await;
    let t = check_token(&api, &format!(" {TOKEN} ")).await.unwrap();
    assert_eq!(t.token, TOKEN);
    assert_eq!(t.workspace_name, "Acme");
    assert_eq!(t.workspace_id, WS);
    assert_eq!(t.bot_name, "MiniCoder");
    let list = data_sources(&api, &secrets(), "notion").await.unwrap();
    assert_eq!(list.workspace, WS);
    let names: Vec<_> = list.data_sources.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, vec!["Customer Feedback", "Untitled"]);
    assert!(
        seen.lock().unwrap()[0]
            .0
            .to_ascii_lowercase()
            .contains("notion-version: 2025-09-03")
    );

    let (api, _) = fake(Arc::new(|_: &str, _: &str| {
        (
            401,
            json!({ "code": "unauthorized", "message": "API token is invalid." }).to_string(),
        )
    }))
    .await;
    let err = check_token(&api, TOKEN).await.unwrap_err();
    assert!(err.contains("Notion refused this token"), "{err}");
    assert!(matches!(
        data_sources(&api, &secrets(), "notion").await,
        Err(NotionError::Reauthorize { .. })
    ));
}

#[tokio::test]
async fn requests_keep_to_three_a_second_per_integration() {
    let (api, seen) = fake(Arc::new(|_, _| (200, json!({ "type": "bot" }).to_string()))).await;
    let c = connection(ConnectionKind::Notion, &["127.0.0.1"]);
    let token = "ntn_pacing_only_token";
    let one = Client::new(&c, token, &api, CancellationToken::new()).unwrap();
    let other = Client::new(&c, token, &api, CancellationToken::new()).unwrap();
    let started = std::time::Instant::now();
    // Seven requests from two runs with the same token: three go at once,
    // then three a second.
    for i in 0..7 {
        let client = if i % 2 == 0 { &one } else { &other };
        client.me().await.unwrap();
    }
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(1900), "{took:?}");
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert_eq!(seen.lock().unwrap().len(), 7);
}
