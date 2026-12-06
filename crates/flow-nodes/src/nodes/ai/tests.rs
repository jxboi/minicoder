use std::sync::{Arc, Mutex};

use flow_ai::testing::Scripted;
use flow_ai::{Ai, Output, Part};
use futures::FutureExt;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{NodeSignal, NodeTool};

fn ctx(signals: Arc<Mutex<Vec<NodeSignal>>>) -> NodeContext {
    NodeContext::new(
        "run",
        "node",
        Value::Null,
        json!({ "nodes": {} }),
        CancellationToken::new(),
        Arc::new(move |s| signals.lock().unwrap().push(s)),
    )
}

fn tokens(signals: &Mutex<Vec<NodeSignal>>) -> String {
    signals
        .lock()
        .unwrap()
        .iter()
        .filter_map(|s| match s {
            NodeSignal::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

fn logs(signals: &Mutex<Vec<NodeSignal>>) -> Vec<String> {
    signals
        .lock()
        .unwrap()
        .iter()
        .filter_map(|s| match s {
            NodeSignal::Log(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn scripted(s: Scripted) -> (Arc<Scripted>, Arc<Ai>) {
    let s = Arc::new(s);
    (s.clone(), Arc::new(Ai::with_provider(s)))
}

#[tokio::test]
async fn prompt_renders_templates_and_streams_tokens() {
    let (model, ai) = scripted(Scripted::new().text("Paris is the capital."));
    let signals = Arc::default();
    let config = json!({
        "prompt": "Capital of {{ input.country }}?",
        "system": "Answer in {{ input.lang }}.",
        "model": "claude-opus-5-5",
        "temperature": 0.3,
        "maxTokens": 300,
    });
    let ports = Prompt::new(ai)
        .execute(
            out("in", json!({ "country": "France", "lang": "English" })),
            &config,
            &ctx(Arc::clone(&signals)),
        )
        .await
        .unwrap();
    assert_eq!(ports["out"], "Paris is the capital.");
    assert_eq!(tokens(&signals), "Paris is the capital.");
    let req = &model.requests()[0];
    assert_eq!(req.model, "claude-opus-5-5");
    assert_eq!(req.system.as_deref(), Some("Answer in English."));
    assert_eq!(req.messages[0].text(), "Capital of France?");
    assert_eq!((req.temperature, req.max_tokens), (Some(0.3), 300));
}

#[tokio::test]
async fn a_reply_cut_off_at_the_token_limit_fails_the_node() {
    let (_, ai) = scripted(Scripted::new().truncated("In"));
    let err = Prompt::new(ai)
        .execute(
            out("in", json!("Write a long story.")),
            &json!({ "maxTokens": 1 }),
            &ctx(Arc::default()),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.0,
        "the reply was cut off at the token limit after 2 characters; raise Max tokens"
    );
}

#[tokio::test]
async fn a_missing_key_is_a_clear_error() {
    let ai = Arc::new(Ai::offline());
    let err = Prompt::new(ai)
        .execute(out("in", json!("hi")), &json!({}), &ctx(Arc::default()))
        .await
        .unwrap_err();
    assert_eq!(
        err.0,
        "No API key for OpenRouter. Add one in Settings → AI providers."
    );
}

#[tokio::test]
async fn extract_sends_a_strict_schema_and_parses_the_reply() {
    let (model, ai) =
        scripted(Scripted::new().text("```json\n{\"name\": \"Ada\", \"topics\": [\"math\"]}\n```"));
    let config = json!({
        "schema": "{\"type\":\"object\",\"properties\":{\"name\":{\"type\":\"string\"},\"topics\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}}}}",
    });
    let ports = Extract(ai)
        .execute(
            out("in", json!("Ada loves math")),
            &config,
            &ctx(Arc::default()),
        )
        .await
        .unwrap();
    assert_eq!(ports["out"], json!({ "name": "Ada", "topics": ["math"] }));
    let Output::Json(schema) = &model.requests()[0].output else {
        panic!("expected JSON output");
    };
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"], json!(["name", "topics"]));
}

#[tokio::test]
async fn extract_rejects_a_bad_schema() {
    let (_, ai) = scripted(Scripted::new());
    let err = Extract(ai)
        .execute(
            out("in", json!("x")),
            &json!({ "schema": "{ nope" }),
            &ctx(Arc::default()),
        )
        .await
        .unwrap_err();
    assert!(
        err.0.starts_with("the output schema isn't valid JSON"),
        "{err}"
    );
}

#[tokio::test]
async fn classify_returns_one_of_the_labels() {
    let (model, ai) = scripted(
        Scripted::new()
            .text("{\"label\": \"Negative\"}")
            .text("{\"label\": \"angry\"}"),
    );
    let config = json!({ "labels": ["positive", "negative"] });
    let classify = Classify(ai);
    let ports = classify
        .execute(
            out("in", json!("Terrible service")),
            &config,
            &ctx(Arc::default()),
        )
        .await
        .unwrap();
    assert_eq!(ports["out"], "negative");
    let Output::Json(schema) = &model.requests()[0].output else {
        panic!("expected JSON output");
    };
    assert_eq!(
        schema["properties"]["label"]["enum"],
        json!(["positive", "negative"])
    );

    let err = classify
        .execute(out("in", json!("grr")), &config, &ctx(Arc::default()))
        .await
        .unwrap_err();
    assert!(err.0.contains("“angry”"), "{err}");
}

fn tool(
    name: &str,
    f: impl Fn(Value) -> Result<Value, String> + Send + Sync + 'static,
) -> NodeTool {
    let f = Arc::new(f);
    NodeTool {
        name: name.into(),
        description: format!("{name} tool"),
        input_schema: None,
        call: Arc::new(move |input| {
            let f = f.clone();
            async move { f(input) }.boxed()
        }),
    }
}

#[tokio::test]
async fn agent_calls_tools_until_it_has_an_answer() {
    let (model, ai) = scripted(
        Scripted::new()
            .reply(vec![
                Part::Text("Checking the weather.".into()),
                Part::ToolUse {
                    id: "t1".into(),
                    name: "weather".into(),
                    input: json!({ "input": { "city": "Oslo" } }),
                },
                Part::ToolUse {
                    id: "t2".into(),
                    name: "nope".into(),
                    input: json!({ "input": "x" }),
                },
            ])
            .text("It's 4°C in Oslo."),
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_by_tool = seen.clone();
    let signals = Arc::default();
    let ctx = ctx(Arc::clone(&signals)).with_tools(vec![tool("weather", move |input| {
        seen_by_tool.lock().unwrap().push(input.clone());
        Ok(json!({ "tempC": 4 }))
    })]);
    let ports = Agent::new(ai)
        .execute(
            out("in", json!("Weather in Oslo?")),
            &json!({ "instructions": "Be brief." }),
            &ctx,
        )
        .await
        .unwrap();

    assert_eq!(ports["out"], "It's 4°C in Oslo.");
    assert_eq!(*seen.lock().unwrap(), vec![json!({ "city": "Oslo" })]);
    assert_eq!(tokens(&signals), "Checking the weather.\nIt's 4°C in Oslo.");
    let log = logs(&signals);
    assert!(log[0].starts_with("step 1 → weather("), "{log:?}");
    assert!(log.iter().any(|l| l.contains("nope failed")), "{log:?}");

    let requests = model.requests();
    assert_eq!(requests[0].tools[0].name, "weather");
    assert_eq!(requests[0].system.as_deref(), Some("Be brief."));
    let results = &requests[1].messages[2].parts;
    assert_eq!(
        results[0],
        Part::ToolResult {
            id: "t1".into(),
            content: "{\n  \"tempC\": 4\n}".into(),
            is_error: false
        }
    );
    assert!(
        matches!(&results[1], Part::ToolResult { is_error: true, content, .. } if content.contains("no tool named"))
    );
}

#[tokio::test]
async fn agent_passes_arguments_whole_to_tools_with_a_schema() {
    let (model, ai) = scripted(
        Scripted::new()
            .tool_call("t1", "lookup", json!({ "city": "Oslo", "days": 2 }))
            .text("Done."),
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_by_tool = seen.clone();
    let schema = json!({ "type": "object", "properties": { "city": { "type": "string" } } });
    let mut lookup = tool("lookup", move |input| {
        seen_by_tool.lock().unwrap().push(input.clone());
        Ok(json!("sunny"))
    });
    lookup.input_schema = Some(schema.clone());
    let ctx = ctx(Arc::default()).with_tools(vec![lookup]);
    Agent::new(ai)
        .execute(out("in", json!("go")), &json!({}), &ctx)
        .await
        .unwrap();
    assert_eq!(model.requests()[0].tools[0].input_schema, schema);
    assert_eq!(
        *seen.lock().unwrap(),
        vec![json!({ "city": "Oslo", "days": 2 })]
    );
}

#[tokio::test]
async fn agent_gives_up_after_max_steps() {
    let (_, ai) = scripted(
        Scripted::new()
            .tool_call("a", "loop", json!({ "input": 1 }))
            .tool_call("b", "loop", json!({ "input": 2 })),
    );
    let ctx = ctx(Arc::default()).with_tools(vec![tool("loop", Ok)]);
    let err = Agent::new(ai)
        .execute(out("in", json!("go")), &json!({ "maxSteps": 2 }), &ctx)
        .await
        .unwrap_err();
    assert!(err.0.starts_with("stopped after 2 steps"), "{err}");
}

#[test]
fn strict_schema_closes_nested_objects() {
    let mut s = json!({
        "type": "object",
        "properties": {
            "who": { "type": "object", "properties": { "name": { "type": "string" } } },
            "tags": { "type": "array", "items": { "type": "object", "properties": { "t": { "type": "string" } } } }
        }
    });
    strict_schema(&mut s);
    assert_eq!(s["properties"]["who"]["additionalProperties"], false);
    assert_eq!(s["properties"]["who"]["required"], json!(["name"]));
    assert_eq!(s["properties"]["tags"]["items"]["required"], json!(["t"]));
    assert!(
        s["properties"]["tags"]
            .get("additionalProperties")
            .is_none()
    );
}

/// Embeds every text as `[len, 1]` and records what it was asked.
#[derive(Default)]
struct FakeEmbedder(Mutex<Vec<(String, String)>>);

#[async_trait::async_trait]
impl flow_ai::Provider for FakeEmbedder {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Openai
    }

    async fn chat(
        &self,
        _req: &ChatRequest,
        _on_delta: flow_ai::OnDelta<'_>,
    ) -> Result<ChatResponse, AiError> {
        Err(AiError::Protocol("chat isn't scripted".into()))
    }

    async fn embed(&self, model: &str, input: &str) -> Result<flow_ai::Embedding, AiError> {
        self.0.lock().unwrap().push((model.into(), input.into()));
        Ok(flow_ai::Embedding {
            vector: vec![input.len() as f64, 1.0],
            model: model.into(),
            usage: flow_ai::Usage {
                input_tokens: 4,
                output_tokens: 0,
            },
        })
    }
}

#[tokio::test]
async fn embed_outputs_vector_model_and_dims() {
    let fake = Arc::new(FakeEmbedder::default());
    let node = Embed(Arc::new(Ai::with_provider(fake.clone())));
    let signals = Arc::new(Mutex::new(Vec::new()));
    let got = node
        .execute(out("in", json!("hello")), &json!({}), &ctx(signals.clone()))
        .await
        .unwrap();
    assert_eq!(
        got["out"],
        json!({ "vector": [5.0, 1.0], "model": "text-embedding-3-small", "dims": 2 })
    );
    assert_eq!(
        fake.0.lock().unwrap()[0],
        ("text-embedding-3-small".into(), "hello".into())
    );
    assert!(signals.lock().unwrap().iter().any(|s| matches!(
        s,
        NodeSignal::Usage {
            input_tokens: 4,
            ..
        }
    )));

    let quiet = || ctx(Arc::new(Mutex::new(Vec::new())));
    let err = node
        .execute(out("in", json!("  ")), &json!({}), &quiet())
        .await
        .unwrap_err();
    assert_eq!(err.0, "nothing to embed: the input is empty");
    let err = node
        .execute(out("in", json!("x")), &json!({ "model": "" }), &quiet())
        .await
        .unwrap_err();
    assert!(err.0.starts_with("pick an embedding model"), "{err}");
}

#[tokio::test]
async fn embed_with_anthropic_explains_what_to_pick() {
    let ai = Ai::new(
        Arc::new(flow_ai::MemoryKeys::with(ProviderKind::Anthropic, "k")),
        flow_ai::AiSettings::default(),
    );
    let err = Embed(Arc::new(ai))
        .execute(
            out("in", json!("hi")),
            &json!({ "provider": "anthropic", "model": "voyage-3" }),
            &ctx(Arc::new(Mutex::new(Vec::new()))),
        )
        .await
        .unwrap_err();
    assert!(err.0.contains("pick OpenAI or Ollama"), "{err}");
}

#[tokio::test]
async fn agent_stops_past_its_tool_call_limit() {
    let (_, ai) = scripted(
        Scripted::new()
            .tool_call("a", "ping", json!({ "input": 1 }))
            .tool_call("b", "ping", json!({ "input": 2 }))
            .text("never reached"),
    );
    let calls = Arc::new(Mutex::new(0));
    let counted = calls.clone();
    let ctx = ctx(Arc::default()).with_tools(vec![tool("ping", move |v| {
        *counted.lock().unwrap() += 1;
        Ok(v)
    })]);
    let err = Agent::new(ai)
        .execute(out("in", json!("go")), &json!({ "maxToolCalls": 1 }), &ctx)
        .await
        .unwrap_err();
    assert_eq!(
        err.0,
        "stopped at 2 tool calls, over this agent's limit of 1 (Max tool calls)"
    );
    assert_eq!(*calls.lock().unwrap(), 1);
}

#[tokio::test]
async fn agent_stops_past_its_cost_limit() {
    // The scripted provider reports 10 tokens in and the reply's words out.
    let (_, ai) = scripted(
        Scripted::new()
            .tool_call("a", "ping", json!({ "input": 1 }))
            .text("done"),
    );
    let ctx = ctx(Arc::default()).with_tools(vec![tool("ping", Ok)]);
    let config = json!({ "model": "claude-opus-5-5", "maxCost": 0.0000001 });
    let err = Agent::new(ai.clone())
        .execute(out("in", json!("go")), &config, &ctx)
        .await
        .unwrap_err();
    assert!(err.0.starts_with("stopped after spending about $"), "{err}");
    assert!(err.0.ends_with("(Max cost)"), "{err}");

    let config = json!({ "model": "mystery-1", "maxCost": 1.0 });
    let err = Agent::new(ai)
        .execute(out("in", json!("go")), &config, &ctx)
        .await
        .unwrap_err();
    assert!(err.0.contains("price of “mystery-1” isn't known"), "{err}");
}

#[tokio::test]
async fn tools_on_the_ask_before_list_wait_for_approval() {
    let (model, ai) = scripted(
        Scripted::new()
            .reply(vec![
                Part::ToolUse {
                    id: "a".into(),
                    name: "delete_files".into(),
                    input: json!({ "input": "/" }),
                },
                Part::ToolUse {
                    id: "b".into(),
                    name: "weather".into(),
                    input: json!({ "input": "Oslo" }),
                },
            ])
            .tool_call("c", "delete_files", json!({ "input": "/tmp/cache" }))
            .text("Kept / and cleared the cache."),
    );
    let ran = Arc::new(Mutex::new(Vec::new()));
    let (r1, r2) = (ran.clone(), ran.clone());
    let waits = crate::Waits::new();
    let ctx = ctx(Arc::default())
        .with_waits(waits.clone())
        .with_tools(vec![
            tool("delete_files", move |v| {
                r1.lock().unwrap().push(format!("delete {v}"));
                Ok(json!("deleted"))
            }),
            tool("weather", move |_| {
                r2.lock().unwrap().push("weather".into());
                Ok(json!("sunny"))
            }),
        ]);
    let config = json!({ "askBefore": ["Delete files"] });
    let agent = Agent::new(ai);
    let run = tokio::spawn(async move {
        agent
            .execute(out("in", json!("tidy up")), &config, &ctx)
            .await
    });
    let next = || async {
        loop {
            if let Some(w) = waits.open().into_iter().next() {
                return w;
            }
            tokio::task::yield_now().await;
        }
    };
    let pick = |choice: &str, comment: &str| flow_core::Answer {
        choice: Some(choice.into()),
        comment: Some(comment.into()),
        via: "test".into(),
        data: Value::Null,
    };

    // The listed tool waits; the other one runs meanwhile.
    let (run_id, first) = next().await;
    assert!(
        first.key.starts_with("node/tool:delete_files:"),
        "{}",
        first.key
    );
    assert!(
        first.message.contains("`delete_files`"),
        "{}",
        first.message
    );
    assert_eq!(first.options, vec!["Allow", "Deny"]);
    waits
        .answer(&run_id, &first.key, pick("Deny", "not the root"))
        .unwrap();
    let (_, second) = next().await;
    assert_ne!(second.key, first.key, "other arguments ask again");
    waits
        .answer(&run_id, &second.key, pick("Allow", ""))
        .unwrap();

    let ports = run.await.unwrap().unwrap();
    assert_eq!(ports["out"], "Kept / and cleared the cache.");
    assert_eq!(*ran.lock().unwrap(), ["weather", "delete \"/tmp/cache\""]);
    let results = &model.requests()[1].messages[2].parts;
    assert!(
        matches!(&results[0], Part::ToolResult { is_error: true, content, .. }
            if content.contains("didn't allow") && content.contains("not the root")),
        "{results:?}"
    );
    assert!(matches!(
        &results[1],
        Part::ToolResult {
            is_error: false,
            ..
        }
    ));
}

#[tokio::test]
async fn prompt_and_agent_send_attached_files() {
    use crate::fs::tests::TempDir;
    let tmp = TempDir::new("attach");
    std::fs::write(tmp.0.join("shot.png"), [0x89, b'P', b'N', b'G']).unwrap();
    std::fs::write(tmp.0.join("report.pdf"), b"%PDF-1.7").unwrap();
    std::fs::write(tmp.0.join("notes.md"), "# Notes\nbuy milk").unwrap();
    std::fs::write(tmp.0.join("blob.bin"), [0xff, 0xfe, 0x00]).unwrap();
    let fs = crate::FsPolicy::sandbox(&tmp.0);

    let (model, ai) = scripted(Scripted::new().text("A screenshot and a report."));
    let config = json!({
        "prompt": "What are these?",
        "attachments": ["{{ input.file }}", "report.pdf", "notes.md", ""],
    });
    Prompt::new(ai)
        .with_fs(fs.clone())
        .execute(
            out("in", json!({ "file": "shot.png" })),
            &config,
            &ctx(Arc::default()),
        )
        .await
        .unwrap();
    let parts = &model.requests()[0].messages[0].parts;
    assert_eq!(parts.len(), 3, "{parts:?}");
    let Part::Text(text) = &parts[0] else {
        panic!("{parts:?}")
    };
    assert!(text.starts_with("What are these?"), "{text}");
    assert!(
        text.contains("<file name=\"notes.md\">\n# Notes\nbuy milk\n</file>"),
        "{text}"
    );
    assert_eq!(
        parts[1],
        Part::Image {
            media_type: "image/png".into(),
            data: "iVBORw==".into()
        }
    );
    assert!(matches!(&parts[2], Part::Document { name, media_type, .. }
        if name == "report.pdf" && media_type == "application/pdf"));

    let (model, ai) = scripted(Scripted::new().text("ok"));
    Agent::new(ai.clone())
        .with_fs(fs.clone())
        .execute(
            out("in", json!("Describe it")),
            &json!({ "attachments": ["shot.png"] }),
            &ctx(Arc::default()),
        )
        .await
        .unwrap();
    assert!(model.requests()[0].messages[0].parts[1].is_attachment());

    let err = Agent::new(ai.clone())
        .with_fs(fs.clone())
        .execute(
            out("in", json!("x")),
            &json!({ "attachments": ["blob.bin"] }),
            &ctx(Arc::default()),
        )
        .await
        .unwrap_err();
    assert!(
        err.0
            .contains("attach images (PNG, JPEG, GIF, WebP), PDFs or text files"),
        "{err}"
    );
    let err = Agent::new(ai)
        .with_fs(fs)
        .execute(
            out("in", json!("x")),
            &json!({ "attachments": ["../etc/passwd"] }),
            &ctx(Arc::default()),
        )
        .await
        .unwrap_err();
    assert!(err.0.contains(".."), "{err}");
}
