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
    /// The JSON Schema of the tool's arguments, when the node knows it (a
    /// Call workflow node: the called workflow's input form). The call
    /// then gets the arguments object itself. Without one the model passes
    /// a single `input` value.
    pub input_schema: Option<Value>,
    pub call: ToolCall,
}

/// How a node presents itself when wired to an agent's tools port, when it
/// knows better than its descriptor; see [`NodeExecutor::as_tool`].
#[derive(Debug, Clone, PartialEq)]
pub struct ToolShape {
    pub description: String,
    pub input_schema: Value,
}

/// One of several tools a node offers an agent (an MCP server's tools);
/// see [`NodeExecutor::tool_set`].
#[derive(Debug, Clone, PartialEq)]
pub struct NamedTool {
    /// The tool's own name, which the node gets back as `tool`.
    pub name: String,
    pub shape: ToolShape,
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
    /// The workflow being run; empty outside a run.
    pub workflow_id: String,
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
    /// The run's place in a chain of sub-workflow calls: none for a run
    /// started on its own.
    pub parent: Option<flow_core::RunParent>,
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
            workflow_id: String::new(),
            node_id: node_id.into(),
            run_input,
            scope,
            cancel,
            tools: Vec::new(),
            redactor: crate::Redactor::default(),
            parent: None,
            signals,
        }
    }

    pub fn with_workflow(mut self, workflow_id: impl Into<String>) -> Self {
        self.workflow_id = workflow_id.into();
        self
    }

    pub fn with_parent(mut self, parent: Option<flow_core::RunParent>) -> Self {
        self.parent = parent;
        self
    }

    /// How many sub-workflow calls deep this run is (0 at the top).
    pub fn depth(&self) -> u32 {
        self.parent.as_ref().map_or(0, |p| p.depth)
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

/// How the engine runs one node: a timeout per attempt, retries with
/// exponential backoff, and whether a final failure goes to the node's
/// error output instead of failing the run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunPolicy {
    pub timeout: Option<Duration>,
    pub retries: u32,
    pub retry_delay: Duration,
    /// Send `{ error, input }` to the `error` output on failure (the
    /// config's `onError` flag; see [`flow_core::ON_ERROR`]).
    pub on_error: bool,
}

impl Default for RunPolicy {
    fn default() -> Self {
        Self {
            timeout: Some(Duration::from_secs(300)),
            retries: 0,
            retry_delay: Duration::from_millis(250),
            on_error: false,
        }
    }
}

impl RunPolicy {
    /// The default policy, overridden by the config's `timeoutSeconds`,
    /// `retries` and `onError` fields where a node has them.
    pub fn from_config(config: &Value) -> Self {
        let mut policy = Self {
            on_error: flow_core::routes_errors(config),
            ..Self::default()
        };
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
/// `each` port once per item of the list the node emits there (or once
/// per batch of `batch_size` items), then emits what `collect` asks for
/// on `done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapSpec {
    pub each: &'static str,
    pub done: &'static str,
    pub concurrency: usize,
    /// Items per branch run; above 1 the branch gets a list as its item.
    pub batch_size: usize,
    pub collect: Collect,
    /// A failed item becomes `{ error, item }` in the results instead of
    /// failing the loop.
    pub keep_going: bool,
}

impl MapSpec {
    /// One item at a time, collecting each item's result, stopping at the
    /// first failure.
    pub fn new(each: &'static str, done: &'static str, concurrency: usize) -> Self {
        Self {
            each,
            done,
            concurrency,
            batch_size: 1,
            collect: Collect::Results,
            keep_going: false,
        }
    }
}

/// What a loop emits on `done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Collect {
    /// Each branch run's result, in order.
    Results,
    /// The results with lists spliced in: one flat list from batches.
    Flattened,
    /// The input items, unchanged (the branch is for its side effects).
    Items,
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

    /// The tool an agent sees when this node is on its tools port, if it
    /// differs from the default (the descriptor's description and a single
    /// `input` argument).
    async fn as_tool(&self, _config: &Value) -> Option<ToolShape> {
        None
    }

    /// For a node that offers an agent several tools rather than itself
    /// (an MCP server's): their names and shapes, or why they can't be
    /// listed. When the agent calls one, the node runs with
    /// `{ tool, arguments }` as its input.
    async fn tool_set(&self, _config: &Value) -> Option<Result<Vec<NamedTool>, String>> {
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
