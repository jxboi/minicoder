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
    /// Connections and their values, for HTTP auth and `{{ secrets.* }}`.
    pub secrets: crate::Secrets,
}

impl NodeDeps {
    pub fn new(ai: Arc<flow_ai::Ai>) -> Self {
        Self {
            ai,
            secrets: crate::Secrets::none(),
        }
    }

    pub fn with_secrets(mut self, secrets: crate::Secrets) -> Self {
        self.secrets = secrets;
        self
    }

    /// No keys and no network for AI nodes.
    pub fn offline() -> Self {
        Self::new(Arc::new(flow_ai::Ai::offline()))
    }
}

type Build = fn(&NodeDeps) -> Arc<dyn NodeExecutor>;

/// One built-in node type: its descriptor, and how to build its executor
/// (none for types that are in the catalog but can't run yet).
pub(crate) struct Builtin {
    pub descriptor: NodeDescriptor,
    pub build: Option<Build>,
}

impl Builtin {
    pub fn runs(spec: Spec, build: Build) -> Self {
        Self {
            descriptor: spec.build(),
            build: Some(build),
        }
    }

    /// Shown in the palette, but runs fail validation until it has an
    /// executor.
    pub fn planned(spec: Spec) -> Self {
        Self {
            descriptor: spec.build(),
            build: None,
        }
    }
}
