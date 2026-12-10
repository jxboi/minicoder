//! FORMS-PLAN Phase 4: published Form triggers. Workshop Sign-up
//! (`docs/examples/cli/workshop-signup.json`) is published, and the runner
//! serves its form on its own port with the editor closed: the page comes
//! from the published revision, a submission is queued like a webhook
//! delivery, and a paused routine or a full queue says so on the page.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use flow_app::AppServices;
use flow_app::routines::{self, RoutineSettings, Runner, RunnerOptions};
use flow_core::Workflow;
use flow_core::run::RunStatus;
use flow_store::routines::QueueState;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const SIGNUP: &str = "cli-workshop-signup";

fn settings(capacity: u32) -> RoutineSettings {
    RoutineSettings {
        published_webhooks: true,
        webhook_port: 0,
        queue_capacity: capacity,
        ..RoutineSettings::default()
    }
}

async fn publish(app: &AppServices, wf: &Workflow, settings: &RoutineSettings) {
    app.db.with(|s| s.import(wf)).unwrap();
    routines::publish_with(&app.db, app.runtime.engine(), &wf.id, settings)
        .await
        .unwrap();
}

fn runner(app: &AppServices, settings: RoutineSettings, hold: bool) -> Runner {
    Runner::new(
        app.db.clone(),
        app.runtime.clone(),
        Arc::new(routines::Silent),
        RunnerOptions {
            name: "test".into(),
            hold_dispatch: hold,
            poll: Duration::from_millis(50),
            settings: Arc::new(move || settings.clone()),
            after_run_timeout: Duration::from_secs(2),
            ..RunnerOptions::default()
        },
    )
}

fn start(runner: &Runner) -> CancellationToken {
    let cancel = CancellationToken::new();
    tokio::spawn({
        let (runner, cancel) = (runner.clone(), cancel.clone());
        async move { runner.run(cancel).await }
    });
    cancel
}

/// (status, lower-cased head, body)
async fn http(port: u16, request: String) -> (u16, String, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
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

async fn get(port: u16, path: &str) -> (u16, String, String) {
    http(
        port,
        format!("GET {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n\r\n"),
    )
    .await
}

async fn sign_up(port: u16, name: &str) -> (u16, String, String) {
    let body =
        format!("name={name}&email=ada%40example.com&session=Afternoon+%281%E2%80%934%29&guests=2");
    http(
        port,
        format!(
            "POST /forms/workshop HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
    .await
}

/// The release check: published, served with the editor closed, from the
/// published fields; "with the result" shows the booking when the queue is
/// empty; a busy queue falls back to the thank-you page, a full one gets
/// 429, a paused routine 503.
#[test]
fn published_forms_take_answers_on_the_runners_port() {
    let dir = scratch("published-form");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let wf = example("workshop-signup.json");
        publish(&app, &wf, &settings(2)).await;
        let status = app.routines.status(SIGNUP).await.unwrap();
        assert_eq!(
            status.forms,
            ["http://127.0.0.1:8788/forms/workshop"],
            "Live shows the link"
        );

        // The draft changes but isn't published: the page keeps the
        // published fields.
        let mut draft = wf.clone();
        let form = draft.nodes.iter_mut().find(|n| n.id == "signup").unwrap();
        form.config["title"] = json!("Unpublished title");
        app.db.with(|s| s.save(&draft)).unwrap();

        let runner = runner(&app, settings(2), false);
        let cancel = start(&runner);
        runner.serve_webhooks().await;
        let port = runner.webhook_port().await.unwrap();

        let (code, _, page) = get(port, "/forms/workshop?name=Grace").await;
        assert_eq!(code, 200);
        assert!(
            page.contains("<h1>Workshop sign-up</h1>"),
            "published: {page}"
        );
        assert!(!page.contains("Unpublished title"));
        assert!(page.contains(r#"name="name" value="Grace""#), "prefilled");

        let (code, _, page) = sign_up(port, "Grace").await;
        assert_eq!(code, 200, "{page}");
        assert!(page.contains("<h2>Booking</h2>"), "{page}");
        assert!(
            page.contains("Grace &lt;ada@example.com&gt; booked Afternoon (1–4) for 3 people."),
            "{page}"
        );
        let history = app.routines.history(SIGNUP).await.unwrap();
        assert_eq!(history.len(), 1, "the run is in the routine's History");
        let run = app.db.with(|s| s.load_run(&history[0].run.id)).unwrap();
        assert_eq!(run.status, RunStatus::Succeeded);
        assert_eq!(run.trigger.as_ref().unwrap().kind, "trigger.form");
        assert_eq!(run.input["guests"], json!(2));

        let (code, _, page) = http(
            port,
            "POST /forms/workshop HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: 9\r\nconnection: close\r\n\r\nname=Lone".into(),
        )
        .await;
        assert_eq!(code, 400, "checked like the editor's: {page}");

        // Dispatch held: the first submission waits for its run (the queue
        // was empty) and gets the follow-up; the second doesn't wait (the
        // queue isn't empty); the third finds the queue full.
        runner.hold(true);
        let (code, _, page) = sign_up(port, "Ada").await;
        assert_eq!(code, 200);
        assert!(page.contains("We'll follow up."), "{page}");
        let (code, _, page) = sign_up(port, "Bob").await;
        assert_eq!(code, 200);
        assert!(
            page.contains("You're in!") && !page.contains("follow up"),
            "{page}"
        );
        let (code, head, page) = sign_up(port, "Cy").await;
        assert_eq!(code, 429, "{page}");
        assert!(head.contains("retry-after:") && page.contains("Busy"));
        runner.hold(false);
        until(|| {
            let queue = app.db.with(|s| s.queue(Some(SIGNUP))).unwrap();
            queue
                .iter()
                .all(|q| q.state == QueueState::Done)
                .then_some(())
        })
        .await;

        app.routines.pause(SIGNUP).await.unwrap();
        let (code, head, page) = sign_up(port, "Dee").await;
        assert_eq!(code, 503);
        assert!(
            head.contains("retry-after:") && page.contains("This form is paused"),
            "{page}"
        );
        // The page says so before anyone fills it in.
        let (code, _, page) = get(port, "/forms/workshop").await;
        assert_eq!(code, 503);
        assert!(
            page.contains("This form is paused") && !page.contains("<form"),
            "{page}"
        );
        app.routines.resume(SIGNUP).await.unwrap();
        let (code, _, page) = get(port, "/forms/workshop").await;
        assert_eq!(code, 200);
        assert!(page.contains("<form"), "{page}");
        cancel.cancel();
    });
}

/// Publish checks: a form path must be unique in the draft and among
/// published routines.
#[test]
fn form_paths_are_unique_among_published_routines() {
    let dir = scratch("published-form-paths");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        publish(&app, &example("workshop-signup.json"), &settings(4)).await;

        let mut other = example("workshop-signup.json");
        other.id = "another-signup".into();
        other.name = "Another sign-up".into();
        app.db.with(|s| s.import(&other)).unwrap();
        let err = routines::publish_with(&app.db, app.runtime.engine(), &other.id, &settings(4))
            .await
            .unwrap_err();
        assert!(
            err.contains("/forms/workshop is served by “Workshop sign-up”"),
            "{err}"
        );

        let mut twice = other.clone();
        let mut copy = twice.nodes[0].clone();
        copy.id = "signup-2".into();
        twice.nodes.push(copy);
        app.db.with(|s| s.save(&twice)).unwrap();
        let err = routines::publish_with(&app.db, app.runtime.engine(), &twice.id, &settings(4))
            .await
            .unwrap_err();
        assert!(
            err.contains("another Form trigger here has the same path"),
            "{err}"
        );
    });
}

/// **Test link** (#259): reads the exact published link without submitting,
/// names the form and revision, and says when it's paused or not served.
#[test]
fn test_link_checks_the_published_form_without_submitting() {
    let dir = scratch("form-test-link");
    let path = dir.join("minicoder.db");
    session(async || {
        let app = services(&path, Arc::new(Host::default()));
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let fixed = RoutineSettings {
            webhook_port: port,
            ..settings(2)
        };
        app.routines.save_settings(fixed.clone()).unwrap();
        let wf = example("workshop-signup.json");
        publish(&app, &wf, &fixed).await;
        let url = format!("http://127.0.0.1:{port}/forms/workshop");

        let missing = app.routines.test_form_link(SIGNUP, &url).await.unwrap();
        assert!(!missing.ok && missing.status.is_none(), "{missing:?}");

        let runner = runner(&app, fixed.clone(), false);
        let cancel = start(&runner);
        runner.serve_webhooks().await;
        assert_eq!(runner.webhook_port().await, Some(port));

        let open = app.routines.test_form_link(SIGNUP, &url).await.unwrap();
        assert!(open.ok, "{open:?}");
        assert!(
            open.message.contains("r1") && open.message.contains("Nothing was submitted"),
            "{open:?}"
        );
        assert!(open.message.contains("this computer only"), "{open:?}");
        let queued = app.db.with(|s| s.queue(Some(SIGNUP))).unwrap();
        assert!(queued.is_empty(), "nothing was submitted: {queued:?}");

        app.routines.pause(SIGNUP).await.unwrap();
        let paused = app.routines.test_form_link(SIGNUP, &url).await.unwrap();
        assert!(
            !paused.ok && paused.message.contains("paused"),
            "{paused:?}"
        );
        app.routines.resume(SIGNUP).await.unwrap();

        let wrong = app
            .routines
            .test_form_link(SIGNUP, &format!("http://127.0.0.1:{port}/forms/other"))
            .await;
        assert!(wrong.is_err());
        cancel.cancel();
    });
}
