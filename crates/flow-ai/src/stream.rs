//! Incremental decoders for streamed HTTP bodies: Server-Sent Events
//! (Anthropic, OpenAI) and newline-delimited JSON (Ollama). Chunks may split
//! anywhere, including inside a UTF-8 character.

use futures::StreamExt;
use serde_json::Value;

use crate::{AiError, ProviderKind};

/// Splits bytes into complete lines (without `\n` / `\r\n`).
#[derive(Default)]
pub struct LineDecoder {
    buf: Vec<u8>,
}

impl LineDecoder {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=i).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            lines.push(String::from_utf8_lossy(&line).into_owned());
        }
        lines
    }

    /// Whatever is left after the body ends without a final newline.
    pub fn finish(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.buf);
        let text = String::from_utf8_lossy(&rest).trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Parses `text/event-stream`: `event:` and `data:` fields, dispatched on a
/// blank line. Comments (`:`) and other fields are ignored.
#[derive(Default)]
pub struct SseDecoder {
    lines: LineDecoder,
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        let mut out = Vec::new();
        for line in self.lines.push(chunk) {
            self.line(line, &mut out);
        }
        out
    }

    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if let Some(line) = self.lines.finish() {
            self.line(line, &mut out);
        }
        self.dispatch(&mut out);
        out
    }

    fn line(&mut self, line: String, out: &mut Vec<SseEvent>) {
        if line.is_empty() {
            self.dispatch(out);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line.as_str(), ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
    }

    fn dispatch(&mut self, out: &mut Vec<SseEvent>) {
        if self.data.is_empty() {
            self.event = None;
            return;
        }
        out.push(SseEvent {
            event: self.event.take(),
            data: std::mem::take(&mut self.data).join("\n"),
        });
    }
}

/// Sends a JSON POST and checks the status. A non-2xx answer becomes an
/// [`AiError::Http`] carrying the provider's own error message.
pub(crate) async fn post(
    provider: &'static str,
    request: reqwest::RequestBuilder,
    body: &serde_json::Value,
) -> Result<reqwest::Response, AiError> {
    let response = request
        .json(body)
        .send()
        .await
        .map_err(|e| network(provider, e))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let text = response.text().await.unwrap_or_default();
    Err(AiError::Http {
        provider,
        status: status.as_u16(),
        message: error_message(provider, &text),
    })
}

/// Feeds the response body to `on_chunk` as it arrives.
pub(crate) async fn read_body(
    provider: &'static str,
    response: reqwest::Response,
    mut on_chunk: impl FnMut(&[u8]) -> Result<(), AiError>,
) -> Result<(), AiError> {
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        on_chunk(&chunk.map_err(|e| network(provider, e))?)?;
    }
    Ok(())
}

fn network(provider: &'static str, e: reqwest::Error) -> AiError {
    let mut message = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        message = format!("{message}: {s}");
        source = s.source();
    }
    AiError::Network { provider, message }
}

fn json_error_message(value: &Value) -> Option<&str> {
    value["error"]["message"]
        .as_str()
        .or_else(|| value["error"].as_str())
        .or_else(|| value["message"].as_str())
}

fn openrouter_error_detail(raw: &Value) -> Option<String> {
    let decoded = raw
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    let detail = decoded.as_ref().unwrap_or(raw);
    let message = json_error_message(detail)
        .or_else(|| detail.as_str())?
        .trim();
    (!message.is_empty()).then(|| message.chars().take(300).collect())
}

fn error_message(provider: &str, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body)
        && let Some(message) = json_error_message(&value)
    {
        if provider == ProviderKind::Openrouter.label()
            && message == "Provider returned error"
            && let Some(detail) = openrouter_error_detail(&value["error"]["metadata"]["raw"])
        {
            return detail;
        }
        return message.into();
    }
    let body = body.trim();
    if body.is_empty() {
        "no details".into()
    } else {
        body.chars().take(300).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_handles_arbitrary_chunking_and_multibyte_text() {
        let raw = "event: a\ndata: {\"t\":\"héllo 👋\"}\n\n: keep-alive\n\nevent: b\r\ndata: one\r\ndata: two\r\n\r\ndata: [DONE]";
        let bytes = raw.as_bytes();
        for size in 1..=bytes.len() {
            let mut d = SseDecoder::default();
            let mut events = Vec::new();
            for chunk in bytes.chunks(size) {
                events.extend(d.push(chunk));
            }
            events.extend(d.finish());
            assert_eq!(
                events,
                vec![
                    SseEvent {
                        event: Some("a".into()),
                        data: "{\"t\":\"héllo 👋\"}".into()
                    },
                    SseEvent {
                        event: Some("b".into()),
                        data: "one\ntwo".into()
                    },
                    SseEvent {
                        event: None,
                        data: "[DONE]".into()
                    },
                ],
                "chunk size {size}"
            );
        }
    }

    #[test]
    fn lines_split_on_newlines_and_keep_the_tail() {
        let mut d = LineDecoder::default();
        assert_eq!(d.push(b"{\"a\":1}\n{\"b\""), vec!["{\"a\":1}"]);
        assert_eq!(d.push(b":2}\r\n{\"c\":3}"), vec!["{\"b\":2}"]);
        assert_eq!(d.finish().as_deref(), Some("{\"c\":3}"));
    }

    #[test]
    fn error_messages_come_from_the_body() {
        assert_eq!(
            error_message(
                "Anthropic",
                r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#
            ),
            "invalid x-api-key"
        );
        assert_eq!(
            error_message("Ollama", r#"{"error":"model 'x' not found"}"#),
            "model 'x' not found"
        );
        assert_eq!(error_message("OpenAI", "Bad Gateway"), "Bad Gateway");
    }
}
