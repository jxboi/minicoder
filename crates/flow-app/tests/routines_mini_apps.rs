//! MINI-APPS-PLAN Phase 5: published mini apps. The runner serves
//! *Gala RSVP* at `/apps/gala-rsvp` with the editor closed: the page comes
//! from the app's current revision, with its Event field as a choice of
//! the open events (a link preselects by ID, or by a unique legacy slug), and passes the
//! same limit, honeypot and access code as a form. A submission adds a
//! record with source `page` and admits a run of every published routine
//! listening to the app, keyed by record so it's queued once. Off, the
//! page answers 503; on the local network listener only `/apps/*` is
//! served.

mod common;

use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use flow_app::AppServices;
use flow_app::events::EventDraft;
use flow_app::mini_apps::{MiniAppDraft, RecordQuery, RecordSource};
use flow_app::routines::{self, RoutineSettings, Runner, RunnerOptions};
use flow_core::Workflow;
use flow_core::run::RunStatus;
use flow_store::mini_apps::StartOutcome;
use flow_store::routines::QueueState;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const WELCOME: &str = "welcome-guest";

fn settings() -> RoutineSettings {
    RoutineSettings {
        published_webhooks: true,
        webhook_port: 0,
        queue_capacity: 8,
        ..RoutineSettings::default()
    }
}

/// *Gala RSVP* and its *Gala Night* event, from
/// `docs/examples/cli/mini-apps/gala-rsvp.json`; answers the app's id.
async fn load_gala(app: &AppServices, patch: impl FnOnce(&mut MiniAppDraft)) -> String {
    let path = repo().join("docs/examples/cli/mini-apps/gala-rsvp.json");
    let file: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let mut event: EventDraft = serde_json::from_value(file["event"].clone()).unwrap();
    event.quota = Some(50);
    let event = app.events.save(event).await.unwrap();
    let mut draft: MiniAppDraft = serde_json::from_value(file["miniApp"].clone()).unwrap();
    draft.settings.event.event_ids = vec![event.id];
    patch(&mut draft);
    app.mini_apps.save(draft).await.unwrap().id
}

/// *Welcome guest*: Mini app submitted → Display.
fn welcome() -> Workflow {
    serde_json::from_value(json!({
        "id": WELCOME,
        "name": "Welcome guest",
        "nodes": [
            { "id": "signed", "kind": "trigger.mini_app", "position": { "x": 0, "y": 0 },
              "config": { "miniApp": "gala-rsvp",
                          "fields": ["patron_name", "email", "contact_number", "event", "guests"] } },
            { "id": "show", "kind": "output.display", "position": { "x": 300, "y": 0 },
              "config": { "title": "Welcome" } }
        ],
        "edges": [
            { "id": "e1", "source": "signed", "sourcePort": "patron_name",
              "target": "show", "targetPort": "in" }
        ]
    }))
    .unwrap()
}

async fn publish(app: &AppServices, wf: &Workflow) {
    app.db.with(|s| s.import(wf)).unwrap();
    routines::publish_with(&app.db, app.runtime.engine(), &wf.id, &settings())
        .await
        .unwrap();
}

fn runner(app: &AppServices, settings: RoutineSettings) -> Runner {
    Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            poll: Duration::from_millis(50),
            settings: Arc::new(move || settings.clone()),
            after_run_timeout: Duration::from_secs(5),
            network_address: || Some(IpAddr::V6(Ipv6Addr::LOCALHOST)),
            ..RunnerOptions::default()
        },
    )
}

fn start(runner: &Runner) -> CancellationToken {
    start_joinable(runner).0
}

/// Like `start`, with the task to await once cancelled: a cancelled runner
/// keeps polling until its loop sees the token.
fn start_joinable(runner: &Runner) -> (CancellationToken, tokio::task::JoinHandle<()>) {
    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let (runner, cancel) = (runner.clone(), cancel.clone());
        async move {
            let _ = runner.run(cancel).await;
        }
    });
    (cancel, task)
}

/// (status, lower-cased head, body)
async fn http_at(ip: IpAddr, port: u16, request: String) -> (u16, String, String) {
    let mut stream = tokio::net::TcpStream::connect((ip, port)).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (
        text[9..12].parse().unwrap(),
        head.to_ascii_lowercase(),
        body.to_string(),
    )
}

const LOCAL: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

async fn get_at(ip: IpAddr, port: u16, path: &str) -> (u16, String, String) {
    http_at(
        ip,
        port,
        format!("GET {path} HTTP/1.1\r\nhost: guest\r\nconnection: close\r\n\r\n"),
    )
    .await
}

async fn post_at(ip: IpAddr, port: u16, path: &str, body: &str) -> (u16, String, String) {
    http_at(
        ip,
        port,
        format!(
            "POST {path} HTTP/1.1\r\nhost: guest\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
    .await
}

async fn get(port: u16, path: &str) -> (u16, String, String) {
    get_at(LOCAL, port, path).await
}

async fn post(port: u16, path: &str, body: &str) -> (u16, String, String) {
    post_at(LOCAL, port, path, body).await
}

fn rsvp(name: &str) -> String {
    format!("patron_name={name}&email=ada%40example.com&event=Gala+Night&guests=1")
}

async fn records(app: &AppServices, id: &str) -> Vec<flow_app::mini_apps::MiniAppRecord> {
    app.mini_apps
        .records(id, RecordQuery::default())
        .await
        .unwrap()
        .records
}

/// The release check, with the editor closed: published, the page is
/// served from the app's current revision and a guest's RSVP becomes a
/// record with source `page` and a run of the published routine; off, the
/// page says it isn't taking answers (503).
#[test]
fn published_mini_apps_take_sign_ups_with_the_editor_closed() {
    let dir = scratch("published-mini-app");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let gala = load_gala(&app, |_| {}).await;
        publish(&app, &welcome()).await;
        let runner = runner(&app, settings());
        let cancel = start(&runner);
        runner.serve_webhooks().await;
        let port = runner.webhook_port().await.unwrap();

        let (code, _, page) = get(port, "/apps/nobody").await;
        assert_eq!(code, 404, "{page}");
        let (code, head, page) = get(port, "/apps/gala-rsvp").await;
        assert_eq!(code, 503, "not published yet: {page}");
        assert!(head.contains("retry-after:"));
        assert!(page.contains("isn't taking answers") && !page.contains("<form"));

        let published = app.routines.publish_app(&gala, true).await.unwrap();
        assert!(published.published);
        let (code, _, page) = get(port, "/apps/gala-rsvp?event=gala-night&patron_name=Ada").await;
        assert_eq!(code, 200, "{page}");
        assert!(page.contains("<h1>Gala RSVP</h1>"), "{page}");
        assert!(
            page.contains("Tell us you&#39;re coming") || page.contains("Tell us you're coming")
        );
        // The Event field is a choice of the open events, labelled with
        // the day; the link's slug picked one.
        let event = app.events.list().await.unwrap().remove(0);
        assert!(
            page.contains(&format!(
                r#"<option value="{}" selected>Gala Night · Tue 12 Jan 2027</option>"#,
                event.id
            )),
            "{page}"
        );
        assert!(
            page.contains(r#"name="patron_name" value="Ada""#),
            "prefilled"
        );
        assert!(page.contains(r#"name="_mc_website""#), "the honeypot");

        let (code, _, page) = post(port, "/apps/gala-rsvp", &rsvp("Ada")).await;
        assert_eq!(code, 200, "{page}");
        assert!(
            page.contains("Thanks! Your confirmation number is GALA-"),
            "{page}"
        );
        assert!(page.contains(r#"href="/apps/gala-rsvp""#), "send another");
        let saved = records(&app, &gala).await;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].source, RecordSource::Page);
        assert!(page.contains(&saved[0].confirmation));

        // Its run, in the routine's History, from the runner's queue.
        let history = until(|| {
            let h = app.db.with(|s| s.list_runs(WELCOME)).unwrap();
            (h.len() == 1 && h[0].status != RunStatus::Running).then_some(h)
        })
        .await;
        let run = app.db.with(|s| s.load_run(&history[0].id)).unwrap();
        assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
        assert_eq!(run.trigger.as_ref().unwrap().kind, "trigger.mini_app");
        assert_eq!(run.input["patron_name"], json!("Ada"));
        assert_eq!(run.input["confirmation"], json!(saved[0].confirmation));

        // A wrong answer comes back with what's wrong, and saves nothing.
        let (code, _, page) = post(port, "/apps/gala-rsvp", "patron_name=Bo&email=nope").await;
        assert_eq!(code, 400, "{page}");
        assert_eq!(records(&app, &gala).await.len(), 1);

        // Off again: 503 before anyone fills it in, and nothing taken.
        app.routines.publish_app(&gala, false).await.unwrap();
        let (code, _, _) = get(port, "/apps/gala-rsvp").await;
        assert_eq!(code, 503);
        let (code, _, page) = post(port, "/apps/gala-rsvp", &rsvp("Cy")).await;
        assert_eq!(code, 503);
        assert!(
            page.contains("weren&#39;t sent") || page.contains("weren't sent"),
            "{page}"
        );
        assert_eq!(records(&app, &gala).await.len(), 1);
        cancel.cancel();
    });
}

/// The page's guards, as a form's: the honeypot thanks a bot and saves
/// nothing, the access code is asked for (and never put in a link), and
/// the per-minute limit answers 429.
#[test]
fn the_page_keeps_the_forms_guards() {
    let dir = scratch("mini-app-guards");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let gala = load_gala(&app, |d| {
            d.settings.access_code = "gala2027".into();
            d.settings.max_per_minute = 3;
        })
        .await;
        app.routines.publish_app(&gala, true).await.unwrap();
        let runner = runner(&app, settings());
        let cancel = start(&runner);
        runner.serve_webhooks().await;
        let port = runner.webhook_port().await.unwrap();

        let (code, _, page) = get(port, "/apps/gala-rsvp?_mc_code=gala2027").await;
        assert_eq!(code, 200);
        assert!(
            page.contains("Access code") && !page.contains("gala2027"),
            "{page}"
        );

        let bot = format!("{}&_mc_code=gala2027&_mc_website=spam.example", rsvp("Bot"));
        let (code, _, page) = post(port, "/apps/gala-rsvp", &bot).await;
        assert_eq!(code, 200, "the bot is thanked: {page}");
        assert!(records(&app, &gala).await.is_empty(), "and nothing saved");

        let (code, _, page) = post(port, "/apps/gala-rsvp", &rsvp("Ada")).await;
        assert_eq!(code, 403, "{page}");
        assert!(page.contains("Enter the access code"));
        let good = format!("{}&_mc_code=gala2027", rsvp("Ada"));
        let (code, _, page) = post(port, "/apps/gala-rsvp", &good).await;
        assert_eq!(code, 200, "{page}");
        assert_eq!(records(&app, &gala).await.len(), 1);

        // Three a minute, counted for every submission (four so far).
        let (code, head, _) = post(port, "/apps/gala-rsvp", &good).await;
        assert_eq!(code, 429);
        assert!(head.contains("retry-after:"));
        assert_eq!(records(&app, &gala).await.len(), 1);
        cancel.cancel();
    });
}

/// **Respond: with the result** shows the one listening routine's run;
/// a record added in the editor (Try it) also admits the routine's run,
/// once, however often its start is retried.
#[test]
fn records_admit_their_runs_once() {
    let dir = scratch("mini-app-runs-once");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let gala = load_gala(&app, |d| d.settings.respond = "with the result".into()).await;
        app.routines.publish_app(&gala, true).await.unwrap();
        let share = app.routines.app_share(&gala).await.unwrap();
        assert!(
            share
                .respond_note
                .as_deref()
                .unwrap()
                .contains("No published routine"),
            "{share:?}"
        );
        publish(&app, &welcome()).await;
        let share = app.routines.app_share(&gala).await.unwrap();
        assert_eq!(share.routines, ["Welcome guest"]);
        assert_eq!(share.respond_note, None, "one listens: it works");
        assert_eq!(share.local_url, "http://127.0.0.1:8788/apps/gala-rsvp");
        assert_eq!(share.network_url, None, "Local network is off");

        let runner = runner(&app, settings());
        let (cancel, running) = start_joinable(&runner);
        runner.serve_webhooks().await;
        let port = runner.webhook_port().await.unwrap();
        let (code, _, page) = post(port, "/apps/gala-rsvp", &rsvp("Ada")).await;
        assert_eq!(code, 200, "{page}");
        assert!(
            page.contains("<h2>Welcome</h2>") && page.contains("Ada"),
            "{page}"
        );

        // Try it, in the editor: the published routine's run is the
        // runner's to admit.
        let tried = app
            .mini_apps
            .submit(
                &gala,
                json!({ "patron_name": "Bo", "email": "bo@example.com", "event": "Gala Night" })
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .await
            .unwrap();
        let starts = until(|| {
            let rows = app.db.with(|s| s.record_starts(&tried.record.id)).unwrap();
            (rows.len() == 1 && rows[0].state == "started").then_some(rows)
        })
        .await;
        let run_id = starts[0].run_id.clone().unwrap();

        // Retried (a runner that stopped before settling it): the same run.
        // Wait for the runner to stop, or it can claim the retried start
        // before the restarted one does.
        cancel.cancel();
        running.await.unwrap();
        let retried = app
            .db
            .with(|s| {
                let pending = flow_store::mini_apps::PendingStart {
                    record_id: tried.record.id.clone(),
                    app_id: gala.clone(),
                    workflow_id: WELCOME.into(),
                    node_id: "signed".into(),
                    kind: Default::default(),
                };
                s.settle_start(&pending, &StartOutcome::Retry)?;
                Ok(pending)
            })
            .unwrap();
        let again = routines_runner_admit(&app).await;
        assert_eq!(again, vec![run_id.clone()], "{retried:?}");
        let queued: Vec<_> = app
            .db
            .with(|s| s.queue(Some(WELCOME)))
            .unwrap()
            .into_iter()
            .filter(|q| q.input["confirmation"] == json!(tried.record.confirmation))
            .collect();
        assert_eq!(queued.len(), 1, "queued once");
        until(|| {
            let q = app.db.with(|s| s.queue(Some(WELCOME))).unwrap();
            q.iter().all(|q| q.state == QueueState::Done).then_some(())
        })
        .await;
    });
}

async fn routines_runner_admit(app: &AppServices) -> Vec<String> {
    let r = runner(app, settings());
    r.recover().await.unwrap();
    r.admit_starts().await.unwrap()
}

/// **Local network**: a second listener on the computer's network address
/// serves `/apps/*` and nothing else; every other route answers 404 there.
#[test]
fn the_network_listener_serves_only_mini_apps() {
    let dir = scratch("mini-app-network");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let gala = load_gala(&app, |_| {}).await;
        app.routines.publish_app(&gala, true).await.unwrap();
        let wf = example("workshop-signup.json");
        publish(&app, &wf).await;
        publish(&app, &example("echo-hook.json")).await;

        let on = RoutineSettings {
            local_network: true,
            ..settings()
        };
        let runner = runner(&app, on);
        let cancel = start(&runner);
        runner.serve_webhooks().await;
        let port = runner.webhook_port().await.unwrap();
        let at = runner
            .network_addr()
            .await
            .expect("listening on the network");
        assert_eq!(at.ip(), IpAddr::V6(Ipv6Addr::LOCALHOST));
        assert_eq!(at.port(), port, "the same port as the runner's");
        let ip = at.ip();

        let (code, _, page) = get_at(ip, port, "/apps/gala-rsvp").await;
        assert_eq!(code, 200, "{page}");
        let (code, _, page) = post_at(ip, port, "/apps/gala-rsvp", &rsvp("Ada")).await;
        assert_eq!(code, 200, "{page}");
        assert_eq!(records(&app, &gala).await[0].source, RecordSource::Page);
        for other in [
            "/hooks/echo",
            "/forms/workshop",
            "/answer/x/y",
            "/wait/x",
            "/",
        ] {
            let (code, _, _) = get_at(ip, port, other).await;
            assert_eq!(code, 404, "{other} isn't served on the network");
        }
        let (code, _, _) = post_at(ip, port, "/hooks/echo", "{}").await;
        assert_eq!(code, 404);
        // This computer still has them all.
        let (code, _, _) = get(port, "/forms/workshop").await;
        assert_eq!(code, 200);
        cancel.cancel();
    });
}

/// Publishing a routine that uses mini app nodes: allowed now, checked
/// against the app (Email the patron's To), and its email binding shown.
#[test]
fn mini_app_routines_publish_with_their_bindings() {
    let dir = scratch("mini-app-publish");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        load_gala(&app, |_| {}).await;
        let patron = example("register-patron.json");
        publish(&app, &patron).await;
        let bound = routines::bindings(&patron);
        assert!(
            bound.iter().any(|b| b.service == "Outlook"
                && b.connection == "outlook"
                && b.resource == "emails gala-rsvp patrons"
                && b.permission == "send"),
            "{bound:?}"
        );

        let mut wrong = patron.clone();
        wrong.id = "wrong-to".into();
        for n in wrong
            .nodes
            .iter_mut()
            .filter(|n| n.kind == "output.mini_app_email")
        {
            n.config["to"] = json!("patron_name");
        }
        app.db.with(|s| s.import(&wrong)).unwrap();
        let err = routines::publish_with(&app.db, app.runtime.engine(), &wrong.id, &settings())
            .await
            .unwrap_err();
        assert!(err.contains("To must be one of"), "{err}");
    });
}

#[test]
fn guest_links_check_the_intended_app_and_event() {
    let dir = scratch("guest-link-status");
    session(async || {
        let app = services(&dir.join("minicoder.db"), Arc::new(Host::default()));
        let gala = load_gala(&app, |draft| {
            draft.settings.event.when_full = flow_store::events::WhenFull::Refuse;
        })
        .await;
        let first = app.events.list().await.unwrap().remove(0);
        let mut other = EventDraft::of(&first);
        other.id = None;
        other.name.push('!');
        let second = app.events.save(other).await.unwrap();
        let current = app.mini_apps.get(&gala).await.unwrap();
        let mut draft = MiniAppDraft {
            id: Some(gala.clone()),
            name: current.name,
            slug: current.slug,
            fields: current.fields,
            settings: current.settings,
        };
        draft.settings.event.event_ids.push(second.id.clone());
        app.mini_apps.save(draft).await.unwrap();
        app.routines.publish_app(&gala, true).await.unwrap();

        let runner = runner(&app, settings());
        let cancel = start(&runner);
        runner.serve_webhooks().await;
        let port = runner.webhook_port().await.unwrap();
        let mut config = settings();
        config.public_url = format!("http://127.0.0.1:{port}");
        app.routines.save_settings(config.clone()).unwrap();
        for event in [&first, &second] {
            let (_, _, page) = get(port, &format!("/apps/gala-rsvp?event={}", event.id)).await;
            assert!(
                page.contains(&format!(r#"value="{}" selected"#, event.id)),
                "{page}"
            );
            assert!(
                app.routines
                    .test_app_link(&gala, Some(event.id.clone()))
                    .await
                    .unwrap()
                    .ok
            );
        }
        let (_, _, old) = get(port, "/apps/gala-rsvp?event=gala-night").await;
        assert!(old.contains("select an available event"), "{old}");
        for event in [&first, &second] {
            assert!(
                !old.contains(&format!(r#"value="{}" selected"#, event.id)),
                "{old}"
            );
        }

        let (_, _, page) = post(
            port,
            "/apps/gala-rsvp",
            &format!(
                "patron_name=Guest&email=guest%40example.test&event={}",
                second.id
            ),
        )
        .await;
        assert!(page.contains("Your confirmation number"), "{page}");
        let trial = app
            .mini_apps
            .submit(
                &gala,
                serde_json::from_value(json!({
                    "patron_name":"Practice", "email":"practice@example.test", "event": first.id,
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(trial.record.source, RecordSource::Practice);
        let saved = records(&app, &gala).await;
        let guest = saved
            .iter()
            .find(|row| row.source == RecordSource::Page)
            .unwrap();
        assert_eq!(guest.event_id.as_deref(), Some(second.id.as_str()));
        let csv = app
            .mini_apps
            .records_csv(&gala, RecordQuery::default())
            .await
            .unwrap();
        assert!(
            csv.contains("confirmed,practice,") && csv.contains("confirmed,page,"),
            "{csv}"
        );

        app.events.set_closed(&second.id, true).await.unwrap();
        let test = app
            .routines
            .test_app_link(&gala, Some(second.id.clone()))
            .await
            .unwrap();
        assert!(
            !test.ok && test.message.contains("preselected event is unavailable"),
            "{test:?}"
        );

        // The only event still open fills to capacity. Refuse mode hides it.
        let mut full = EventDraft::of(&app.events.get(&first.id).await.unwrap());
        full.quota = Some(1);
        app.events.save(full).await.unwrap();
        let (_, _, closed) = get(port, "/apps/gala-rsvp").await;
        assert!(
            closed.contains("No events are available for registration"),
            "{closed}"
        );
        assert!(!closed.contains("<form"), "{closed}");
        let share = app.routines.app_share(&gala).await.unwrap();
        assert!(
            share
                .registration_note
                .unwrap()
                .contains("No events are available")
        );
        let test = app.routines.test_app_link(&gala, None).await.unwrap();
        assert!(
            !test.ok && test.message.contains("registration is unavailable"),
            "{test:?}"
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        config.public_url = format!("http://{}", listener.local_addr().unwrap());
        app.routines.save_settings(config).unwrap();
        let placeholder = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 4096]).await.unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nPlaceholder").await.unwrap();
        });
        let test = app.routines.test_app_link(&gala, None).await.unwrap();
        assert!(
            !test.ok && test.status == Some(200) && test.message.contains("did not serve"),
            "{test:?}"
        );
        placeholder.await.unwrap();
        cancel.cancel();
    });
}
