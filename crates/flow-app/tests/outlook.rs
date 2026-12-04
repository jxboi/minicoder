//! Phase 1 of docs/EMAIL-CONNECTOR-PLAN.md, end to end against a stand-in
//! Microsoft: **Connect Outlook** signs in with PKCE through a loopback
//! redirect, the folder picker lists the mailbox, a **Morning mail**
//! routine bound to one folder is published, and the runner reads that
//! folder with the editor closed, renewing the sign-in as it goes. Only
//! the selected folder shows; two messages in one conversation are one row;
//! each row links to its message. Revoking access makes the next run fail
//! with a connection failure in History and Inbox.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use common::*;
use flow_app::AppServices;
use flow_app::routines::{self, Runner, RunnerOptions};
use flow_core::run::RunStatus;
use flow_core::{ConnectionKind, Workflow};
use flow_nodes::oauth::Microsoft;
use flow_store::routines::QueueState;
use flow_trigger::testing::PausedClock;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const ROUTINE: &str = "morning-mail";
const ACCOUNT: &str = "sam@contoso.com";
const INBOX: &str = "AAMkInbox";
const SUPPORT: &str = "AAMkSupport";
const BILLING: &str = "AAMkBilling";

#[derive(Default)]
struct State {
    codes: BTreeMap<String, String>,
    /// Refresh token → still good.
    refresh: BTreeMap<String, bool>,
    access: BTreeSet<String>,
    issued: usize,
    refreshes: usize,
    graph_paths: Vec<String>,
}

/// A stand-in for Microsoft sign-in and Graph.
#[derive(Clone)]
struct FakeMicrosoft {
    base: String,
    state: Arc<Mutex<State>>,
}

fn message(id: &str, conversation: &str, subject: &str, from: &str, minutes_ago: i64) -> Value {
    json!({
        "id": id,
        "conversationId": conversation,
        "subject": subject,
        "from": { "emailAddress": { "name": from, "address": format!("{}@acme.test", from.to_lowercase()) } },
        "receivedDateTime": (Utc::now() - chrono::Duration::minutes(minutes_ago)).format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "isRead": false,
        "webLink": format!("https://outlook.office365.com/owa/?ItemID={id}&exvsurl=1"),
    })
}

fn folder_messages(folder: &str) -> Vec<Value> {
    match folder {
        SUPPORT => vec![
            message(
                "m-acme-2",
                "conv-acme",
                "Re: Will the export fix ship before Friday?",
                "Acme",
                30,
            ),
            message(
                "m-globex",
                "conv-globex",
                "Login loop on Safari",
                "Globex",
                90,
            ),
            message(
                "m-acme-1",
                "conv-acme",
                "Will the export fix ship before Friday?",
                "Acme",
                300,
            ),
        ],
        BILLING => vec![message(
            "m-bill",
            "conv-bill",
            "Invoice 4411",
            "Initech",
            60,
        )],
        _ => vec![],
    }
}

fn reply(status: &str, body: &str, extra: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn params(text: &str) -> BTreeMap<String, String> {
    url::Url::parse(&format!("http://x/?{text}"))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

impl FakeMicrosoft {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = FakeMicrosoft {
            base: format!("http://{}", listener.local_addr().unwrap()),
            state: Arc::default(),
        };
        let served = fake.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let served = served.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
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
                    let response = served.answer(&text);
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        fake
    }

    fn microsoft(&self) -> Microsoft {
        Microsoft {
            login: format!("{}/common", self.base),
            graph: format!("{}/v1.0", self.base),
        }
    }

    fn answer(&self, request: &str) -> String {
        let (head, body) = request.split_once("\r\n\r\n").unwrap_or((request, ""));
        let target = head.split(' ').nth(1).unwrap_or("/").to_string();
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let mut st = self.state.lock().unwrap();
        if path == "/common/oauth2/v2.0/authorize" {
            // The user signs in and consents: back to the app with a code.
            let p = params(query);
            assert_eq!(p["code_challenge_method"], "S256");
            assert!(p["scope"].contains("Mail.ReadBasic"));
            assert!(p["redirect_uri"].starts_with("http://localhost:"));
            let code = format!("code-{}", st.codes.len());
            st.codes.insert(code.clone(), p["code_challenge"].clone());
            let location = format!("{}?code={code}&state={}", p["redirect_uri"], p["state"]);
            return reply("302 Found", "", &format!("location: {location}\r\n"));
        }
        if path == "/common/oauth2/v2.0/token" {
            let p = params(body);
            let grant = p["grant_type"].as_str();
            let ok = match grant {
                "authorization_code" => {
                    assert!(p["code_verifier"].len() >= 43);
                    st.codes.remove(&p["code"]).is_some()
                }
                "refresh_token" => {
                    st.refreshes += 1;
                    st.refresh
                        .get(&p["refresh_token"])
                        .copied()
                        .unwrap_or(false)
                }
                _ => false,
            };
            if !ok {
                return reply(
                    "400 Bad Request",
                    &json!({ "error": "invalid_grant", "error_description": "AADSTS50173: The provided grant has expired due to it being revoked." }).to_string(),
                    "",
                );
            }
            st.issued += 1;
            let (rt, at) = (format!("rt-{}", st.issued), format!("at-{}", st.issued));
            st.refresh.insert(rt.clone(), true);
            st.access.insert(at.clone());
            return reply(
                "200 OK",
                &json!({ "access_token": at, "refresh_token": rt, "expires_in": 3600, "scope": "Mail.ReadBasic User.Read" }).to_string(),
                "",
            );
        }
        let token = head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("authorization")
                .then(|| v.trim().trim_start_matches("Bearer ").to_string())
        });
        if !token.is_some_and(|t| st.access.contains(&t)) {
            return reply(
                "401 Unauthorized",
                &json!({ "error": { "code": "InvalidAuthenticationToken", "message": "Access token is empty." } }).to_string(),
                "",
            );
        }
        st.graph_paths.push(target.clone());
        let folder = |id: &str, name: &str, children: i64| json!({ "id": id, "displayName": name, "totalItemCount": folder_messages(id).len(), "unreadItemCount": 1, "childFolderCount": children });
        let body = match path {
            "/v1.0/me" => json!({ "mail": ACCOUNT, "userPrincipalName": ACCOUNT }),
            "/v1.0/me/mailFolders" => {
                json!({ "value": [folder(INBOX, "Inbox", 2), folder("AAMkSent", "Sent Items", 0)] })
            }
            p if p == format!("/v1.0/me/mailFolders/{INBOX}/childFolders") => {
                json!({ "value": [folder(SUPPORT, "Customer Support", 0), folder(BILLING, "Billing", 0)] })
            }
            p if p.starts_with("/v1.0/me/mailFolders/") && p.ends_with("/messages") => {
                let id = p.split('/').nth(4).unwrap_or_default();
                json!({ "value": folder_messages(id) })
            }
            _ => return reply("404 Not Found", "{}", ""),
        };
        reply("200 OK", &body.to_string(), "")
    }

    /// The user removes MiniCoder's access in their Microsoft account.
    fn revoke(&self) {
        let mut st = self.state.lock().unwrap();
        st.refresh.values_mut().for_each(|v| *v = false);
        st.access.clear();
    }

    /// Access tokens run out (as they do after an hour).
    fn expire_access(&self) {
        self.state.lock().unwrap().access.clear();
    }
}

fn morning_mail(connection: &str, folder: &str, name: &str) -> Workflow {
    let mut wf = example("outlook-morning-mail.json");
    wf.id = ROUTINE.into();
    for n in &mut wf.nodes {
        match n.id.as_str() {
            "morning" => n.config["cron"] = json!("* * * * *"),
            "mail" => {
                n.config["connection"] = json!(connection);
                n.config["folder"] = json!(folder);
                n.config["folderName"] = json!(name);
                n.config["account"] = json!(ACCOUNT);
            }
            _ => {}
        }
    }
    wf
}

/// One scheduled run, by the runner alone; returns its record's id.
async fn run_once(app: &AppServices, clock: &Arc<PausedClock>) -> String {
    clock.jump(chrono::Duration::minutes(1));
    let runner = Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            clock: clock.clone(),
            ..RunnerOptions::default()
        },
    );
    let before = app.db.with(|s| s.list_runs(ROUTINE)).unwrap().len();
    runner.admit_due().await.unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        runner.dispatch().await.unwrap();
        let q = app.db.with(|s| s.queue(Some(ROUTINE))).unwrap();
        if !q.is_empty() && q.iter().all(|i| i.state == QueueState::Done) {
            let runs = app.db.with(|s| s.list_runs(ROUTINE)).unwrap();
            if runs.len() > before {
                return runs[0].id.clone();
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the routine didn't finish"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// What a browser does with the sign-in URL: follows Microsoft's redirect
/// back to the app's loopback port.
async fn browse(url: &str) -> String {
    reqwest::get(url).await.unwrap().text().await.unwrap()
}

#[test]
fn connect_pick_publish_and_read_one_folder_with_the_editor_closed() {
    let dir = scratch("outlook");
    let path = dir.join("minicoder.db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let ms = rt.block_on(FakeMicrosoft::start());
    // The keychain outlives every process.
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    let clock = Arc::new(PausedClock::new(Utc::now()));

    // The desktop: connect, pick a folder, publish.
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        let err = app.mail.start(None, None).unwrap_err();
        assert!(err.contains("client) ID"), "{err}");
        let sign_in = app.mail.start(Some("client-1".into()), None).unwrap();
        let page = browse(&sign_in.url).await;
        assert!(page.contains("Outlook is connected"), "{page}");
        let list = app.mail.wait(&sign_in.id).await.unwrap();
        assert_eq!(list.len(), 1);
        let c = &list[0];
        assert_eq!(
            (
                c.connection.name.as_str(),
                c.connection.kind,
                c.has_value,
                c.account.as_deref()
            ),
            ("outlook", ConnectionKind::Microsoft, true, Some(ACCOUNT))
        );
        assert_eq!(c.connection.host_allowlist, vec!["127.0.0.1".to_string()]);
        // The client ID is remembered for next time.
        assert_eq!(app.mail.setup().client_id, "client-1");
        // Connecting the same account again renews its connection.
        let again = app.mail.start(None, None).unwrap();
        browse(&again.url).await;
        let list = app.mail.wait(&again.id).await.unwrap();
        assert_eq!(list.len(), 1);

        // The grant never goes to an HTTP node or a template.
        let secrets = flow_app::connections::secrets(&app.db, &app.vault);
        assert!(secrets.resolve("outlook", &Default::default()).is_err());

        let folders = app.mail.folders("outlook").await.unwrap();
        assert_eq!(folders.account, ACCOUNT);
        let paths: Vec<&str> = folders.folders.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "Inbox",
                "Inbox / Billing",
                "Inbox / Customer Support",
                "Sent Items"
            ]
        );
        let support = folders
            .folders
            .iter()
            .find(|f| f.name == "Customer Support")
            .unwrap();
        assert_eq!(support.id, SUPPORT);

        let wf = morning_mail("outlook", SUPPORT, "Customer Support");
        app.db.with(|s| s.import(&wf)).unwrap();
        let published = app.routines.publish(ROUTINE).await.unwrap();
        let bindings = serde_json::to_value(&published).unwrap().to_string();
        assert!(
            bindings.contains(&format!("{ACCOUNT} · Customer Support")),
            "{bindings}"
        );
    });

    // The editor is closed; the access token has run out. The runner
    // renews the sign-in and reads the folder.
    ms.expire_access();
    let first = session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        run_once(&app, &clock).await
    });
    assert_eq!(ms.state.lock().unwrap().refreshes, 1);

    // The desktop reopens: the result is in History.
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        let record = app.db.with(|s| s.load_run(&first)).unwrap();
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        let out = &record.nodes["mail"].outputs.as_ref().unwrap()["out"];
        assert_eq!(out["complete"], true);
        assert_eq!(out["folderName"], "Customer Support");
        let rows = out["conversations"].as_array().unwrap();
        // Only the selected folder; the Acme thread's two messages are one
        // row, latest activity first.
        let subjects: Vec<&str> = rows
            .iter()
            .map(|r| r["subject"].as_str().unwrap())
            .collect();
        assert_eq!(
            subjects,
            [
                "Re: Will the export fix ship before Friday?",
                "Login loop on Safari"
            ]
        );
        assert_eq!(rows[0]["count"], 2);
        assert_eq!(
            rows[0]["link"],
            "https://outlook.office365.com/owa/?ItemID=m-acme-2&exvsurl=1"
        );
        let shown = serde_json::to_string(record.nodes["show"].outputs.as_ref().unwrap()).unwrap();
        assert!(!shown.contains("Invoice 4411"), "{shown}");
        assert!(shown.contains("Login loop on Safari"), "{shown}");
        // Graph was asked for that folder's messages and nothing else.
        let paths = ms.state.lock().unwrap().graph_paths.clone();
        let reads: Vec<&String> = paths.iter().filter(|p| p.contains("/messages")).collect();
        assert_eq!(reads.len(), 1);
        assert!(reads[0].starts_with(&format!("/v1.0/me/mailFolders/{SUPPORT}/messages?")));
    });

    // The user revokes MiniCoder's access. The next run fails with a
    // connection failure that History and Inbox show.
    ms.revoke();
    let failed = session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        run_once(&app, &clock).await
    });
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        let record = app.db.with(|s| s.load_run(&failed)).unwrap();
        assert_eq!(record.status, RunStatus::Failed);
        let error = record.error.clone().unwrap_or_default();
        assert!(error.contains("connect Outlook again"), "{error}");
        assert!(error.contains("AADSTS50173"), "{error}");
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.failures.len(), 1);
        assert_eq!(page.failures[0].reason, "reauthorize");
        assert_eq!(page.failures[0].connection.as_deref(), Some("outlook"));

        // Reconnecting as someone else is refused; as the same account it
        // works, and the next run closes the Inbox item.
        let c = app
            .db
            .with(|s| s.connection_by_name("outlook"))
            .unwrap()
            .unwrap();
        let sign_in = app.mail.start(None, Some(c.id.clone())).unwrap();
        assert!(
            sign_in.url.contains("login_hint=sam%40contoso.com"),
            "{}",
            sign_in.url
        );
        browse(&sign_in.url).await;
        app.mail.wait(&sign_in.id).await.unwrap();
    });
    let recovered = session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        run_once(&app, &clock).await
    });
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            ms.microsoft(),
            keys.clone(),
        );
        let record = app.db.with(|s| s.load_run(&recovered)).unwrap();
        assert_eq!(record.status, RunStatus::Succeeded, "{:?}", record.error);
        let page = app.routines.inbox(None, None).await.unwrap();
        assert_eq!(page.failures.len(), 0);
    });
    drop(rt);
}

#[test]
fn publishing_needs_a_bound_folder_and_an_outlook_connection() {
    let dir = scratch("outlook-publish");
    let path = dir.join("minicoder.db");
    let keys = Arc::new(flow_ai::MemoryKeys::default());
    session(async || {
        let app = services_with_microsoft(
            &path,
            Arc::new(Host::default()),
            Microsoft::default(),
            keys.clone(),
        );
        let mut wf = morning_mail("outlook", "{{ input.folder }}", "Anything");
        app.db.with(|s| s.import(&wf)).unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(err.contains("can't be templates"), "{err}");

        wf.nodes[1].config["folder"] = json!(SUPPORT);
        app.db.with(|s| s.import(&wf)).unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(
            err.contains("there's no connection named `outlook`"),
            "{err}"
        );

        // A token connection can't stand in for a sign-in.
        flow_app::connections::create(
            &app.db,
            &app.vault,
            flow_app::connections::NewConnection {
                name: "outlook".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["graph.microsoft.com".into()],
            },
            "token",
        )
        .unwrap();
        let err = app.routines.publish(ROUTINE).await.unwrap_err();
        assert!(err.contains("isn't an Outlook connection"), "{err}");

        // And Outlook connections only come from signing in.
        let err = flow_app::connections::create(
            &app.db,
            &app.vault,
            flow_app::connections::NewConnection {
                name: "mail".into(),
                kind: ConnectionKind::Microsoft,
                header: None,
                host_allowlist: vec!["graph.microsoft.com".into()],
            },
            "{}",
        )
        .unwrap_err();
        assert!(err.contains("Connect Outlook"), "{err}");
    });
}
