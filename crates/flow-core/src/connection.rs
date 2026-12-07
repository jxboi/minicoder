//! Connections: named credentials that nodes reference instead of holding
//! secrets in their config. A connection's metadata (this type) is stored
//! with the workflows; its secret value lives in the OS keychain under the
//! connection's id and is only read inside executors.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How a connection's secret is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ConnectionKind {
    /// `Authorization: Bearer <secret>`.
    Bearer,
    /// `Authorization: Basic <base64 of the secret>`; the secret is
    /// `user:password`.
    Basic,
    /// `<header>: <secret>`, for APIs that take a key in their own header.
    Header,
    /// A Microsoft account signed in with delegated OAuth (**Connect
    /// Outlook**). The value is a renewable grant, not a header: only the
    /// mail steps use it, minting short-lived tokens from it, and nothing
    /// else may send it anywhere (docs/EMAIL-CONNECTOR-PLAN.md).
    Microsoft,
    /// A Google account signed in with delegated OAuth (**Connect Gmail**),
    /// like [`Self::Microsoft`]: a renewable grant only the Gmail steps use.
    Google,
    /// A Notion internal integration token (**Connect Notion**), checked
    /// with Notion when it's saved. Only Notion steps use it, and only
    /// with Notion's API; nothing else may send it anywhere
    /// (docs/NOTION-CONNECTOR-PLAN.md).
    Notion,
}

impl ConnectionKind {
    /// Whether the value belongs to one service's own steps (a mail
    /// sign-in, a Notion token), not a secret for HTTP requests, templates,
    /// MCP servers or plugins.
    pub fn signs_in(self) -> bool {
        matches!(self, Self::Microsoft | Self::Google | Self::Notion)
    }

    /// The service a [`signs_in`](Self::signs_in) connection is for, as
    /// messages name it.
    pub fn service(self) -> Option<&'static str> {
        match self {
            Self::Microsoft => Some("Outlook"),
            Self::Google => Some("Gmail"),
            Self::Notion => Some("Notion"),
            _ => None,
        }
    }

    /// The mail service a sign-in connection reads: `Outlook` or `Gmail`.
    pub fn mail_service(self) -> Option<&'static str> {
        match self {
            Self::Microsoft => Some("Outlook"),
            Self::Google => Some("Gmail"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Connection {
    pub id: String,
    /// What workflows reference: an HTTP node's `auth`, and
    /// `{{ secrets.<name> }}` in templates.
    pub name: String,
    pub kind: ConnectionKind,
    /// For [`ConnectionKind::Header`]: the header's name, e.g. `X-Api-Key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub header: Option<String>,
    /// Hosts this secret may be sent to: `api.github.com`, or
    /// `*.example.com` for any subdomain.
    pub host_allowlist: Vec<String>,
}

/// A connection as the UI sees it: never its value, only
/// whether one is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectionStatus {
    #[serde(flatten)]
    pub connection: Connection,
    pub has_value: bool,
    /// For a sign-in connection: the account it signed in as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account: Option<String>,
    /// For a sign-in connection: the permissions it was granted,
    /// space-separated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope: Option<String>,
    /// The workspace ID for a Notion connection explicitly enabled for approved writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub notion_write_workspace: Option<String>,
}

/// Whether `name` can be written as `secrets.<name>` in a template.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Connection {
    /// Whether this connection's secret may go to `host`. Ports are
    /// ignored; matching is case-insensitive.
    pub fn allows(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        self.host_allowlist.iter().any(|entry| {
            let entry = entry.trim().trim_end_matches('.').to_ascii_lowercase();
            match entry.strip_prefix("*.") {
                Some(suffix) => host
                    .strip_suffix(suffix)
                    .is_some_and(|rest| rest.ends_with('.') && rest.len() > 1),
                None => !entry.is_empty() && host == entry,
            }
        })
    }

    /// What's wrong with this connection, if anything.
    pub fn check(&self) -> Result<(), String> {
        if !valid_name(&self.name) {
            return Err(format!(
                "`{}` can't be a connection name: use letters, digits and `_`, starting with a letter",
                self.name
            ));
        }
        if self.kind == ConnectionKind::Header
            && self.header.as_deref().is_none_or(|h| {
                h.is_empty()
                    || !h
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
        {
            return Err("a header connection needs a valid header name".into());
        }
        let hosts: Vec<&str> = self
            .host_allowlist
            .iter()
            .map(|h| h.trim())
            .filter(|h| !h.is_empty())
            .collect();
        if hosts.is_empty() {
            return Err("list at least one host this connection may be sent to".into());
        }
        let valid_host = |h: &str| {
            let rest = h.strip_prefix("*.").unwrap_or(h);
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        };
        match hosts.iter().find(|h| !valid_host(h)) {
            Some(bad) => Err(format!(
                "`{bad}` isn't a host: write `api.example.com`, or `*.example.com` for its subdomains"
            )),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(hosts: &[&str]) -> Connection {
        Connection {
            id: "c1".into(),
            name: "github".into(),
            kind: ConnectionKind::Bearer,
            header: None,
            host_allowlist: hosts.iter().map(|h| h.to_string()).collect(),
        }
    }

    #[test]
    fn hosts_match_exactly_or_by_wildcard() {
        let c = conn(&["api.github.com", "*.example.com"]);
        assert!(c.allows("api.github.com"));
        assert!(c.allows("API.GitHub.com"));
        assert!(!c.allows("github.com"));
        assert!(!c.allows("api.github.com.evil.io"));
        assert!(c.allows("a.example.com"));
        assert!(c.allows("a.b.example.com"));
        assert!(!c.allows("example.com"));
        assert!(!c.allows("badexample.com"));
        assert!(!conn(&[]).allows("api.github.com"));
    }

    #[test]
    fn checks_names_headers_and_hosts() {
        assert!(conn(&["api.github.com"]).check().is_ok());
        assert!(conn(&[]).check().is_err());
        assert!(conn(&["https://api.github.com"]).check().is_err());
        assert!(conn(&["*"]).check().is_err());
        assert!(conn(&["api.*.com"]).check().is_err());
        let mut c = conn(&["x.io"]);
        c.name = "my-api".into();
        assert!(c.check().is_err());
        let mut c = conn(&["x.io"]);
        c.kind = ConnectionKind::Header;
        assert!(c.check().is_err());
        c.header = Some("X-Api-Key".into());
        assert!(c.check().is_ok());
    }
}
