//! The Outlook send operation (docs/EMAIL-CONNECTOR-PLAN.md, Phase 5;
//! shared with docs/MINI-APPS-PLAN.md, Phase 3b).
//!
//! [`send`] makes **one** request to Graph for one message: a reply to an
//! inbound message ([`Kind::Reply`], `POST /me/messages/{id}/reply`) or a
//! new message ([`Kind::New`], `POST /me/sendMail`). It never retries by
//! itself: the caller's outbox row was written before the call and records
//! what [`Sent`] says.
//!
//! - It sends only with a connection whose grant includes `Mail.Send`
//!   (asked for only when the user ticks **Also send mail**), signed in as
//!   the account the email is bound to.
//! - The message goes to exactly the recipients given: no CC, BCC or
//!   attachments, at most [`MAX_RECIPIENTS`]. The subject is one line. A
//!   reply's body is plain text that's escaped into HTML ([`text_html`]); a
//!   new message's (mini apps' **Email the patron**) is simple Markdown
//!   ([`markdown_html`]), escaped the same way first, so nothing in either
//!   is markup that the text didn't ask for.
//! - [`Sent::Accepted`] means Graph took the message (`202`), not that it
//!   arrived. [`Sent::Uncertain`] means the request may have reached Graph
//!   but no answer came back; it must never be sent again by itself.
//!   [`Sent::Throttled`] and [`Sent::Refused`] mean nothing was sent.
//!
//! [`find_sent`] looks in Sent Items for a message an uncertain send may
//! have made, with the read access the connection already has.

use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{Value, json};

use super::graph_error;
use crate::nodes::mail::{enc, valid_id};
use crate::oauth::{Microsoft, Provider, SignInError};
use crate::secrets::{Redactor, Secrets};

/// The permission that sends mail.
pub const MAIL_SEND: &str = crate::oauth::MAIL_SEND;

/// The most recipients one message may have.
pub const MAX_RECIPIENTS: usize = 10;
/// The longest subject, in characters.
pub const MAX_SUBJECT: usize = 255;
/// The longest body, in bytes of plain text.
pub const MAX_BODY: usize = 64 * 1024;

const TIMEOUT: Duration = Duration::from_secs(30);

/// How long to wait when Graph throttles without saying.
const DEFAULT_RETRY: Duration = Duration::from_secs(60);

/// What a message is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A reply to the inbound message with this (immutable) Graph id.
    Reply { message_id: String },
    /// A new message.
    New,
}

/// One message to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub kind: Kind,
    /// `(name, address)`, exactly as addressed.
    pub to: Vec<(String, String)>,
    pub subject: String,
    /// Plain text.
    pub body: String,
}

/// What Graph said, as it's recorded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Answer {
    pub status: Option<u16>,
    /// Graph's `request-id` header.
    pub request_id: Option<String>,
    /// Graph's `Date` header.
    pub date: Option<String>,
}

/// What came of one send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// Graph took the message. Not proof that it arrived.
    Accepted(Answer),
    /// Nothing was sent: Graph asked to wait this long first.
    Throttled { answer: Answer, wait: Duration },
    /// Nothing was sent: the request was refused or never reached Graph.
    /// `reauthorize` when the user has to connect again.
    Refused {
        answer: Answer,
        message: String,
        reauthorize: bool,
    },
    /// The request may have reached Graph, but no answer was had. Never
    /// send it again by itself.
    Uncertain { answer: Answer, message: String },
}

/// Whether `address` is one plain mailbox address: no display name, no
/// list, nothing a header could be split on.
pub fn valid_address(address: &str) -> bool {
    let Some((local, domain)) = address.split_once('@') else {
        return false;
    };
    address.len() <= 254
        && !local.is_empty()
        && local.len() <= 64
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && address.chars().all(|c| {
            c.is_ascii_graphic()
                && !matches!(
                    c,
                    ',' | ';' | '<' | '>' | '"' | '(' | ')' | '[' | ']' | '\\'
                )
        })
}

/// Checks a message against the limits before anything is written or
/// sent.
pub fn check(m: &Outgoing) -> Result<(), String> {
    if let Kind::Reply { message_id } = &m.kind
        && !valid_id(message_id)
    {
        return Err("the message being answered has no usable id".into());
    }
    if m.to.is_empty() {
        return Err("add a recipient".into());
    }
    if m.to.len() > MAX_RECIPIENTS {
        return Err(format!("at most {MAX_RECIPIENTS} recipients"));
    }
    for (name, address) in &m.to {
        if !valid_address(address) {
            return Err(format!("`{address}` isn't an email address"));
        }
        if name.chars().any(char::is_control) || name.chars().count() > 200 {
            return Err(format!("the name for {address} can't be used"));
        }
    }
    if m.subject.chars().any(char::is_control) {
        return Err("the subject must be one line".into());
    }
    if m.subject.chars().count() > MAX_SUBJECT {
        return Err(format!(
            "the subject is longer than {MAX_SUBJECT} characters"
        ));
    }
    if m.body.trim().is_empty() {
        return Err("the message is empty".into());
    }
    if m.body.len() > MAX_BODY {
        return Err(format!("the message is longer than {} KB", MAX_BODY / 1024));
    }
    if m.body
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("the message has control characters in it".into());
    }
    Ok(())
}

/// Plain text as HTML: every character that means something in HTML is
/// escaped, and line breaks are kept.
pub fn text_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    out.push_str("<div style=\"white-space:pre-wrap\">");
    for line in text.replace("\r\n", "\n").split('\n').enumerate() {
        if line.0 > 0 {
            out.push_str("<br>");
        }
        for c in line.1.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                c => out.push(c),
            }
        }
    }
    out.push_str("</div>");
    out
}

fn escape_into(out: &mut String, c: char) {
    match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        '\'' => out.push_str("&#39;"),
        c => out.push(c),
    }
}

/// Characters [`markdown_escape`] puts a backslash before.
const MARKDOWN_MARKS: &[char] = &['\\', '*', '_', '[', ']', '`'];

/// `text` with its Markdown marks backslash-escaped, so [`markdown_html`]
/// shows it exactly as typed: what a patron typed is a value, never
/// formatting.
pub fn markdown_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if MARKDOWN_MARKS.contains(&c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// One line of simple Markdown as HTML: `**bold**`, `*italic*` or
/// `_italic_`, `[text](https://…)` links (http, https and mailto only) and
/// backslash escapes. Every other character is escaped.
fn inline_html(line: &str, out: &mut String) {
    let chars: Vec<char> = line.chars().collect();
    let (mut bold, mut italic) = (false, None::<char>);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\\' if next.is_some_and(|n| MARKDOWN_MARKS.contains(&n)) => {
                escape_into(out, next.unwrap_or_default());
                i += 2;
                continue;
            }
            '*' if next == Some('*')
                && (bold || chars[i + 2..].windows(2).any(|w| w == ['*', '*'])) =>
            {
                out.push_str(if bold { "</strong>" } else { "<strong>" });
                bold = !bold;
                i += 2;
                continue;
            }
            '*' | '_' if italic == Some(c) => {
                out.push_str("</em>");
                italic = None;
            }
            '*' | '_'
                if italic.is_none()
                    && next.is_some_and(|n| !n.is_whitespace())
                    && chars[i + 1..].contains(&c) =>
            {
                out.push_str("<em>");
                italic = Some(c);
            }
            '[' => {
                // [text](url) with a safe url, else the characters as typed.
                let close = chars[i..].iter().position(|&x| x == ']').map(|p| p + i);
                let link = close.and_then(|close| {
                    (chars.get(close + 1) == Some(&'(')).then_some(())?;
                    let end = chars[close..].iter().position(|&x| x == ')')? + close;
                    let url: String = chars[close + 2..end].iter().collect();
                    let safe = ["https://", "http://", "mailto:"]
                        .iter()
                        .any(|p| url.to_ascii_lowercase().starts_with(p))
                        && !url.chars().any(|c| c.is_whitespace() || c.is_control());
                    safe.then(|| (chars[i + 1..close].iter().collect::<String>(), url, end))
                });
                if let Some((text, url, end)) = link {
                    out.push_str("<a href=\"");
                    url.chars().for_each(|c| escape_into(out, c));
                    out.push_str("\">");
                    inline_html(&text, out);
                    out.push_str("</a>");
                    i = end + 1;
                    continue;
                }
                escape_into(out, c);
            }
            c => escape_into(out, c),
        }
        i += 1;
    }
    if italic.is_some() {
        out.push_str("</em>");
    }
    if bold {
        out.push_str("</strong>");
    }
}

/// Simple Markdown as HTML: paragraphs split by blank lines, line breaks
/// kept, `- ` or `* ` lines as a list, and [`inline_html`]'s marks. Every
/// character that means something in HTML is escaped first, so the text
/// (and any value filled into it) can't add markup of its own.
pub fn markdown_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    out.push_str("<div>");
    let text = text.replace("\r\n", "\n");
    for block in text
        .split("\n\n")
        .map(|b| b.trim_matches('\n'))
        .filter(|b| !b.trim().is_empty())
    {
        let lines: Vec<&str> = block.lines().collect();
        let item = |l: &str| {
            l.strip_prefix("- ")
                .or_else(|| l.strip_prefix("* "))
                .map(str::to_string)
        };
        if lines.iter().all(|l| item(l).is_some()) {
            out.push_str("<ul>");
            for l in &lines {
                out.push_str("<li>");
                inline_html(&item(l).unwrap_or_default(), &mut out);
                out.push_str("</li>");
            }
            out.push_str("</ul>");
            continue;
        }
        out.push_str("<p>");
        for (n, l) in lines.iter().enumerate() {
            if n > 0 {
                out.push_str("<br>");
            }
            inline_html(l, &mut out);
        }
        out.push_str("</p>");
    }
    out.push_str("</div>");
    out
}

/// The JSON body of the request for `m`.
pub fn payload(m: &Outgoing) -> Value {
    let content = match m.kind {
        Kind::Reply { .. } => text_html(&m.body),
        Kind::New => markdown_html(&m.body),
    };
    let message = json!({
        "subject": m.subject,
        "body": { "contentType": "HTML", "content": content },
        "toRecipients": m.to.iter().map(|(name, address)| json!({
            "emailAddress": { "name": name, "address": address }
        })).collect::<Vec<_>>(),
    });
    match m.kind {
        Kind::Reply { .. } => json!({ "message": message }),
        Kind::New => json!({ "message": message, "saveToSentItems": true }),
    }
}

fn header(r: &reqwest::Response, name: &str) -> Option<String> {
    r.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.chars().take(200).collect())
}

/// The connection signed in as `account` with `Mail.Send`, and a token.
async fn session(
    ms: &Microsoft,
    secrets: &Secrets,
    connection: &str,
    account: &str,
    redactor: &Redactor,
    refused: Option<&str>,
) -> Result<crate::oauth::Session, Sent> {
    let got = match refused {
        None => ms.access_token(secrets, connection, redactor).await,
        Some(old) => ms.renew(secrets, connection, redactor, old).await,
    };
    let session = got.map_err(|e| Sent::Refused {
        answer: Answer::default(),
        reauthorize: matches!(e, SignInError::Reauthorize { .. }),
        message: e.to_string(),
    })?;
    if !session.grant.account.eq_ignore_ascii_case(account) {
        return Err(Sent::Refused {
            answer: Answer::default(),
            reauthorize: false,
            message: format!(
                "connection `{connection}` now signs in as {}, not {account}; nothing was sent",
                session.grant.account
            ),
        });
    }
    if !session.grant.has_scope(MAIL_SEND) {
        return Err(Sent::Refused {
            answer: Answer::default(),
            reauthorize: true,
            message: format!(
                "connection `{connection}` may not send mail; reconnect it with Also send mail in Settings → Connections"
            ),
        });
    }
    Ok(session)
}

/// Sends `m` as `account` with connection `connection`: one request,
/// never repeated (a refused token is renewed and tried once more, since
/// Graph sends nothing with a token it refuses).
pub async fn send(
    ms: &Microsoft,
    secrets: &Secrets,
    connection: &str,
    account: &str,
    m: &Outgoing,
    redactor: &Redactor,
) -> Sent {
    if let Err(message) = check(m) {
        return Sent::Refused {
            answer: Answer::default(),
            message,
            reauthorize: false,
        };
    }
    let base = ms.graph.trim_end_matches('/');
    let url = match &m.kind {
        Kind::Reply { message_id } => format!("{base}/me/messages/{}/reply", enc(message_id)),
        Kind::New => format!("{base}/me/sendMail"),
    };
    let body = payload(m).to_string();
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return Sent::Refused {
                answer: Answer::default(),
                message: format!("couldn't make a request: {e}"),
                reauthorize: false,
            };
        }
    };
    let mut refused: Option<String> = None;
    for _ in 0..2 {
        let session = match session(
            ms,
            secrets,
            connection,
            account,
            redactor,
            refused.as_deref(),
        )
        .await
        {
            Ok(s) => s,
            Err(sent) => return sent,
        };
        let response = client
            .post(&url)
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, format!("Bearer {}", session.token))
            .timeout(TIMEOUT)
            .body(body.clone())
            .send()
            .await;
        let response = match response {
            Ok(r) => r,
            // Never connected: nothing reached Graph.
            Err(e) if e.is_connect() => {
                return Sent::Refused {
                    answer: Answer::default(),
                    message: format!(
                        "Outlook couldn't be reached, so nothing was sent: {}",
                        e.without_url()
                    ),
                    reauthorize: false,
                };
            }
            Err(e) => {
                return Sent::Uncertain {
                    answer: Answer::default(),
                    message: format!(
                        "Outlook didn't answer ({}), so it may or may not have been sent",
                        e.without_url()
                    ),
                };
            }
        };
        let status = response.status();
        let answer = Answer {
            status: Some(status.as_u16()),
            request_id: header(&response, "request-id"),
            date: header(&response, "date"),
        };
        let wait = header(&response, "retry-after")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        if status.is_success() {
            return Sent::Accepted(answer);
        }
        let text = response.text().await.unwrap_or_default();
        match status.as_u16() {
            401 if refused.is_none() => {
                refused = Some(session.token.clone());
                continue;
            }
            401 => {
                return Sent::Refused {
                    answer,
                    message: graph_error(status, &text),
                    reauthorize: true,
                };
            }
            429 => {
                return Sent::Throttled {
                    answer,
                    wait: wait.unwrap_or(DEFAULT_RETRY),
                };
            }
            503 if wait.is_some() => {
                return Sent::Throttled {
                    answer,
                    wait: wait.unwrap_or(DEFAULT_RETRY),
                };
            }
            400..=499 => {
                return Sent::Refused {
                    answer,
                    message: graph_error(status, &text),
                    reauthorize: false,
                };
            }
            _ => {
                return Sent::Uncertain {
                    answer,
                    message: format!(
                        "{}; it may or may not have been sent",
                        graph_error(status, &text)
                    ),
                };
            }
        }
    }
    Sent::Refused {
        answer: Answer::default(),
        message: "Microsoft refused the sign-in twice; nothing was sent".into(),
        reauthorize: true,
    }
}

/// A message found in Sent Items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// When Outlook says it was sent.
    pub sent: String,
    pub link: Option<String>,
}

/// Looks in Sent Items for `m`, sent at or after `since` (RFC 3339): the
/// same subject to the same recipients. `Ok(None)` if it isn't there.
pub async fn find_sent(
    ms: &Microsoft,
    secrets: &Secrets,
    connection: &str,
    m: &Outgoing,
    since: &str,
    redactor: &Redactor,
) -> Result<Option<Found>, String> {
    let session = ms
        .access_token(secrets, connection, redactor)
        .await
        .map_err(|e| e.to_string())?;
    let base = ms.graph.trim_end_matches('/');
    let url = format!(
        "{base}/me/mailFolders/sentitems/messages?$filter={}&$orderby={}&$top=50&$select=id,subject,toRecipients,sentDateTime,webLink",
        enc(&format!("sentDateTime ge {since}")),
        enc("sentDateTime desc"),
    );
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?
        .get(&url)
        .header(ACCEPT, "application/json")
        .header(AUTHORIZATION, format!("Bearer {}", session.token))
        .header("prefer", "IdType=\"ImmutableId\"")
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Outlook couldn't be reached: {}", e.without_url()))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(graph_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let mut wanted: Vec<String> = m.to.iter().map(|(_, a)| a.to_ascii_lowercase()).collect();
    wanted.sort();
    let subject = m.subject.trim();
    Ok(v["value"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| {
            let mut to: Vec<String> = item["toRecipients"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["emailAddress"]["address"].as_str())
                .map(str::to_ascii_lowercase)
                .collect();
            to.sort();
            to == wanted
                && item["subject"]
                    .as_str()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case(subject))
        })
        .map(|item| Found {
            sent: item["sentDateTime"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            link: item["webLink"]
                .as_str()
                .and_then(crate::nodes::mail::safe_link),
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(body: &str) -> Outgoing {
        Outgoing {
            kind: Kind::Reply {
                message_id: "AAMk-1".into(),
            },
            to: vec![("Acme".into(), "acme@acme.test".into())],
            subject: "Re: Export fix".into(),
            body: body.into(),
        }
    }

    #[test]
    fn text_is_escaped_into_html() {
        assert_eq!(
            text_html("<b>Hi</b> & \"you\"\nit's <script>x</script>"),
            "<div style=\"white-space:pre-wrap\">&lt;b&gt;Hi&lt;/b&gt; &amp; &quot;you&quot;<br>it&#39;s &lt;script&gt;x&lt;/script&gt;</div>"
        );
        let p = payload(&reply("<img src=x onerror=alert(1)>"));
        let html = p["message"]["body"]["content"].as_str().unwrap();
        assert!(!html.contains("<img"));
        assert_eq!(p["message"]["toRecipients"].as_array().unwrap().len(), 1);
        assert!(p.get("saveToSentItems").is_none());
        assert!(p["message"].get("ccRecipients").is_none());
        assert!(p["message"].get("bccRecipients").is_none());
    }

    #[test]
    fn markdown_is_simple_and_escaped() {
        let html = markdown_html(
            "Hi **Ada**, see *you* there.\n\n- one\n- [map](https://example.test/a?b=1&c=2)\n\n<script>x</script> [bad](javascript:alert(1)) 2 * 3",
        );
        assert_eq!(
            html,
            "<div><p>Hi <strong>Ada</strong>, see <em>you</em> there.</p><ul><li>one</li><li><a href=\"https://example.test/a?b=1&amp;c=2\">map</a></li></ul><p>&lt;script&gt;x&lt;/script&gt; [bad](javascript:alert(1)) 2 * 3</p></div>"
        );
        let name = markdown_escape("<b>**Bo**</b> [x](https://e.test) a_b \\");
        let html = markdown_html(&format!("Dear {name},"));
        assert_eq!(
            html,
            "<div><p>Dear &lt;b&gt;**Bo**&lt;/b&gt; [x](https://e.test) a_b \\,</p></div>"
        );
        let new = Outgoing {
            kind: Kind::New,
            to: vec![("".into(), "ada@example.test".into())],
            subject: "Hi".into(),
            body: "**x** <i>".into(),
        };
        let p = payload(&new);
        assert_eq!(
            p["message"]["body"]["content"],
            "<div><p><strong>x</strong> &lt;i&gt;</p></div>"
        );
        assert_eq!(p["saveToSentItems"], true);
    }

    #[test]
    fn limits_are_checked() {
        assert!(check(&reply("Thursday.")).is_ok());
        assert!(check(&reply("   ")).is_err());
        assert!(check(&reply(&"x".repeat(MAX_BODY + 1))).is_err());
        let mut m = reply("x");
        m.subject = "Re: a\r\nBcc: someone@else.test".into();
        assert!(check(&m).is_err());
        let mut m = reply("x");
        m.to = vec![("A".into(), "a@acme.test, b@acme.test".into())];
        assert!(check(&m).is_err());
        let mut m = reply("x");
        m.to = (0..=MAX_RECIPIENTS)
            .map(|i| (String::new(), format!("p{i}@acme.test")))
            .collect();
        assert!(check(&m).is_err());
        let mut m = reply("x");
        m.kind = Kind::Reply {
            message_id: "../me/sendMail".into(),
        };
        assert!(check(&m).is_err());
        for bad in [
            "",
            "a",
            "a@b",
            "@b.test",
            "a@.test",
            "a b@c.test",
            "<a@b.test>",
        ] {
            assert!(!valid_address(bad), "{bad}");
        }
        assert!(valid_address("dana.lee+rsvp@acme.test"));
    }
}
