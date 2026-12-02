//! The MCP client against a real server: `tests/fixtures/atlas-server.mjs`,
//! a tiny stdio MCP server run with Node.

use std::path::PathBuf;
use std::sync::Arc;

use flow_ai::{MemoryKeys, SecretStore};
use flow_core::{Connection, ConnectionKind, McpServer, McpTransport};
use flow_mcp::McpHub;
use flow_nodes::{McpServers, Redactor, Secrets};
use serde_json::json;

pub fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/atlas-server.mjs")
}

fn atlas(env: &[(&str, &str)]) -> McpServer {
    McpServer {
        name: "atlas".into(),
        transport: McpTransport::Stdio {
            command: "node".into(),
            args: vec![fixture().display().to_string()],
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        },
    }
}

/// A hub whose secrets hold one connection, `atlas_token`.
fn hub() -> McpHub {
    let connection = Connection {
        id: "c1".into(),
        name: "atlas_token".into(),
        kind: ConnectionKind::Bearer,
        header: None,
        host_allowlist: vec![],
    };
    let keys = MemoryKeys::default();
    keys.set_secret("c1", "s3cret-value").unwrap();
    McpHub::new(Secrets::new(Arc::new(vec![connection]), Arc::new(keys)))
}

#[tokio::test]
async fn lists_and_calls_tools_on_a_stdio_server() {
    let hub = hub();
    hub.set_servers(vec![atlas(&[])]).await;
    assert_eq!(hub.names(), ["atlas"]);
    assert!(!hub.is_running("atlas").await, "servers start lazily");

    let tools = hub.tools("atlas").await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["capital_of", "population", "whoami", "pid", "crash", "fail"]
    );
    assert_eq!(tools[0].description, "The capital city of a country.");
    assert_eq!(tools[0].input_schema["required"], json!(["country"]));
    assert!(hub.is_running("atlas").await);

    let r = Redactor::default();
    let capital = hub
        .call("atlas", "capital_of", json!({ "country": "Norway" }), &r)
        .await
        .unwrap();
    assert_eq!(capital, json!("Oslo"));
    // Structured content wins over text.
    let population = hub
        .call("atlas", "population", json!({ "city": "Oslo" }), &r)
        .await
        .unwrap();
    assert_eq!(population, json!({ "city": "Oslo", "population": 709000 }));
    // A tool error is an error with the tool's message.
    let err = hub.call("atlas", "fail", json!({}), &r).await.unwrap_err();
    assert_eq!(err, "the atlas is closed");
    let err = hub
        .call("atlas", "capital_of", json!({ "country": "Atlantis" }), &r)
        .await
        .unwrap_err();
    assert_eq!(err, "No capital known for Atlantis");
    let err = hub.call("atlas", "nope", json!({}), &r).await.unwrap_err();
    assert!(err.contains("Unknown tool: nope"), "{err}");
    let err = hub.tools("ghost").await.unwrap_err();
    assert!(err.contains("no MCP server named “ghost”"), "{err}");

    hub.shutdown().await;
    assert!(!hub.is_running("atlas").await);
}

#[tokio::test]
async fn one_process_serves_every_call_until_it_dies_or_changes() {
    let hub = hub();
    hub.set_servers(vec![atlas(&[])]).await;
    let r = Redactor::default();
    let pid = |hub: McpHub| async move {
        hub.call("atlas", "pid", json!({}), &Redactor::default())
            .await
            .unwrap()
    };

    // Concurrent first calls share one start.
    let (a, b) = tokio::join!(pid(hub.clone()), pid(hub.clone()));
    assert_eq!(a, b);
    assert_eq!(pid(hub.clone()).await, a);

    // Saving the same settings keeps it; changing them restarts it.
    hub.set_servers(vec![atlas(&[])]).await;
    assert_eq!(pid(hub.clone()).await, a);
    hub.set_servers(vec![atlas(&[("ATLAS_GREETING", "hi")])])
        .await;
    let c = pid(hub.clone()).await;
    assert_ne!(c, a);

    // A server that exits is started again on the next call.
    let _ = hub.call("atlas", "crash", json!({}), &r).await;
    let d = pid(hub.clone()).await;
    assert_ne!(d, c);

    // Removing it stops it.
    hub.set_servers(vec![]).await;
    assert!(hub.names().is_empty());
    assert!(hub.call("atlas", "pid", json!({}), &r).await.is_err());
}

#[tokio::test]
async fn environment_secrets_reach_the_server_and_are_masked_in_runs() {
    let hub = hub();
    hub.set_servers(vec![atlas(&[(
        "ATLAS_GREETING",
        "token {{ secrets.atlas_token }}",
    )])])
    .await;
    let r = Redactor::default();
    let said = hub.call("atlas", "whoami", json!({}), &r).await.unwrap();
    assert_eq!(said, json!("token s3cret-value"));
    // The run that made the call masks the value from then on.
    assert_eq!(r.mask(said.as_str().unwrap()), "token ••••••");
}

#[tokio::test]
async fn a_server_that_cannot_start_says_why() {
    let hub = hub();
    let missing = McpServer {
        name: "missing".into(),
        transport: McpTransport::Stdio {
            command: "definitely-not-a-command-xyz".into(),
            args: vec![],
            env: Default::default(),
        },
    };
    let noisy = McpServer {
        name: "noisy".into(),
        transport: McpTransport::Stdio {
            command: "node".into(),
            args: vec![
                "-e".into(),
                "console.error('missing API key'); process.exit(1)".into(),
            ],
            env: Default::default(),
        },
    };
    let bad_secret = atlas(&[("X", "{{ secrets.nope }}")]);
    let bad_secret = McpServer {
        name: "bad".into(),
        ..bad_secret
    };
    hub.set_servers(vec![missing, noisy, bad_secret]).await;
    let err = hub.tools("missing").await.unwrap_err();
    assert!(err.starts_with("couldn't start “missing”"), "{err}");
    let err = hub.tools("noisy").await.unwrap_err();
    assert!(
        err.contains("didn't start") && err.contains("missing API key"),
        "{err}"
    );
    let err = hub.tools("bad").await.unwrap_err();
    assert!(err.contains("no connection named `nope`"), "{err}");
}

#[tokio::test]
async fn http_servers_check_their_connection_allowlist() {
    let hub = hub();
    hub.set_servers(vec![McpServer {
        name: "remote".into(),
        transport: McpTransport::Http {
            url: "https://mcp.example.com/mcp".into(),
            connection: Some("atlas_token".into()),
        },
    }])
    .await;
    let err = hub.tools("remote").await.unwrap_err();
    assert!(
        err.contains("isn't allowed to send its secret to mcp.example.com"),
        "{err}"
    );
}
