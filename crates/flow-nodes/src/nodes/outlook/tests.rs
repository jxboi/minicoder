use std::sync::{Arc, Mutex};

use flow_core::{Connection, ConnectionKind};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::oauth::{Grant, Microsoft};

type Handler = Arc<dyn Fn(&str, &str) -> (u16, String) + Send + Sync>;

/// A local stand-in for Microsoft sign-in and Graph: answers each request
/// with `handler(request line, body)` and records the request lines.
async fn fake(handler: Handler) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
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
                log.lock().unwrap().push(head.to_string());
                let line = head.lines().next().unwrap_or_default();
                let (status, body) = handler(line, body);
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (base, seen)
}

fn secrets(grant: &Grant) -> (Secrets, Arc<flow_ai::MemoryKeys>) {
    let keys = Arc::new(flow_ai::MemoryKeys::default().with_secret("c-ms", &grant.to_value()));
    (
        Secrets::new(
            Arc::new(vec![Connection {
                id: "c-ms".into(),
                name: "outlook".into(),
                kind: ConnectionKind::Microsoft,
                header: None,
                host_allowlist: vec!["127.0.0.1".into()],
            }]),
            keys.clone(),
        ),
        keys,
    )
}

fn grant(expires_in: i64) -> Grant {
    Grant {
        client_id: "client-1".into(),
        refresh_token: "rt-1".into(),
        access_token: "at-1".into(),
        expires_at: chrono::Utc::now().timestamp() + expires_in,
        account: "sam@contoso.com".into(),
        scope: "offline_access User.Read Mail.ReadBasic".into(),
    }
}

fn msg(id: &str, conversation: &str, subject: &str, from: &str, at: &str) -> Value {
    json!({
        "id": id,
        "conversationId": conversation,
        "subject": subject,
        "from": { "emailAddress": { "name": from, "address": format!("{}@acme.test", from.to_lowercase()) } },
        "receivedDateTime": at,
        "isRead": false,
        "webLink": format!("https://outlook.office365.com/owa/?ItemID={id}"),
    })
}

fn config() -> Value {
    json!({
        "connection": "outlook",
        "account": "sam@contoso.com",
        "folder": "AAMkSupport=",
        "folderName": "Customer Support",
        "hours": 24,
    })
}

#[test]
fn bindings_are_fixed_and_checked() {
    let b = binding(&config()).unwrap();
    assert_eq!(b.folder, "AAMkSupport=");
    assert_eq!(b.folder_name, "Customer Support");
    for bad in [
        json!({ "connection": "outlook", "folder": "" }),
        json!({ "connection": "", "folder": "inbox" }),
        json!({ "connection": "outlook", "folder": "{{ input.folder }}" }),
        json!({ "connection": "outlook", "folder": "inbox/../x" }),
        json!({ "connection": "outlook", "folder": "inbox?x=1" }),
        json!({ "connection": "outlook", "folder": "inbox", "hours": 0 }),
        json!({ "connection": "outlook", "folder": "inbox", "hours": 100000 }),
    ] {
        assert!(binding(&bad).is_err(), "{bad}");
    }
}

#[test]
fn groups_by_conversation_latest_first() {
    let messages: Vec<Value> = [
        msg(
            "m1",
            "c-acme",
            "Export fix before Friday?",
            "Acme",
            "2026-12-04T07:40:00Z",
        ),
        msg("m2", "c-beta", "Invoice", "Beta", "2026-12-04T06:00:00Z"),
        msg(
            "m3",
            "c-acme",
            "Re: Export fix",
            "Acme",
            "2026-12-03T20:00:00Z",
        ),
    ]
    .iter()
    .map(message)
    .collect();
    let rows = conversations(&messages);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], "c-acme");
    assert_eq!(rows[0]["count"], 2);
    assert_eq!(rows[0]["subject"], "Export fix before Friday?");
    assert_eq!(rows[0]["messages"], json!(["m1", "m3"]));
    assert_eq!(rows[1]["id"], "c-beta");
    let text = markdown(
        "Customer Support",
        24,
        "2026-12-03T08:00:00Z",
        &rows,
        true,
        None,
    );
    assert!(
        text.starts_with("**2 conversations** in **Customer Support** · last 1 day"),
        "{text}"
    );
    assert!(text.contains("- **Acme**: [Export fix before Friday?](https://outlook.office365.com/owa/?ItemID=m1) · 2 messages"), "{text}");
}

#[test]
fn mail_text_cannot_add_links_or_markup() {
    let m = message(&json!({
        "id": "m1", "conversationId": "c", "subject": "Click [here](https://evil.test) **now**",
        "from": { "emailAddress": { "name": "[Bank](https://evil.test)", "address": "x@y" } },
        "receivedDateTime": "2026-12-04T07:40:00Z",
        "webLink": "javascript:alert(1)",
    }));
    assert_eq!(m["link"], Value::Null);
    let text = markdown(
        "Inbox",
        24,
        "2026-12-03T08:00:00Z",
        &conversations(&[m]),
        true,
        None,
    );
    assert!(!text.contains("](https://evil"), "{text}");
    assert!(!text.contains("[here]"), "{text}");
}

#[test]
fn an_empty_folder_says_so() {
    let text = markdown(
        "Customer Support",
        48,
        "2026-12-03T08:00:00Z",
        &[],
        true,
        None,
    );
    assert!(
        text.starts_with("**No messages** in **Customer Support** in the last 2 days"),
        "{text}"
    );
}

#[tokio::test]
async fn reads_one_folder_following_its_pages() {
    let base = Arc::new(Mutex::new(String::new()));
    let b = base.clone();
    let (api, seen) = fake(Arc::new(move |line: &str, _: &str| {
        let base = b.lock().unwrap().clone();
        if line.contains("skip=50") {
            (200, json!({ "value": [msg("m3", "c-acme", "Re: Export fix", "Acme", "2026-12-04T05:00:00Z")] }).to_string())
        } else if line.starts_with("GET /v1.0/me/mailFolders/AAMkSupport=/messages?") {
            (200, json!({
                "value": [
                    msg("m1", "c-acme", "Export fix before Friday?", "Acme", "2026-12-04T07:40:00Z"),
                    msg("m2", "c-beta", "Invoice", "Beta", "2026-12-04T06:00:00Z"),
                ],
                "@odata.nextLink": format!("{base}/v1.0/me/mailFolders/AAMkSupport=/messages?$skip=50"),
            }).to_string())
        } else {
            (404, "{}".into())
        }
    }))
    .await;
    *base.lock().unwrap() = api.clone();
    let ms = Microsoft {
        login: format!("{api}/common"),
        graph: format!("{api}/v1.0"),
    };
    let (secrets, _) = secrets(&grant(3600));
    let ctx = NodeContext::detached(json!({}));
    let ports = OutlookMail::new(secrets, ms)
        .execute(out("in", json!({ "folder": "AAMkOther" })), &config(), &ctx)
        .await
        .unwrap();
    let got = &ports["out"];
    assert_eq!(got["complete"], true);
    assert_eq!(got["pages"], 2);
    assert_eq!(got["count"], 3);
    assert_eq!(got["conversations"].as_array().unwrap().len(), 2);
    assert_eq!(got["conversations"][0]["count"], 2);
    assert_eq!(got["account"], "sam@contoso.com");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    let first = &seen[0];
    assert!(
        first.contains(
            "$select=id%2Csubject%2Cfrom%2CreceivedDateTime%2CconversationId%2CwebLink%2CisRead"
        ),
        "{first}"
    );
    assert!(
        first.contains("$filter=receivedDateTime%20ge%20"),
        "{first}"
    );
    let lower = first.to_ascii_lowercase();
    assert!(lower.contains("authorization: bearer at-1"), "{first}");
    assert!(lower.contains("prefer: idtype=\"immutableid\""), "{first}");
    // Nothing a run receives picks the folder.
    assert!(seen.iter().all(|r| !r.contains("AAMkOther")));
}

#[tokio::test]
async fn a_next_link_elsewhere_stops_the_read() {
    let (api, seen) = fake(Arc::new(|_: &str, _: &str| {
        (200, json!({
            "value": [msg("m1", "c", "Hi", "Acme", "2026-12-04T07:40:00Z")],
            "@odata.nextLink": "https://evil.test/v1.0/me/mailFolders/AAMkSupport=/messages?$skip=50",
        }).to_string())
    }))
    .await;
    let ms = Microsoft {
        login: format!("{api}/common"),
        graph: format!("{api}/v1.0"),
    };
    let (secrets, _) = secrets(&grant(3600));
    let ports = OutlookMail::new(secrets, ms)
        .execute(Ports::new(), &config(), &NodeContext::detached(json!({})))
        .await
        .unwrap();
    assert_eq!(ports["out"]["complete"], false);
    assert_eq!(ports["out"]["count"], 1);
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn refreshes_a_spent_token_and_saves_the_new_grant() {
    let (api, seen) = fake(Arc::new(|line: &str, body: &str| {
        if line.starts_with("POST /common/oauth2/v2.0/token") {
            assert!(body.contains("grant_type=refresh_token"), "{body}");
            assert!(body.contains("refresh_token=rt-1"), "{body}");
            assert!(body.contains("client_id=client-1"), "{body}");
            (200, json!({ "access_token": "at-2", "refresh_token": "rt-2", "expires_in": 3600, "scope": "Mail.ReadBasic User.Read" }).to_string())
        } else {
            (200, json!({ "value": [] }).to_string())
        }
    }))
    .await;
    let ms = Microsoft {
        login: format!("{api}/common"),
        graph: format!("{api}/v1.0"),
    };
    let (secrets, keys) = secrets(&grant(10));
    let ctx = NodeContext::detached(json!({}));
    let ports = OutlookMail::new(secrets, ms)
        .execute(Ports::new(), &config(), &ctx)
        .await
        .unwrap();
    assert_eq!(ports["out"]["count"], 0);
    assert!(
        ports["out"]["markdown"]
            .as_str()
            .unwrap()
            .starts_with("**No messages**")
    );
    use flow_ai::SecretStore;
    let saved = Grant::parse(&keys.get_secret("c-ms").unwrap().unwrap()).unwrap();
    assert_eq!(saved.refresh_token, "rt-2");
    assert_eq!(saved.access_token, "at-2");
    assert_eq!(saved.account, "sam@contoso.com");
    assert!(
        seen.lock().unwrap()[1]
            .to_ascii_lowercase()
            .contains("authorization: bearer at-2")
    );
    // Nothing the run reports carries a token.
    assert!(!ctx.redactor.mask("rt-2 at-2").contains("at-2"));
}

#[tokio::test]
async fn a_revoked_sign_in_fails_with_a_reauthorize_fault() {
    let (api, _) = fake(Arc::new(|_: &str, _: &str| {
        (400, json!({ "error": "invalid_grant", "error_description": "AADSTS70008: The refresh token has been revoked.\r\nTrace ID: x" }).to_string())
    }))
    .await;
    let ms = Microsoft {
        login: format!("{api}/common"),
        graph: format!("{api}/v1.0"),
    };
    let (secrets, _) = secrets(&grant(-10));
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
    let err = OutlookMail::new(secrets, ms)
        .execute(Ports::new(), &config(), &ctx)
        .await
        .unwrap_err();
    assert!(
        err.0
            .contains("Microsoft refused connection `outlook`'s sign-in"),
        "{err}"
    );
    assert!(err.0.contains("AADSTS70008"), "{err}");
    assert_eq!(
        *faults.lock().unwrap(),
        vec![flow_core::Fault::reauthorize("c-ms")]
    );
}

#[tokio::test]
async fn a_failed_first_page_fails_the_step() {
    let (api, _) = fake(Arc::new(|_: &str, _: &str| {
        (404, json!({ "error": { "code": "ErrorItemNotFound", "message": "The specified object was not found in the store." } }).to_string())
    }))
    .await;
    let ms = Microsoft {
        login: format!("{api}/common"),
        graph: format!("{api}/v1.0"),
    };
    let (secrets, _) = secrets(&grant(3600));
    let err = OutlookMail::new(secrets, ms)
        .execute(Ports::new(), &config(), &NodeContext::detached(json!({})))
        .await
        .unwrap_err();
    assert!(
        err.0
            .starts_with("Couldn't read Customer Support: Page 1 failed: Outlook answered 404"),
        "{err}"
    );
}

#[tokio::test]
async fn another_account_is_refused() {
    let (secrets, _) = secrets(&Grant {
        account: "other@contoso.com".into(),
        ..grant(3600)
    });
    let ms = Microsoft {
        login: "http://127.0.0.1:9/common".into(),
        graph: "http://127.0.0.1:9/v1.0".into(),
    };
    let err = OutlookMail::new(secrets, ms)
        .execute(Ports::new(), &config(), &NodeContext::detached(json!({})))
        .await
        .unwrap_err();
    assert!(
        err.0.contains("now signed in as other@contoso.com"),
        "{err}"
    );
}

#[test]
fn sign_in_connections_never_resolve_as_secrets() {
    let (secrets, _) = secrets(&grant(3600));
    let err = secrets
        .resolve("outlook", &crate::Redactor::default())
        .err()
        .unwrap();
    assert!(err.0.contains("only Outlook steps can use it"), "{err}");
}
