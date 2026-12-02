//! The SQLite store, shared by the commands and the run history.

use std::sync::{Arc, Mutex};

use flow_core::Workflow;
use flow_core::run::RunRecord;
use flow_runtime::{RunHistory, WorkflowSource};
use flow_store::Store;

use crate::CmdResult;

#[derive(Clone)]
pub struct Db(Arc<Mutex<Store>>);

impl Db {
    pub fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

    /// Runs `f` on the calling thread. For tests and for callers that are
    /// already off the async workers.
    pub fn with<T>(&self, f: impl FnOnce(&Store) -> flow_store::Result<T>) -> CmdResult<T> {
        let store = self.0.lock().map_err(|e| e.to_string())?;
        f(&store).map_err(|e| e.to_string())
    }

    /// Runs `f` on a blocking thread, so SQLite never stalls the async
    /// workers (or, for sync commands, the main thread).
    pub async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> flow_store::Result<T> + Send + 'static,
    ) -> CmdResult<T> {
        let db = self.clone();
        tauri::async_runtime::spawn_blocking(move || db.with(f))
            .await
            .map_err(|e| e.to_string())?
    }
}

/// Finished runs go to the store. The runtime saves from inside the run's
/// event sink (so the UI hears `runFinished` only once the run is saved);
/// a single-row insert is short enough to do there.
impl RunHistory for Db {
    fn save_run(&self, record: &RunRecord) {
        if let Err(e) = self.with(|s| s.save_run(record)) {
            eprintln!("couldn't save run {}: {e}", record.id);
        }
    }
}

/// Call workflow nodes load saved workflows from here: by id, else by
/// exact name.
#[async_trait::async_trait]
impl WorkflowSource for Db {
    async fn load(&self, workflow: &str) -> Result<Workflow, String> {
        let key = workflow.to_string();
        self.call(move |s| {
            if let Ok(wf) = s.load(&key) {
                return Ok(Some(wf));
            }
            match s.list()?.into_iter().find(|w| w.name == key) {
                Some(found) => s.load(&found.id).map(Some),
                None => Ok(None),
            }
        })
        .await?
        .ok_or_else(|| format!("there's no saved workflow “{workflow}”"))
    }
}
