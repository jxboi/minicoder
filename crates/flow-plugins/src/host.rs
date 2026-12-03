//! The wasmtime side: compiling a component, and running `describe` and
//! `execute` in a fresh, limited store with the host functions.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flow_core::NodeDescriptor;
use flow_nodes::{FsPolicy, NodeContext, Redactor, Secrets};
use tokio_util::sync::CancellationToken;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, ResourceLimiter, Store, Trap, UpdateDeadline};

use crate::Limits;

pub(crate) mod wit {
    wasmtime::component::bindgen!({
        path: "../../wit",
        world: "node-plugin",
    });

    pub use minicoder::plugin::host::{HttpRequest, HttpResponse, Level};
    pub use minicoder::plugin::types::{Category, Node, Port, PortKind};
}

/// How often the epoch ticks: the granularity of time limits and of
/// stopping a cancelled run.
const TICK: Duration = Duration::from_millis(10);

/// Compiles and runs plugins. One per process: it owns a wasmtime engine
/// and the thread that ticks its epoch.
#[derive(Clone)]
pub struct PluginHost {
    engine: Engine,
    linker: Arc<Linker<HostState>>,
    limits: Limits,
}

impl PluginHost {
    pub fn new(limits: Limits) -> Result<Self, String> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(|e| e.to_string())?;
        let mut linker = Linker::new(&engine);
        wit::NodePlugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)
            .map_err(|e| e.to_string())?;
        let weak = engine.weak();
        std::thread::Builder::new()
            .name("plugin-epoch".into())
            .spawn(move || {
                while let Some(engine) = weak.upgrade() {
                    engine.increment_epoch();
                    drop(engine);
                    std::thread::sleep(TICK);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            engine,
            linker: Arc::new(linker),
            limits,
        })
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Compiles `bytes`, calls `describe` and checks what it returns.
    pub fn load(&self, bytes: &[u8]) -> Result<Plugin, String> {
        if bytes.len() > self.limits.module_size {
            return Err(format!(
                "the file is larger than {} MiB",
                self.limits.module_size >> 20
            ));
        }
        let component = Component::new(&self.engine, bytes)
            .map_err(|e| format!("not a Minicoder plugin (a WebAssembly component): {e:#}"))?;
        let pre = self
            .linker
            .instantiate_pre(&component)
            .map_err(|e| format!("the plugin needs something the host doesn't offer: {e:#}"))?;
        let pre = wit::NodePluginPre::new(pre).map_err(|e| {
            format!("the plugin doesn't implement minicoder:plugin/node-plugin: {e:#}")
        })?;
        let plugin = Plugin(Arc::new(Inner {
            host: self.clone(),
            pre,
            descriptor: wit::Descriptor {
                id: String::new(),
                name: String::new(),
                version: String::new(),
                description: String::new(),
                nodes: Vec::new(),
            },
            nodes: Vec::new(),
        }));
        let state = HostState::describing(self.limits);
        let descriptor = plugin
            .call(state, CancellationToken::new(), |p, store| {
                p.call_describe(store)
            })
            .map_err(|e| format!("describe failed: {e}"))?;
        let nodes = crate::descriptor::validate(&descriptor)?;
        let Inner { host, pre, .. } = Arc::into_inner(plugin.0).expect("not shared yet");
        Ok(Plugin(Arc::new(Inner {
            host,
            pre,
            descriptor,
            nodes,
        })))
    }
}

/// A compiled, checked plugin, ready to run.
#[derive(Clone)]
pub struct Plugin(Arc<Inner>);

struct Inner {
    host: PluginHost,
    pre: wit::NodePluginPre<HostState>,
    descriptor: wit::Descriptor,
    nodes: Vec<NodeDescriptor>,
}

impl Plugin {
    pub fn id(&self) -> &str {
        &self.0.descriptor.id
    }

    pub fn name(&self) -> &str {
        &self.0.descriptor.name
    }

    pub fn version(&self) -> &str {
        &self.0.descriptor.version
    }

    pub fn description(&self) -> &str {
        &self.0.descriptor.description
    }

    /// Its nodes, with app kinds (`plugin.<id>.<kind>`).
    pub fn nodes(&self) -> &[NodeDescriptor] {
        &self.0.nodes
    }

    pub(crate) fn limits(&self) -> Limits {
        self.0.host.limits
    }

    /// Runs `f` on a fresh instance in a store with `state`, under the
    /// time and memory limits. Blocks: call it off the async workers.
    pub(crate) fn call<T>(
        &self,
        state: HostState,
        stop: CancellationToken,
        f: impl FnOnce(&wit::NodePlugin, &mut Store<HostState>) -> wasmtime::Result<T>,
    ) -> Result<T, String> {
        let limits = self.0.host.limits;
        let deadline = state.deadline;
        let mut store = Store::new(&self.0.host.engine, state);
        store.limiter(|s| &mut s.limiter);
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(move |_| {
            if stop.is_cancelled() {
                Err(Stop::Cancelled.into())
            } else if Instant::now() >= deadline {
                Err(Stop::Time.into())
            } else {
                Ok(UpdateDeadline::Continue(1))
            }
        });
        let result = self
            .0
            .pre
            .instantiate(&mut store)
            .and_then(|instance| f(&instance, &mut store));
        result.map_err(|e| explain(&e, &store, limits))
    }
}

/// Why the host stopped a plugin.
#[derive(Debug, thiserror::Error)]
enum Stop {
    #[error("time limit")]
    Time,
    #[error("cancelled")]
    Cancelled,
}

/// A wasmtime error in words.
fn explain(e: &wasmtime::Error, store: &Store<HostState>, limits: Limits) -> String {
    if let Some(stop) = e.downcast_ref::<Stop>() {
        return match stop {
            Stop::Time => format!(
                "the plugin ran longer than its {} s time limit",
                limits.time.as_secs_f64()
            ),
            Stop::Cancelled => "the plugin was stopped".into(),
        };
    }
    if store.data().limiter.hit {
        return format!(
            "the plugin used more than its {} MiB memory limit",
            limits.memory >> 20
        );
    }
    match e.downcast_ref::<Trap>() {
        Some(trap) => format!("the plugin crashed ({trap})"),
        None => format!("the plugin failed: {e:#}"),
    }
}

/// Caps the guest's memory, and remembers whether it hit the cap.
pub(crate) struct Limiter {
    memory: usize,
    hit: bool,
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let ok = desired <= self.memory;
        self.hit |= !ok;
        Ok(ok)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= 100_000)
    }
}

/// What the host functions may use during one call.
pub(crate) struct HostState {
    limiter: Limiter,
    deadline: Instant,
    limits: Limits,
    /// `None` while describing: no host functions but `log` then.
    run: Option<RunAccess>,
    http_calls: u32,
    log_lines: usize,
}

pub(crate) struct RunAccess {
    pub secrets: Secrets,
    pub fs: FsPolicy,
    pub ctx: NodeContext,
    pub runtime: tokio::runtime::Handle,
}

impl HostState {
    fn describing(limits: Limits) -> Self {
        Self::new(limits, None)
    }

    pub(crate) fn running(limits: Limits, run: RunAccess) -> Self {
        Self::new(limits, Some(run))
    }

    fn new(limits: Limits, run: Option<RunAccess>) -> Self {
        Self {
            limiter: Limiter {
                memory: limits.memory,
                hit: false,
            },
            deadline: Instant::now() + limits.time,
            limits,
            run,
            http_calls: 0,
            log_lines: 0,
        }
    }

    fn run(&self, what: &str) -> Result<&RunAccess, String> {
        self.run
            .as_ref()
            .ok_or_else(|| format!("{what} isn't available while the plugin loads"))
    }

    fn redactor(&self) -> Redactor {
        self.run
            .as_ref()
            .map(|r| r.ctx.redactor.clone())
            .unwrap_or_default()
    }
}

impl wit::minicoder::plugin::types::Host for HostState {}

impl wit::minicoder::plugin::host::Host for HostState {
    fn http_fetch(&mut self, request: wit::HttpRequest) -> Result<wit::HttpResponse, String> {
        self.http_calls += 1;
        if self.http_calls > self.limits.http_calls {
            return Err(format!(
                "a plugin may make at most {} HTTP requests per run",
                self.limits.http_calls
            ));
        }
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        let limits = self.limits;
        let run = self.run("http-fetch")?;
        let redactor = run.ctx.redactor.clone();
        let fetch = crate::node::fetch(&run.secrets, &redactor, request, remaining, limits);
        let reply = run.runtime.block_on(fetch);
        // An error may quote what a server sent back.
        reply.map_err(|e| redactor.mask(&e))
    }

    fn read_file(&mut self, path: String) -> Result<String, String> {
        let limits = self.limits;
        let run = self.run("read-file")?;
        let real = run.fs.readable(&path).map_err(|e| e.0)?;
        let size = std::fs::metadata(&real).map_err(|e| e.to_string())?.len();
        if size > limits.file_size as u64 {
            return Err(format!(
                "{path} is larger than {} MiB",
                limits.file_size >> 20
            ));
        }
        std::fs::read_to_string(&real).map_err(|e| format!("can't read {path}: {e}"))
    }

    fn write_file(&mut self, path: String, contents: String) -> Result<(), String> {
        let limits = self.limits;
        let run = self.run("write-file")?;
        if contents.len() > limits.file_size {
            return Err(format!(
                "a plugin may write at most {} MiB",
                limits.file_size >> 20
            ));
        }
        let real = run.fs.writable(&path).map_err(|e| e.0)?;
        std::fs::write(&real, contents).map_err(|e| format!("can't write {path}: {e}"))
    }

    fn log(&mut self, level: wit::Level, message: String) {
        self.log_lines += 1;
        if self.log_lines > self.limits.log_lines {
            return;
        }
        let Some(run) = &self.run else { return };
        let mut line: String = message.chars().take(2000).collect();
        if self.log_lines == self.limits.log_lines {
            line.push_str(" (further lines dropped)");
        }
        let line = match level {
            wit::Level::Debug => format!("debug: {line}"),
            wit::Level::Info => line,
            wit::Level::Warn => format!("warning: {line}"),
            wit::Level::Error => format!("error: {line}"),
        };
        run.ctx.log(self.redactor().mask(&line));
    }
}
