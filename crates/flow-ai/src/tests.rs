//! Providers against recorded streams and a local mock server; nothing here
//! touches the network.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::stream::{LineDecoder, SseDecoder};
use crate::*;

const ANTHROPIC_TEXT: &str = include_str!("../tests/fixtures/anthropic_text.sse");
const ANTHROPIC_TOOL: &str = include_str!("../tests/fixtures/anthropic_tool.sse");
const OPENAI_TEXT: &str = include_str!("../tests/fixtures/openai_text.sse");
const OPENAI_TOOL: &str = include_str!("../tests/fixtures/openai_tool.sse");
const OLLAMA_TEXT: &str = include_str!("../tests/fixtures/ollama_text.ndjson");
const OLLAMA_TOOL: &str = include_str!("../tests/fixtures/ollama_tool.ndjson");

/// Collects deltas.
fn recorder() -> (Arc<Mutex<Vec<Delta>>>, impl Fn(Delta) + Send + Sync) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    (seen, move |d| sink.lock().unwrap().push(d))
}

fn streamed_text(deltas: &[Delta]) -> String {
    deltas
        .iter()
        .filter_map(|d| match d {
            Delta::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

/// Replays an SSE recording in `size`-byte chunks.
fn replay_sse<D>(
    raw: &str,
    size: usize,
    mut decoder: D,
    on: OnDelta,
    feed: impl Fn(&mut D, &stream::SseEvent, OnDelta) -> Result<(), AiError>,
) -> D {
    let mut sse = SseDecoder::default();
    for chunk in raw.as_bytes().chunks(size) {
        for ev in sse.push(chunk) {
            feed(&mut decoder, &ev, on).unwrap();
        }
    }
    for ev in sse.finish() {
        feed(&mut decoder, &ev, on).unwrap();
    }
    decoder
}

#[test]
fn anthropic_streams_text_and_keeps_thinking_blocks_for_replay() {
    for size in [1, 3, 7, 64, usize::MAX] {
        let (seen, on) = recorder();
        let d = replay_sse(
            ANTHROPIC_TEXT,
            size.min(ANTHROPIC_TEXT.len()),
            anthropic::Decoder::default(),
            &on,
            |d, ev, on| d.event(ev, on),
        );
        let r = d.finish().unwrap();
        assert_eq!(
            streamed_text(&seen.lock().unwrap()),
            "Bonjour, le café ☕ est prêt."
        );
        assert_eq!(r.text(), "Bonjour, le café ☕ est prêt.");
        assert_eq!(r.stop, StopReason::EndTurn);
        assert_eq!(
            r.usage,
            Usage {
                input_tokens: 25,
                output_tokens: 14
            }
        );
        assert_eq!(
            r.message.parts[0],
            Part::Opaque(
                json!({ "type": "thinking", "thinking": "", "signature": "EqQBCkYIBxgCKkB" })
            )
        );
    }
}

#[test]
fn anthropic_assembles_tool_input_from_json_deltas() {
    let (seen, on) = recorder();
    let d = replay_sse(
        ANTHROPIC_TOOL,
        5,
        anthropic::Decoder::default(),
        &on,
        |d, ev, on| d.event(ev, on),
    );
    let r = d.finish().unwrap();
    assert_eq!(r.stop, StopReason::ToolUse);
    assert_eq!(
        r.message.tool_calls(),
        vec![(
            "toolu_01A",
            "fetch_weather",
            &json!({ "input": { "city": "Paris" } })
        )]
    );
    assert!(
        seen.lock()
            .unwrap()
            .contains(&Delta::ToolCall("fetch_weather".into()))
    );
}

#[test]
fn anthropic_stream_without_a_stop_is_an_error() {
    let (_, on) = recorder();
    let cut = &ANTHROPIC_TEXT[..ANTHROPIC_TEXT.find("event: message_delta").unwrap()];
    let d = replay_sse(cut, 9, anthropic::Decoder::default(), &on, |d, ev, on| {
        d.event(ev, on)
    });
    assert!(matches!(d.finish(), Err(AiError::Protocol(_))));
}

fn conversation() -> ChatRequest {
    let mut req = ChatRequest::new(
        "claude-opus-5-5",
        vec![
            Message::user("Weather in Paris?"),
            Message {
                role: Role::Assistant,
                parts: vec![
                    Part::Opaque(json!({ "type": "thinking", "thinking": "", "signature": "sig" })),
                    Part::ToolUse {
                        id: "t1".into(),
                        name: "fetch_weather".into(),
                        input: json!({ "input": "Paris" }),
                    },
                ],
            },
            Message {
                role: Role::User,
                parts: vec![Part::ToolResult {
                    id: "t1".into(),
                    content: "18°C".into(),
                    is_error: false,
                }],
            },
        ],
    );
    req.system = Some("Be brief.".into());
    req.temperature = Some(0.2);
    req.max_tokens = 512;
    req.tools = vec![ToolSpec {
        name: "fetch_weather".into(),
        description: "Current weather".into(),
        input_schema: json!({ "type": "object", "properties": { "input": {} } }),
    }];
    req.output = Output::Json(json!({ "type": "object" }));
    req
}

#[test]
fn anthropic_request_body() {
    let body = anthropic::body(&conversation());
    assert_eq!(body["model"], "claude-opus-5-5");
    assert_eq!(body["stream"], true);
    assert_eq!(body["system"], "Be brief.");
    assert!(
        body.get("temperature").is_none(),
        "Claude 5.5 rejects sampling params"
    );
    assert_eq!(body["fallbacks"], "default");
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    let assistant = &body["messages"][1]["content"];
    assert_eq!(
        assistant[0]["signature"], "sig",
        "thinking replayed unchanged"
    );
    assert_eq!(assistant[1]["type"], "tool_use");
    assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "t1");
}

#[test]
fn openai_streams_text_and_usage() {
    let (seen, on) = recorder();
    let d = replay_sse(
        OPENAI_TEXT,
        4,
        openai::Decoder::new(ProviderKind::Openai),
        &on,
        |d, ev, on| d.event(ev, on),
    );
    let r = d.finish().unwrap();
    assert_eq!(
        streamed_text(&seen.lock().unwrap()),
        r#"{"label":"positive"}"#
    );
    assert_eq!(r.stop, StopReason::EndTurn);
    assert_eq!(r.usage.input_tokens, 52);
    assert_eq!(r.usage.output_tokens, 7);
}

#[test]
fn openai_assembles_tool_calls() {
    let (_, on) = recorder();
    let d = replay_sse(
        OPENAI_TOOL,
        11,
        openai::Decoder::new(ProviderKind::Openai),
        &on,
        |d, ev, on| d.event(ev, on),
    );
    let r = d.finish().unwrap();
    assert_eq!(r.stop, StopReason::ToolUse);
    assert_eq!(
        r.message.tool_calls(),
        vec![(
            "call_abc",
            "fetch_weather",
            &json!({ "input": { "city": "Oslo" } })
        )]
    );
}

#[test]
fn openai_request_body() {
    let body = openai::body(&conversation(), ProviderKind::Openai);
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs[0], json!({ "role": "system", "content": "Be brief." }));
    assert_eq!(msgs[1]["role"], "user");
    assert_eq!(
        msgs[2]["tool_calls"][0]["function"]["arguments"],
        r#"{"input":"Paris"}"#
    );
    assert_eq!(msgs[3]["role"], "tool");
    assert_eq!(msgs[3]["tool_call_id"], "t1");
    assert_eq!(body["temperature"], 0.2);
    assert_eq!(body["max_completion_tokens"], 512);
    let routed = openai::body(&conversation(), ProviderKind::Openrouter);
    assert_eq!(routed["max_tokens"], 512);
    assert!(routed.get("max_completion_tokens").is_none());
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);
    assert_eq!(body["tools"][0]["function"]["name"], "fetch_weather");
}

fn replay_ndjson(raw: &str, size: usize, on: OnDelta) -> ChatResponse {
    let mut lines = LineDecoder::default();
    let mut d = ollama::Decoder::default();
    for chunk in raw.as_bytes().chunks(size) {
        for line in lines.push(chunk) {
            d.line(&line, on).unwrap();
        }
    }
    if let Some(rest) = lines.finish() {
        d.line(&rest, on).unwrap();
    }
    d.finish().unwrap()
}

#[test]
fn ollama_streams_text_and_tool_calls() {
    let (seen, on) = recorder();
    let r = replay_ndjson(OLLAMA_TEXT, 6, &on);
    assert_eq!(streamed_text(&seen.lock().unwrap()), "Hello from Ollama");
    assert_eq!(r.usage.output_tokens, 3);
    assert_eq!(r.stop, StopReason::EndTurn);

    let r = replay_ndjson(OLLAMA_TOOL, 13, &on);
    assert_eq!(r.stop, StopReason::ToolUse);
    assert_eq!(
        r.message.tool_calls(),
        vec![(
            "call_1",
            "fetch_weather",
            &json!({ "input": { "city": "Lima" } })
        )]
    );
}

#[test]
fn ollama_request_body() {
    let body = ollama::body(&conversation(), None);
    assert_eq!(body["format"], json!({ "type": "object" }));
    assert_eq!(body["options"]["temperature"], 0.2);
    assert_eq!(body["options"]["num_predict"], 512);
    assert_eq!(
        body["messages"][2]["tool_calls"][0]["function"]["arguments"],
        json!({ "input": "Paris" }),
        "Ollama takes arguments as an object"
    );
}

/// #117: a copilot-sized request (~10k tokens) to a local model asks for a
/// context window that holds it instead of Ollama's 2048, which silently
/// cut the instructions off.
#[test]
fn ollama_sizes_the_context_to_the_request() {
    let small = ChatRequest::new("qwen2.5-coder:7b", vec![Message::user("Hi")]);
    assert_eq!(ollama::context_window(&small, None).unwrap(), None);
    assert!(
        ollama::body(&small, None)["options"]
            .get("num_ctx")
            .is_none()
    );

    let mut big = ChatRequest::new("qwen2.5-coder:7b", vec![Message::user("Greet the user")]);
    big.system = Some("x".repeat(30_000));
    big.max_tokens = 4096;
    let prompt = ollama::prompt_tokens(&big);
    assert!((10_000..10_100).contains(&prompt), "{prompt}");
    let n = ollama::context_window(&big, Some(32_768)).unwrap();
    assert_eq!(n, Some(16_384), "holds the prompt and the reply");
    assert_eq!(ollama::body(&big, n)["options"]["num_ctx"], 16_384);
    // Never more than the model reads…
    assert_eq!(
        ollama::context_window(&big, Some(12_000)).unwrap(),
        Some(12_000)
    );
    // …and a prompt it can't read at all fails before anything is generated.
    let err = ollama::context_window(&big, Some(8_192))
        .unwrap_err()
        .to_string();
    assert!(err.contains("reads at most 8192"), "{err}");
    assert!(err.contains("Settings → AI providers"), "{err}");

    // CJK text is about a token a character, three bytes each.
    let cjk = ChatRequest::new("m", vec![Message::user("你好".repeat(3000))]);
    assert!(ollama::prompt_tokens(&cjk) >= 6000);
}

#[test]
fn ollama_reads_the_model_context_length() {
    let show =
        json!({ "model_info": { "general.architecture": "qwen2", "qwen2.context_length": 32768 } });
    assert_eq!(ollama::context_length(&show), Some(32_768));
    assert_eq!(ollama::context_length(&json!({})), None);
}

/// Serves one canned HTTP response on localhost and returns the raw request.
async fn serve(
    status: &str,
    content_type: &str,
    body: &'static str,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buf = vec![0; 16384];
        // Read until the JSON body is complete (headers, then content-length bytes).
        loop {
            let n = socket.read(&mut buf).await.unwrap();
            request.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&request);
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() >= len {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        socket.write_all(head.as_bytes()).await.unwrap();
        // Dribble the body so the client sees many small chunks.
        for chunk in body.as_bytes().chunks(17) {
            socket.write_all(chunk).await.unwrap();
            socket.flush().await.unwrap();
        }
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{addr}"), handle)
}

fn ai_against(base: &str) -> Ai {
    Ai::new(
        Arc::new(MemoryKeys::with(ProviderKind::Anthropic, "sk-test")),
        AiSettings::default(),
    )
    .with_endpoints(Endpoints {
        openrouter: base.into(),
        anthropic: base.into(),
        openai: base.into(),
    })
}

#[tokio::test]
async fn anthropic_over_http_sends_auth_headers_and_streams() {
    let (base, server) = serve("200 OK", "text/event-stream", ANTHROPIC_TEXT).await;
    let ai = ai_against(&base);
    let (provider, model) = ai.resolve(Some(ProviderKind::Anthropic), "").unwrap();
    assert_eq!(model, "claude-sonnet-5-5");
    let (seen, on) = recorder();
    let r = provider
        .chat(&ChatRequest::new(model, vec![Message::user("hi")]), &on)
        .await
        .unwrap();
    assert_eq!(r.text(), "Bonjour, le café ☕ est prêt.");
    assert!(seen.lock().unwrap().len() >= 3);
    let request = server.await.unwrap().to_ascii_lowercase();
    assert!(request.starts_with("post /v1/messages"), "{request}");
    assert!(request.contains("x-api-key: sk-test"));
    assert!(request.contains("anthropic-version: 2026-10-21"));
    assert!(request.contains("anthropic-beta: server-side-fallback-2026-07-01"));
}

#[tokio::test]
async fn http_errors_carry_the_provider_message() {
    let (base, _server) = serve(
        "401 Unauthorized",
        "application/json",
        r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
    )
    .await;
    let ai = ai_against(&base);
    let (provider, model) = ai.resolve(Some(ProviderKind::Anthropic), "").unwrap();
    let (_, on) = recorder();
    let err = provider
        .chat(&ChatRequest::new(model, vec![Message::user("hi")]), &on)
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "Anthropic returned 401: invalid x-api-key");
}

#[tokio::test]
async fn openrouter_http_errors_show_upstream_details_when_available() {
    for (body, message) in [
        (
            r#"{"error":{"message":"Provider returned error","metadata":{"raw":"{\"error\":{\"message\":\"Schema is too complex for compilation\"}}"}}}"#,
            "Schema is too complex for compilation",
        ),
        (
            r#"{"error":{"message":"Provider returned error","metadata":{"raw":{"message":"Unsupported response format"}}}}"#,
            "Unsupported response format",
        ),
        (
            r#"{"error":{"message":"Provider returned error","metadata":{"raw":"The provider rejected this model"}}}"#,
            "The provider rejected this model",
        ),
        (
            r#"{"error":{"message":"Provider returned error","metadata":{"raw":{"code":"invalid_request"}}}}"#,
            "Provider returned error",
        ),
        (
            r#"{"error":{"message":"Invalid model","metadata":{"raw":"Internal provider detail"}}}"#,
            "Invalid model",
        ),
    ] {
        let (base, server) = serve("400 Bad Request", "application/json", body).await;
        let provider = OpenAi::openrouter(reqwest::Client::new(), base, "sk-or-test");
        let request = ChatRequest::new("test-model", vec![Message::user("add manual trigger")]);
        let error = provider.chat(&request, &|_| {}).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("OpenRouter returned 400: {message}")
        );
        server.await.unwrap();
    }
}

#[test]
fn resolve_picks_provider_and_reports_missing_keys() {
    let ai = Ai::offline();
    let err = ai.resolve(None, "").err().unwrap();
    assert_eq!(err, AiError::MissingKey(ProviderKind::Openrouter));
    assert_eq!(
        err.to_string(),
        "No API key for OpenRouter. Add one in Settings → AI providers."
    );
    assert_eq!(
        ai.resolve(None, "claude-opus-5-5").err().unwrap(),
        AiError::MissingKey(ProviderKind::Anthropic)
    );
    assert_eq!(
        ai.resolve(Some(ProviderKind::Openai), "anthropic/claude-opus-5.5")
            .err()
            .unwrap(),
        AiError::MissingKey(ProviderKind::Openai),
        "an explicit provider wins over the model name"
    );
    assert_eq!(
        ai.resolve(None, "gpt-5-mini").err().unwrap(),
        AiError::MissingKey(ProviderKind::Openai)
    );
    // Ollama is local and needs no key.
    let (p, model) = ai.resolve(Some(ProviderKind::Ollama), "").unwrap();
    assert_eq!(
        (p.kind(), model.as_str()),
        (ProviderKind::Ollama, "llama3.2")
    );

    ai.set_key(ProviderKind::Openai, "  sk-o  ").unwrap();
    let (p, model) = ai.resolve(None, "o4-mini").unwrap();
    assert_eq!(
        (p.kind(), model.as_str()),
        (ProviderKind::Openai, "o4-mini")
    );
    let status: Vec<(ProviderKind, bool)> = ai
        .status()
        .unwrap()
        .into_iter()
        .map(|s| (s.provider, s.has_key))
        .collect();
    assert_eq!(
        status,
        vec![
            (ProviderKind::Openrouter, false),
            (ProviderKind::Anthropic, false),
            (ProviderKind::Openai, true),
            (ProviderKind::Ollama, true)
        ]
    );
    ai.clear_key(ProviderKind::Openai).unwrap();
    assert!(ai.resolve(None, "gpt-5").is_err());
}

#[test]
fn settings_round_trip_with_defaults_for_missing_fields() {
    assert_eq!(
        AiSettings::default().default_provider,
        ProviderKind::Openrouter
    );
    // Settings saved before OpenRouter existed still load.
    let s: AiSettings = serde_json::from_value(json!({ "defaultProvider": "ollama" })).unwrap();
    assert_eq!(s.openrouter_model, "anthropic/claude-sonnet-5.5");
    assert_eq!(s.default_provider, ProviderKind::Ollama);
    assert_eq!(s.anthropic_model, "claude-sonnet-5-5");
    let v: Value = serde_json::to_value(&s).unwrap();
    assert_eq!(v["ollamaUrl"], "http://localhost:11434");
}

#[tokio::test]
async fn openrouter_over_http_is_the_default_and_uses_bearer_auth() {
    let (base, server) = serve("200 OK", "text/event-stream", OPENAI_TEXT).await;
    let ai = Ai::new(
        Arc::new(MemoryKeys::with(ProviderKind::Openrouter, "sk-or-test")),
        AiSettings::default(),
    )
    .with_endpoints(Endpoints {
        openrouter: base.clone(),
        anthropic: base.clone(),
        openai: base,
    });
    let (provider, model) = ai.resolve(None, "").unwrap();
    assert_eq!(provider.kind(), ProviderKind::Openrouter);
    assert_eq!(model, "anthropic/claude-sonnet-5.5");
    let (_, on) = recorder();
    let r = provider
        .chat(&ChatRequest::new(model, vec![Message::user("hi")]), &on)
        .await
        .unwrap();
    assert_eq!(r.text(), r#"{"label":"positive"}"#);
    assert_eq!(r.cost, None);
    let request = server.await.unwrap();
    let lower = request.to_ascii_lowercase();
    assert!(lower.starts_with("post /v1/chat/completions"), "{request}");
    assert!(lower.contains("authorization: bearer sk-or-test"));
    assert!(lower.contains("x-title: minicoder"));
    assert!(request.contains(r#""model":"anthropic/claude-sonnet-5.5""#));
}

#[tokio::test]
async fn openrouter_reports_billed_usage_and_accepts_a_price_ceiling() {
    let sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":17,\"completion_tokens\":4,\"cost\":0.000061}}\n\n",
        "data: [DONE]\n\n",
    );
    let (base, server) = serve("200 OK", "text/event-stream", sse).await;
    let provider = OpenAi::openrouter(reqwest::Client::new(), base, "sk-or-test")
        .with_price_ceiling(3.0, 15.0);
    let req = ChatRequest::new("anthropic/claude-sonnet-5.5", vec![Message::user("hi")]);
    let response = provider.chat(&req, &|_| {}).await.unwrap();
    assert_eq!(response.text(), "ok");
    assert_eq!(response.usage.input_tokens, 17);
    assert_eq!(response.usage.output_tokens, 4);
    assert_eq!(response.cost, Some(0.000061));
    let request = server.await.unwrap();
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        body["provider"],
        json!({
            "require_parameters": true,
            "max_price": { "prompt": 3.0, "completion": 15.0, "request": 0 }
        })
    );
}

#[tokio::test]
async fn openai_embeds_over_http() {
    let body = r#"{"object":"list","data":[{"object":"embedding","index":0,"embedding":[0.25,-0.5,1]}],"model":"text-embedding-3-small","usage":{"prompt_tokens":3,"total_tokens":3}}"#;
    let (base, server) = serve("200 OK", "application/json", body).await;
    let ai = Ai::new(
        Arc::new(MemoryKeys::with(ProviderKind::Openai, "sk-oa-test")),
        AiSettings::default(),
    )
    .with_endpoints(Endpoints {
        openrouter: base.clone(),
        anthropic: base.clone(),
        openai: base,
    });
    // Embedding model names pick OpenAI on their own.
    let (provider, model) = ai.resolve(None, "text-embedding-3-small").unwrap();
    assert_eq!(provider.kind(), ProviderKind::Openai);
    let e = provider.embed(&model, "hello there").await.unwrap();
    assert_eq!(e.vector, [0.25, -0.5, 1.0]);
    assert_eq!(e.model, "text-embedding-3-small");
    assert_eq!(e.usage.input_tokens, 3);
    let request = server.await.unwrap();
    let lower = request.to_ascii_lowercase();
    assert!(lower.starts_with("post /v1/embeddings"), "{request}");
    assert!(lower.contains("authorization: bearer sk-oa-test"));
    assert!(request.contains(r#""input":"hello there""#), "{request}");
}

#[tokio::test]
async fn ollama_embeds_over_http() {
    let body = r#"{"model":"nomic-embed-text","embeddings":[[0.1,0.2]],"prompt_eval_count":2}"#;
    let (base, server) = serve("200 OK", "application/json", body).await;
    let e = Ollama::new(reqwest::Client::new(), base)
        .embed("nomic-embed-text", "hi")
        .await
        .unwrap();
    assert_eq!(e.vector, [0.1, 0.2]);
    assert_eq!(e.usage.input_tokens, 2);
    let request = server.await.unwrap();
    assert!(request.starts_with("POST /api/embed "), "{request}");
    assert!(request.contains(r#""model":"nomic-embed-text""#));

    let (base, _server) = serve("200 OK", "application/json", r#"{"embeddings":[]}"#).await;
    let err = Ollama::new(reqwest::Client::new(), base)
        .embed("nomic-embed-text", "hi")
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "Ollama sent no embedding");
}

#[tokio::test]
async fn anthropic_says_it_has_no_embeddings() {
    let ai = ai_against("http://127.0.0.1:9");
    let (provider, model) = ai
        .resolve(Some(ProviderKind::Anthropic), "voyage-3")
        .unwrap();
    let err = provider.embed(&model, "hi").await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "Anthropic doesn't offer embeddings; pick OpenAI or Ollama as this node's provider"
    );
}

fn with_attachments() -> ChatRequest {
    ChatRequest::new(
        "m",
        vec![Message::user_with(
            "What's here?",
            vec![
                Part::Image {
                    media_type: "image/png".into(),
                    data: "iVBO".into(),
                },
                Part::Document {
                    media_type: "application/pdf".into(),
                    data: "JVBE".into(),
                    name: "report.pdf".into(),
                },
            ],
        )],
    )
}

#[test]
fn attachments_take_each_providers_shape() {
    let req = with_attachments();
    let a = crate::anthropic::body(&req);
    assert_eq!(
        a["messages"][0]["content"],
        json!([
            { "type": "text", "text": "What's here?" },
            { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "iVBO" } },
            { "type": "document", "source": { "type": "base64", "media_type": "application/pdf", "data": "JVBE" }, "title": "report.pdf" },
        ])
    );
    let o = crate::openai::body(&req, ProviderKind::Openai);
    assert_eq!(
        o["messages"][0]["content"],
        json!([
            { "type": "text", "text": "What's here?" },
            { "type": "image_url", "image_url": { "url": "data:image/png;base64,iVBO" } },
            { "type": "file", "file": { "filename": "report.pdf", "file_data": "data:application/pdf;base64,JVBE" } },
        ])
    );
    let mut images_only = req.clone();
    images_only.messages[0].parts.pop();
    let l = crate::ollama::body(&images_only, None);
    assert_eq!(
        l["messages"][0],
        json!({ "role": "user", "content": "What's here?", "images": ["iVBO"] })
    );
    // Plain messages keep the plain shape.
    let plain = crate::openai::body(&conversation(), ProviderKind::Openai);
    assert!(plain["messages"][1]["content"].is_string());
}

#[test]
fn unsupported_attachments_are_refused_with_what_would_work() {
    let req = with_attachments();
    assert!(req.check_attachments(ProviderKind::Anthropic).is_ok());
    assert!(req.check_attachments(ProviderKind::Openrouter).is_ok());
    let err = req.check_attachments(ProviderKind::Ollama).unwrap_err();
    assert!(
        err.to_string()
            .contains("Ollama can't read documents like report.pdf"),
        "{err}"
    );
    let tiff = ChatRequest::new(
        "m",
        vec![Message::user_with(
            "x",
            vec![Part::Image {
                media_type: "image/tiff".into(),
                data: "".into(),
            }],
        )],
    );
    let err = tiff.check_attachments(ProviderKind::Openai).unwrap_err();
    assert!(
        err.to_string().contains("use PNG, JPEG, GIF or WebP"),
        "{err}"
    );
}
