//! Where `data.kv_get` and `data.kv_set` keep values between runs, behind
//! a trait so this crate needn't know about the database. The app stores
//! them in SQLite (see `flow-store`); tests and [`crate::NodeDeps::new`]
//! keep them in memory.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::Value;

/// Values by scope and key. A scope is `workflow:<id>` or `global`. Calls
/// block; executors make them off the async workers.
pub trait KvStore: Send + Sync {
    fn get(&self, scope: &str, key: &str) -> Result<Option<Value>, String>;

    /// Stores `value`; null removes the key.
    fn set(&self, scope: &str, key: &str, value: &Value) -> Result<(), String>;
}

/// Values kept in memory for as long as this value lives.
#[derive(Default)]
pub struct MemoryKv(Mutex<BTreeMap<(String, String), Value>>);

impl KvStore for MemoryKv {
    fn get(&self, scope: &str, key: &str) -> Result<Option<Value>, String> {
        let all = self.0.lock().map_err(|e| e.to_string())?;
        Ok(all.get(&(scope.to_string(), key.to_string())).cloned())
    }

    fn set(&self, scope: &str, key: &str, value: &Value) -> Result<(), String> {
        let mut all = self.0.lock().map_err(|e| e.to_string())?;
        let k = (scope.to_string(), key.to_string());
        if value.is_null() {
            all.remove(&k);
        } else {
            all.insert(k, value.clone());
        }
        Ok(())
    }
}
