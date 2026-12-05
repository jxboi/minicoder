//! Secrets: connection values that executors read from the keychain while
//! they run, and the [`Redactor`] that keeps those values out of everything
//! a run reports.
//!
//! A workflow never holds a secret. It names a connection (an HTTP node's
//! `auth`, or `{{ secrets.<name> }}` in a template), and the executor
//! resolves it through [`Secrets`]. Every value resolved that way is added
//! to the run's [`Redactor`], which the engine applies to each event before
//! it is streamed or recorded.

use std::fmt;
use std::sync::{Arc, Mutex, RwLock};

use flow_ai::{MemoryKeys, SecretStore};
use flow_core::Connection;
use minijinja::value::{Object, Serde};
use minijinja::{Value as Jinja, context};
use serde_json::Value;

use crate::NodeError;
use crate::template;

/// What a resolved secret is replaced with in events and traces.
pub const MASK: &str = "••••••";

/// The secret values a run has resolved so far; shared by every node of
/// the run, and applied to every event it emits.
#[derive(Clone, Default)]
pub struct Redactor(Arc<RwLock<Vec<String>>>);

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.0.read().map(|v| v.len()).unwrap_or_default();
        write!(f, "Redactor({n} secrets)")
    }
}

impl Redactor {
    /// Masks `secret` from now on, along with its JSON-escaped form.
    pub fn add(&self, secret: &str) {
        if secret.is_empty() {
            return;
        }
        let quoted = serde_json::to_string(secret).unwrap_or_default();
        let escaped = quoted.get(1..quoted.len() - 1).unwrap_or_default();
        let mut all = self.0.write().unwrap_or_else(|e| e.into_inner());
        for s in [secret, escaped] {
            if !s.is_empty() && !all.iter().any(|known| known == s) {
                all.push(s.to_string());
            }
        }
        // Longest first, so a secret that contains another is masked whole.
        all.sort_by_key(|s| std::cmp::Reverse(s.len()));
    }

    pub fn is_empty(&self) -> bool {
        self.0.read().map(|v| v.is_empty()).unwrap_or(true)
    }

    /// `text` with every known secret masked.
    pub fn mask(&self, text: &str) -> String {
        let all = self.0.read().unwrap_or_else(|e| e.into_inner());
        let mut out = text.to_string();
        for secret in all.iter() {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), MASK);
            }
        }
        out
    }

    /// Masks `text` in place.
    pub fn mask_string(&self, text: &mut String) {
        if !self.is_empty() {
            *text = self.mask(text);
        }
    }

    /// Masks every string in `value`, object keys included.
    pub fn mask_value(&self, value: &mut Value) {
        if self.is_empty() {
            return;
        }
        match value {
            Value::String(s) => *s = self.mask(s),
            Value::Array(items) => items.iter_mut().for_each(|v| self.mask_value(v)),
            Value::Object(map) => self.mask_map(map),
            _ => {}
        }
    }

    /// Masks every string in a map of values (e.g. a node's ports).
    pub fn mask_map(&self, map: &mut serde_json::Map<String, Value>) {
        if self.is_empty() {
            return;
        }
        let entries = std::mem::take(map);
        for (key, mut v) in entries {
            self.mask_value(&mut v);
            map.insert(self.mask(&key), v);
        }
    }
}

/// Where connections are looked up by name. The app reads them from the
/// store; tests use a list.
pub trait ConnectionBook: Send + Sync {
    fn find(&self, name: &str) -> Result<Option<Connection>, String>;
}

impl ConnectionBook for Vec<Connection> {
    fn find(&self, name: &str) -> Result<Option<Connection>, String> {
        Ok(self.iter().find(|c| c.name == name).cloned())
    }
}

/// Connections and their values, for executors.
#[derive(Clone)]
pub struct Secrets {
    book: Arc<dyn ConnectionBook>,
    store: Arc<dyn SecretStore>,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secrets")
    }
}

/// A connection and its value.
pub struct Resolved {
    pub connection: Connection,
    pub value: String,
}

impl Secrets {
    pub fn new(book: Arc<dyn ConnectionBook>, store: Arc<dyn SecretStore>) -> Self {
        Self { book, store }
    }

    /// No connections at all.
    pub fn none() -> Self {
        Self::new(Arc::new(Vec::new()), Arc::new(MemoryKeys::default()))
    }

    /// A connection's metadata. Doesn't touch its value.
    pub fn connection(&self, name: &str) -> Result<Connection, NodeError> {
        self.book
            .find(name)
            .map_err(|e| NodeError(format!("couldn't read connection `{name}`: {e}")))?
            .ok_or_else(|| {
                NodeError(format!(
                    "there's no connection named `{name}`; add it in Settings → Connections"
                ))
            })
    }

    /// A connection and its value. The value is added to `redactor` before
    /// it is returned, so nothing the caller emits afterwards can leak it.
    pub fn resolve(&self, name: &str, redactor: &Redactor) -> Result<Resolved, NodeError> {
        let connection = self.connection(name)?;
        if let Some(service) = connection.kind.service() {
            // A sign-in grant only ever goes out as a short-lived token,
            // through the mail steps (`crate::oauth`); a Notion token only
            // through Notion steps (`crate::nodes::notion`).
            return Err(NodeError(format!(
                "connection `{name}` is a {service} connection; only {service} steps can use it"
            )));
        }
        let value = self
            .store
            .get_secret(&connection.id)
            .map_err(|e| NodeError(format!("couldn't read connection `{name}`: {e}")))?
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                NodeError(format!(
                    "connection `{name}` has no value saved; set it in Settings → Connections"
                ))
            })?;
        redactor.add(&value);
        Ok(Resolved { connection, value })
    }
}

impl Secrets {
    /// A connection's stored value by id, if any. For [`crate::oauth`],
    /// which keeps sign-in grants out of [`Secrets::resolve`].
    pub(crate) fn value(&self, id: &str) -> Result<Option<String>, NodeError> {
        self.store
            .get_secret(id)
            .map(|v| v.filter(|v| !v.is_empty()))
            .map_err(|e| NodeError(e.to_string()))
    }

    /// Replaces a connection's stored value (a renewed sign-in grant).
    pub(crate) fn save_value(&self, id: &str, value: &str) -> Result<(), String> {
        self.store.set_secret(id, value).map_err(|e| e.to_string())
    }
}

/// Renders templates that may use `{{ secrets.<name> }}`, and remembers
/// which connections they used so the caller can check where the values
/// are about to be sent. Lives for one execution.
#[derive(Clone)]
pub struct SecretTemplates(Arc<Lookup>);

struct Lookup {
    secrets: Secrets,
    redactor: Redactor,
    used: Mutex<Vec<Connection>>,
    error: Mutex<Option<NodeError>>,
}

impl fmt::Debug for Lookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Templates that print `secrets` itself see this, never a value.
        f.write_str("<secrets>")
    }
}

impl Object for Lookup {
    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<secrets>")
    }

    fn get_value(self: &Arc<Self>, key: &Jinja) -> Option<Jinja> {
        let name = key.as_str()?;
        match self.secrets.resolve(name, &self.redactor) {
            Ok(resolved) => {
                let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
                if !used.iter().any(|c| c.id == resolved.connection.id) {
                    used.push(resolved.connection);
                }
                Some(Jinja::from(resolved.value))
            }
            Err(e) => {
                *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                None
            }
        }
    }
}

impl SecretTemplates {
    pub fn new(secrets: Secrets, redactor: Redactor) -> Self {
        Self(Arc::new(Lookup {
            secrets,
            redactor,
            used: Mutex::new(Vec::new()),
            error: Mutex::new(None),
        }))
    }

    /// [`template::render`], with `secrets` in scope.
    pub fn render(&self, text: &str, scope: &Value) -> Result<String, NodeError> {
        if !text.contains("secrets") {
            return template::render(text, scope);
        }
        let ctx = context! {
            secrets => Jinja::from_dyn_object(self.0.clone()),
            ..Jinja::from(Serde(scope))
        };
        template::render_value(text, ctx).map_err(|e| {
            self.0
                .error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .unwrap_or(e)
        })
    }

    /// The connections rendered so far.
    pub fn used(&self) -> Vec<Connection> {
        self.0
            .used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// The HTTP header that sends `value` for `connection`: its name and value.
/// For a Basic connection the encoded value is masked by `redactor` too.
pub fn auth_header(connection: &Connection, value: &str, redactor: &Redactor) -> (String, String) {
    match connection.kind {
        flow_core::ConnectionKind::Bearer => ("Authorization".into(), format!("Bearer {value}")),
        flow_core::ConnectionKind::Basic => {
            let encoded = crate::nodes::http::base64(value.as_bytes());
            redactor.add(&encoded);
            ("Authorization".into(), format!("Basic {encoded}"))
        }
        flow_core::ConnectionKind::Header => (
            connection.header.clone().unwrap_or_default(),
            value.to_string(),
        ),
        // Never resolved (see `Secrets::resolve`): a sign-in grant isn't a
        // header value, so nothing is sent.
        flow_core::ConnectionKind::Microsoft
        | flow_core::ConnectionKind::Google
        | flow_core::ConnectionKind::Notion => ("Authorization".into(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_core::ConnectionKind;
    use serde_json::json;

    pub(crate) fn github() -> Secrets {
        Secrets::new(
            Arc::new(vec![Connection {
                id: "c-gh".into(),
                name: "github".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["api.github.com".into()],
            }]),
            Arc::new(MemoryKeys::default().with_secret("c-gh", "ghp_s3cret\"x")),
        )
    }

    #[test]
    fn templates_resolve_secrets_and_register_them() {
        let redactor = Redactor::default();
        let t = SecretTemplates::new(github(), redactor.clone());
        let scope = json!({ "input": { "repo": "flow" } });
        assert_eq!(
            t.render("token {{ secrets.github }} for {{ input.repo }}", &scope)
                .unwrap(),
            "token ghp_s3cret\"x for flow"
        );
        assert_eq!(t.used()[0].name, "github");
        assert_eq!(redactor.mask("a ghp_s3cret\"x b"), format!("a {MASK} b"));
        // The JSON-escaped form too, as it appears inside a JSON string.
        assert_eq!(
            redactor.mask(r#"{"t":"ghp_s3cret\"x"}"#),
            format!(r#"{{"t":"{MASK}"}}"#)
        );
        let mut v = json!({ "ghp_s3cret\"x": ["x ghp_s3cret\"x"] });
        redactor.mask_value(&mut v);
        assert_eq!(v, json!({ MASK: [format!("x {MASK}")] }));
    }

    #[test]
    fn unknown_or_empty_connections_fail_clearly() {
        let t = SecretTemplates::new(github(), Redactor::default());
        let err = t.render("{{ secrets.gitlab }}", &json!({})).unwrap_err();
        assert!(err.0.contains("no connection named `gitlab`"), "{err}");

        let empty = Secrets::new(
            Arc::new(vec![Connection {
                id: "c".into(),
                name: "x".into(),
                kind: ConnectionKind::Bearer,
                header: None,
                host_allowlist: vec!["x.io".into()],
            }]),
            Arc::new(MemoryKeys::default()),
        );
        let t = SecretTemplates::new(empty, Redactor::default());
        let err = t.render("{{ secrets.x }}", &json!({})).unwrap_err();
        assert!(err.0.contains("no value saved"), "{err}");
        // Printing the whole object never reveals anything.
        assert_eq!(
            SecretTemplates::new(github(), Redactor::default())
                .render("{{ secrets }}", &json!({}))
                .unwrap(),
            "<secrets>"
        );
    }
}
