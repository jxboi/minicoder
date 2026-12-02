use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use flow_core::NodeDescriptor;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub use flow_core::run::Ports;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct NodeError(pub String);

impl NodeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// Something a node reports while it runs, before its outputs are ready.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeSignal {
    /// A chunk of streamed output (LLM tokens from M3 on).
    Token(String),
    /// A line for the node's log (e.g. `print` in a script).
    Log(String),
    /// Tokens one model call used.
    Usage {
        model: String,
        input_tokens: u64,
        output_tokens: u64,
    },
}

/// Runs a tool node with the given input and resolves with its output, or
/// with the error message if it failed.
pub type ToolCall = Arc<dyn Fn(Value) -> BoxFuture<'static, Result<Value, String>> + Send + Sync>;

/// A node wired to an Agent's tools port, which the agent may run.
#[derive(Clone)]
pub struct NodeTool {
    /// Unique among the agent's tools; `^[a-zA-Z0-9_-]{1,64}$`.
    pub name: String,
    pub description: String,
    pub call: ToolCall,
}

impl std::fmt::Debug for NodeTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeTool")
            .field("name", &self.name)
            .finish()
    }
}

/// What a running node can see besides its inputs and config.
#[derive(Clone)]
pub struct NodeContext {
    pub run_id: String,
    pub node_id: String,
    /// The run's input payload (what a Manual trigger emits).
    pub run_input: Value,
    /// Template scope: `input`, `nodes.<id>.output.<port>`, and inside a
    /// loop `item` and `index`.
    pub scope: Value,
    pub cancel: CancellationToken,
    /// For an Agent: the nodes it may call.
    pub tools: Vec<NodeTool>,
    /// The run's resolved secrets. Executors that resolve one through
    /// [`crate::Secrets`] add it here, and the engine masks it in events.
    pub redactor: crate::Redactor,
    signals: Arc<dyn Fn(NodeSignal) + Send + Sync>,
}

impl NodeContext {
    pub fn new(
        run_id: impl Into<String>,
        node_id: impl Into<String>,
        run_input: Value,
        scope: Value,
        cancel: CancellationToken,
        signals: Arc<dyn Fn(NodeSignal) + Send + Sync>,
    ) -> Self {
        Self {
            run_id: run_id.into(),
            node_id: node_id.into(),
            run_input,
            scope,
            cancel,
            tools: Vec::new(),
            redactor: crate::Redactor::default(),
            signals,
        }
    }

    pub fn with_redactor(mut self, redactor: crate::Redactor) -> Self {
        self.redactor = redactor;
        self
    }

    pub fn with_tools(mut self, tools: Vec<NodeTool>) -> Self {
        self.tools = tools;
        self
    }

    /// A context that drops signals; for tests and one-off evaluation.
    pub fn detached(scope: Value) -> Self {
        Self::new(
            "test",
            "node",
            Value::Null,
            scope,
            CancellationToken::new(),
            Arc::new(|_| {}),
        )
    }

    pub fn signal(&self, signal: NodeSignal) {
        (self.signals)(signal)
    }

    pub fn token(&self, text: impl Into<String>) {
        self.signal(NodeSignal::Token(text.into()))
    }

    pub fn log(&self, line: impl Into<String>) {
        self.signal(NodeSignal::Log(line.into()))
    }

    pub fn usage(&self, model: &str, input_tokens: u64, output_tokens: u64) {
        self.signal(NodeSignal::Usage {
            model: model.to_string(),
            input_tokens,
            output_tokens,
        })
    }
}

/// How the engine runs one node: a timeout per attempt and retries with
/// exponential backoff.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunPolicy {
    pub timeout: Option<Duration>,
    pub retries: u32,
    pub retry_delay: Duration,
}

impl Default for RunPolicy {
    fn default() -> Self {
        Self {
            timeout: Some(Duration::from_secs(300)),
            retries: 0,
            retry_delay: Duration::from_millis(250),
        }
    }
}

impl RunPolicy {
    /// The default policy, overridden by the config's `timeoutSeconds` and
    /// `retries` fields where a node has them.
    pub fn from_config(config: &Value) -> Self {
        let mut policy = Self::default();
        if let Some(s) = config["timeoutSeconds"].as_f64().filter(|s| *s > 0.0) {
            policy.timeout = Some(Duration::from_secs_f64(s));
        }
        if let Some(n) = config["retries"].as_u64() {
            policy.retries = n.min(10) as u32;
        }
        policy
    }
}

/// When a node with several incoming edges may start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// Once every upstream node has settled.
    All,
    /// As soon as any value arrives.
    Any,
}

/// Marks a node as a loop: the engine runs everything downstream of the
/// `each` port once per item of the list the node emits there, then emits
/// the per-item results on `done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapSpec {
    pub each: &'static str,
    pub done: &'static str,
    pub concurrency: usize,
}

/// One node type's behaviour. Implementations must be cancel-safe: the
/// engine drops the future on cancellation or timeout.
#[async_trait]
pub trait NodeExecutor: Send + Sync {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError>;

    fn policy(&self, config: &Value) -> RunPolicy {
        RunPolicy::from_config(config)
    }

    fn join(&self, _config: &Value) -> Join {
        Join::All
    }

    fn map(&self, _config: &Value) -> Option<MapSpec> {
        None
    }

    /// The output port whose targets are this node's tools: the engine
    /// doesn't schedule them, and hands them to the node as [`NodeTool`]s.
    fn tools_port(&self) -> Option<&'static str> {
        None
    }
}

struct Entry {
    descriptor: NodeDescriptor,
    executor: Option<Arc<dyn NodeExecutor>>,
}

/// Node types by kind: descriptors for every type, and executors for the
/// ones that can run.
#[derive(Default)]
pub struct Registry {
    entries: HashMap<String, Entry>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// The built-in catalog with every executor implemented so far. AI
    /// nodes have no keys here; see [`Registry::builtin_with`].
    pub fn builtin() -> Self {
        Self::with_deps(&crate::NodeDeps::offline())
    }

    /// The built-in catalog, with AI nodes talking to models through `ai`.
    pub fn builtin_with(ai: Arc<flow_ai::Ai>) -> Self {
        Self::with_deps(&crate::NodeDeps::new(ai))
    }

    /// The built-in catalog, with executors built from `deps`.
    pub fn with_deps(deps: &crate::NodeDeps) -> Self {
        let mut registry = Self::new();
        for builtin in crate::nodes::builtins() {
            let executor = Some((builtin.build)(deps));
            registry.entries.insert(
                builtin.descriptor.kind.clone(),
                Entry {
                    descriptor: builtin.descriptor,
                    executor,
                },
            );
        }
        registry
    }

    pub fn register(&mut self, descriptor: NodeDescriptor, executor: Arc<dyn NodeExecutor>) {
        self.entries.insert(
            descriptor.kind.clone(),
            Entry {
                descriptor,
                executor: Some(executor),
            },
        );
    }

    /// A kind shown in the palette that can't run yet: runs that use it
    /// fail validation. Every built-in kind runs today.
    pub fn register_planned(&mut self, descriptor: NodeDescriptor) {
        self.entries.insert(
            descriptor.kind.clone(),
            Entry {
                descriptor,
                executor: None,
            },
        );
    }

    pub fn describe(&self, kind: &str) -> Option<&NodeDescriptor> {
        self.entries.get(kind).map(|e| &e.descriptor)
    }

    pub fn executor(&self, kind: &str) -> Option<Arc<dyn NodeExecutor>> {
        self.entries.get(kind)?.executor.clone()
    }

    /// Kinds that have an executor, sorted.
    pub fn runnable_kinds(&self) -> Vec<&str> {
        let mut kinds: Vec<&str> = self
            .entries
            .iter()
            .filter(|(_, e)| e.executor.is_some())
            .map(|(k, _)| k.as_str())
            .collect();
        kinds.sort_unstable();
        kinds
    }
}
