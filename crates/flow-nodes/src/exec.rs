use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use flow_core::NodeDescriptor;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// Values by port id. Inputs that take several edges hold an array of the
/// values that arrived, in edge order.
pub type Ports = serde_json::Map<String, Value>;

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
            signals,
        }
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

    /// The built-in catalog with every executor implemented so far.
    pub fn builtin() -> Self {
        let mut registry = Self::new();
        for descriptor in crate::catalog() {
            let executor = crate::nodes::executor(&descriptor.kind);
            registry.entries.insert(
                descriptor.kind.clone(),
                Entry {
                    descriptor,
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
