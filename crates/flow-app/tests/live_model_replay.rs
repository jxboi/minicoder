//! Replays checked-in OpenRouter replies through the normal issue workflows.

mod common;
#[path = "common/github.rs"]
mod github;
#[path = "common/live_models/mod.rs"]
mod support;

use std::collections::VecDeque;
use std::fs;
use std::sync::{Arc, Mutex};

use flow_ai::{
    AiError, ChatRequest, ChatResponse, Message, OnDelta, Part, Provider, ProviderKind, Role,
    StopReason, Usage,
};
use support::{Case, Fixture, Reply};

struct Replay(Mutex<VecDeque<Reply>>);

#[async_trait::async_trait]
impl Provider for Replay {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Openrouter
    }

    async fn chat(&self, req: &ChatRequest, _: OnDelta<'_>) -> Result<ChatResponse, AiError> {
        let mut replies = self.0.lock().unwrap();
        let reply = replies.front().ok_or_else(|| {
            AiError::Protocol(
                "workflow made another model request; re-record with pnpm live:check -- --record"
                    .into(),
            )
        })?;
        if reply.prompt_sha256 != support::prompt_hash(req) {
            return Err(AiError::Protocol(
                "recorded prompt changed; re-record with pnpm live:check -- --record".into(),
            ));
        }
        let reply = replies.pop_front().unwrap();
        Ok(ChatResponse {
            usage: Usage {
                input_tokens: reply.input_tokens,
                output_tokens: reply.output_tokens,
            },
            cost: Some(reply.cost),
            message: Message {
                role: Role::Assistant,
                parts: vec![Part::Text(reply.text)],
            },
            stop: StopReason::EndTurn,
        })
    }
}

#[tokio::test]
async fn summary_replays_a_live_reply() {
    replay(Case::Summary).await;
}

#[tokio::test]
async fn labels_replay_a_live_reply() {
    replay(Case::Labels).await;
}

async fn replay(case: Case) {
    let path = case.fixture();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && Case::ALL.iter().all(|case| !case.fixture().exists()) =>
        {
            println!("skipped: no live replies recorded; run pnpm live:check -- --record");
            return;
        }
        Err(e) => panic!(
            "couldn't read {}: {e}. Re-record with pnpm live:check -- --record",
            path.display()
        ),
    };
    let fixture: Fixture = serde_json::from_slice(&bytes).unwrap();
    let provider = Arc::new(Replay(Mutex::new(fixture.replies.clone().into())));
    let result = support::run(case, &fixture.model, provider.clone())
        .await
        .unwrap();
    assert!(
        provider.0.lock().unwrap().is_empty(),
        "workflow used fewer requests; re-record with pnpm live:check -- --record"
    );
    assert!(matches!(case, Case::Summary) || !result.agreement.is_empty());
    support::check_reply(
        case,
        fixture.replies.last().expect("fixture has no replies"),
    )
    .unwrap();
    support::check_accounting(&fixture.model, &result, &fixture.replies).unwrap();
}

#[tokio::test]
async fn a_changed_prompt_requires_a_new_recording() {
    let request = ChatRequest::new(
        "anthropic/claude-sonnet-5.5",
        vec![Message::user("original")],
    );
    let reply = Reply {
        prompt_sha256: support::prompt_hash(&request),
        text: r#"{"items":[]}"#.into(),
        input_tokens: 10,
        output_tokens: 4,
        cost: 0.00006,
    };
    let replay = Replay(Mutex::new(VecDeque::from([reply.clone()])));
    let changed = ChatRequest {
        system: Some("new instructions".into()),
        ..request.clone()
    };
    let err = replay.chat(&changed, &|_| {}).await.unwrap_err();
    assert!(
        err.to_string()
            .contains("re-record with pnpm live:check -- --record")
    );

    let response = replay.chat(&request, &|_| {}).await.unwrap();
    assert_eq!(response.text(), reply.text);
    assert_eq!(response.cost, Some(reply.cost));
}
