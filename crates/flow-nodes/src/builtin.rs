//! How the built-in node types are put together: each node module pairs a
//! descriptor with the constructor for its executor, and [`NodeDeps`]
//! carries the services executors need.

use std::sync::Arc;

use flow_core::NodeDescriptor;

use crate::NodeExecutor;
use crate::schema::Spec;

/// The services built-in executors are constructed with. New services
/// (an HTTP client, a sandbox root, a notifier) go here, so adding one
/// doesn't change every constructor.
#[derive(Clone)]
pub struct NodeDeps {
    pub ai: Arc<flow_ai::Ai>,
    /// Where file nodes may read and write; nowhere by default.
    pub fs: crate::FsPolicy,
    /// Shows `output.notify` notifications; drops them by default.
    pub notifier: Arc<dyn crate::Notifier>,
    /// Connections and their values, for HTTP auth and `{{ secrets.* }}`.
    pub secrets: crate::Secrets,
    /// Loads and runs saved workflows for Call workflow nodes; none by
    /// default.
    pub workflows: Arc<dyn crate::WorkflowCaller>,
    /// Where `data.index` and `data.retrieve` keep embedded chunks; in
    /// memory by default.
    pub vectors: Arc<dyn crate::VectorStore>,
    /// Where `data.kv_get` and `data.kv_set` keep values between runs; in
    /// memory by default.
    pub kv: Arc<dyn crate::KvStore>,
    /// The MCP servers `ai.mcp_tools` and `data.mcp_call` use; none by
    /// default.
    pub mcp: Arc<dyn crate::McpServers>,
    /// Limits for `data.fetch_page`.
    pub fetch: crate::nodes::FetchLimits,
    /// Where `data.github_issues` reads from: the GitHub API, or a local
    /// stand-in (tests, demos).
    pub github_api: String,
    /// What published routines' last successful runs left: baselines for
    /// `data.github_issues`'s changes and sync state for
    /// `data.outlook_mail`'s catch-up. None by default.
    pub baselines: Arc<dyn crate::checkpoints::Checkpoints>,
    /// Where `data.outlook_mail` signs in and reads mail: Microsoft, or
    /// local stand-ins (tests, demos).
    pub microsoft: crate::oauth::Microsoft,
    /// Where `data.gmail_mail` signs in and reads mail: Google, or local
    /// stand-ins (tests, demos).
    pub google: crate::oauth::Google,
    /// Where `data.notion_query` reads Notion: its API, or a local
    /// stand-in (tests, demos).
    pub notion_api: String,
    pub notion_writes: Option<Arc<dyn crate::nodes::notion::write::Journal>>,
    pub notion_reader: Option<crate::nodes::notion::ReadToken>,
    /// Mini apps and events for `data.mini_app_summary`,
    /// `trigger.mini_app`, `output.mini_app_add` and
    /// `data.event_availability`; none by default.
    pub mini_apps: Arc<dyn crate::MiniAppData>,
}

impl NodeDeps {
    pub fn new(ai: Arc<flow_ai::Ai>) -> Self {
        Self {
            ai,
            fs: crate::FsPolicy::default(),
            notifier: Arc::new(crate::NoNotifier),
            secrets: crate::Secrets::none(),
            workflows: Arc::new(crate::NoWorkflows),
            vectors: Arc::new(crate::MemoryVectors::default()),
            kv: Arc::new(crate::MemoryKv::default()),
            mcp: Arc::new(crate::NoMcp),
            fetch: crate::nodes::FetchLimits::default(),
            github_api: crate::nodes::github::GITHUB_API.into(),
            baselines: Arc::new(crate::checkpoints::NoCheckpoints),
            microsoft: crate::oauth::Microsoft::default(),
            google: crate::oauth::Google::default(),
            notion_reader: None,
            notion_writes: None,
            notion_api: crate::nodes::notion::NOTION_API.into(),
            mini_apps: Arc::new(crate::NoMiniApps),
        }
    }

    pub fn with_mini_apps(mut self, mini_apps: Arc<dyn crate::MiniAppData>) -> Self {
        self.mini_apps = mini_apps;
        self
    }

    pub fn with_kv(mut self, kv: Arc<dyn crate::KvStore>) -> Self {
        self.kv = kv;
        self
    }

    pub fn with_mcp(mut self, mcp: Arc<dyn crate::McpServers>) -> Self {
        self.mcp = mcp;
        self
    }

    pub fn with_fetch(mut self, fetch: crate::nodes::FetchLimits) -> Self {
        self.fetch = fetch;
        self
    }

    pub fn with_baselines(mut self, baselines: Arc<dyn crate::checkpoints::Checkpoints>) -> Self {
        self.baselines = baselines;
        self
    }

    pub fn with_github_api(mut self, api: impl Into<String>) -> Self {
        self.github_api = api.into();
        self
    }

    pub fn with_microsoft(mut self, microsoft: crate::oauth::Microsoft) -> Self {
        self.microsoft = microsoft;
        self
    }

    pub fn with_google(mut self, google: crate::oauth::Google) -> Self {
        self.google = google;
        self
    }

    pub fn with_notion_api(mut self, api: impl Into<String>) -> Self {
        self.notion_api = api.into();
        self
    }

    pub fn with_fs(mut self, fs: crate::FsPolicy) -> Self {
        self.fs = fs;
        self
    }

    pub fn with_notifier(mut self, notifier: Arc<dyn crate::Notifier>) -> Self {
        self.notifier = notifier;
        self
    }

    pub fn with_secrets(mut self, secrets: crate::Secrets) -> Self {
        self.secrets = secrets;
        self
    }

    pub fn with_workflows(mut self, workflows: Arc<dyn crate::WorkflowCaller>) -> Self {
        self.workflows = workflows;
        self
    }

    pub fn with_vectors(mut self, vectors: Arc<dyn crate::VectorStore>) -> Self {
        self.vectors = vectors;
        self
    }

    /// No keys and no network for AI nodes.
    pub fn offline() -> Self {
        Self::new(Arc::new(flow_ai::Ai::offline()))
    }
}

type Build = fn(&NodeDeps) -> Arc<dyn NodeExecutor>;

/// One built-in node type: its descriptor, and how to build its executor.
/// (A kind that can't run yet goes in with [`crate::Registry::register_planned`].)
pub(crate) struct Builtin {
    pub descriptor: NodeDescriptor,
    pub build: Build,
}

impl Builtin {
    pub fn runs(spec: Spec, build: Build) -> Self {
        Self {
            descriptor: spec.build(),
            build,
        }
    }
}
