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
        return "no details".into();
    }
    if looks_like_html(body) {
        return html_summary(body).unwrap_or_else(|| "an error page with no details".into());
    }
    body.chars().take(300).collect()
}

/// Proxies and servers in front of a model often answer with an HTML page.
fn looks_like_html(body: &str) -> bool {
    let head: String = body
        .chars()
        .take(200)
        .collect::<String>()
        .to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html") || head.contains("<body")
}

/// The point of an HTML error page, in one line: its `Message:` line (the
/// layout Python's and many proxies' error pages use), else its first
/// heading or title.
fn html_summary(body: &str) -> Option<String> {
    let text = html_text(body);
    let found = text
        .iter()
        .find_map(|line| line.strip_prefix("Message:").map(str::trim))
        .or_else(|| text.iter().map(String::as_str).find(|l| !is_boilerplate(l)))?;
    let line: String = found.chars().take(200).collect();
    (!line.is_empty()).then_some(line)
}

fn is_boilerplate(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l == "error response" || l.starts_with("error code") || l.chars().all(|c| !c.is_alphabetic())
}

/// The text of each block element, without tags, scripts or styles.
fn html_text(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    let mut rest = body;
    let mut skip: Option<&str> = None;
    while let Some(open) = rest.find('<') {
        if skip.is_none() {
            line.push_str(&rest[..open]);
        }
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let tag = rest[open + 1..open + close].trim().to_ascii_lowercase();
        let name = tag
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        match skip {
            Some(s) if tag.starts_with('/') && name == s => skip = None,
            Some(_) => {}
            None if name == "script" || name == "style" => {
                skip = Some(if name == "script" { "script" } else { "style" })
            }
            None => {
                if matches!(
                    name,
                    "p" | "br"
                        | "div"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "title"
                        | "li"
                        | "tr"
                        | "pre"
                        | "head"
                        | "body"
                ) {
                    flush(&mut line, &mut out);
                }
            }
        }
        rest = &rest[open + close + 1..];
    }
    if skip.is_none() {
        line.push_str(rest);
    }
    flush(&mut line, &mut out);
    out
}

fn flush(line: &mut String, out: &mut Vec<String>) {
    let text = decode_entities(&line.split_whitespace().collect::<Vec<_>>().join(" "));
    if !text.is_empty() {
        out.push(text);
    }
    line.clear();
}

fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_html_error_page_becomes_its_message() {
        let page = r#"<!DOCTYPE HTML>
<html lang="en">
    <head>
        <meta charset="utf-8">
        <title>Error response</title>
    </head>
    <body>
        <h1>Error response</h1>
        <p>Error code: 503</p>
        <p>Message: Synthetic provider unavailable.</p>
        <p>Error code explanation: 503 - The server cannot process the request due to a high load</p>
    </body>
</html>"#;
        assert_eq!(
            error_message("Ollama", page),
            "Synthetic provider unavailable."
        );
        let nginx = "<html>\r\n<head><title>502 Bad Gateway</title></head>\r\n<body>\r\n<center><h1>502 Bad Gateway</h1></center>\r\n<hr><center>nginx</center>\r\n</body>\r\n</html>";
        assert_eq!(error_message("Ollama", nginx), "502 Bad Gateway");
        let scripted = "<html><head><style>p{color:red}</style><script>var x = '<p>';</script></head><body><p>Upstream &amp; proxy down</p></body></html>";
        assert_eq!(error_message("Ollama", scripted), "Upstream & proxy down");
        assert_eq!(
            error_message("Ollama", "<html><body></body></html>"),
            "an error page with no details"
        );
    }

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
