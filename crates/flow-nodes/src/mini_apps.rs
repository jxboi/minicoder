//! What nodes may read of mini apps (docs/MINI-APPS-PLAN.md, Phase 1c):
//! behind a trait, so this crate needn't know about the database. The app
//! answers from its store (`flow-app`'s `MiniApps`); tests and
//! [`crate::NodeDeps::new`] have none.

use async_trait::async_trait;
use serde_json::Value;

#[async_trait]
pub trait MiniAppData: Send + Sync {
    /// **Mini app summary**: the Overview's numbers for `app` (an id or a
    /// name), or with `event` (an id or a name) for that event across every
    /// mini app linked to it. What's wrong, in words, when neither is found.
    async fn summary(&self, app: &str, event: &str) -> Result<Value, String>;
}

/// No mini apps: outside the app (tests, plugins' own engines).
pub struct NoMiniApps;

#[async_trait]
impl MiniAppData for NoMiniApps {
    async fn summary(&self, _app: &str, _event: &str) -> Result<Value, String> {
        Err("mini apps need the app's database; run this workflow in MiniCoder".into())
    }
}
