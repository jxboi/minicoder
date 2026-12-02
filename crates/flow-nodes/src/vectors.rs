//! Where `data.index` keeps embedded chunks and `data.retrieve` searches
//! them, behind a trait so this crate needn't know about the database. The
//! app stores them in SQLite (see `flow-store`); tests, examples and
//! [`crate::NodeDeps::new`] keep them in memory.

use std::collections::BTreeMap;
use std::sync::Mutex;

use flow_core::vector::{VectorChunk, VectorHit, cosine, dims_mismatch, top_k};

/// Named collections of embedded chunks, each chunk filed under the source
/// it came from. Calls block; executors make them off the async workers.
pub trait VectorStore: Send + Sync {
    /// Replaces everything stored for `source` in `collection` with
    /// `chunks`, all embedded with `model`. Refuses vectors whose length
    /// differs from what the collection already holds.
    fn replace(
        &self,
        collection: &str,
        source: &str,
        model: &str,
        chunks: Vec<VectorChunk>,
    ) -> Result<(), String>;

    /// Drops `source` from `collection`; returns how many chunks went.
    fn remove(&self, collection: &str, source: &str) -> Result<usize, String>;

    /// The `k` chunks closest to `query`, best first. An unknown or empty
    /// collection has no hits.
    fn search(&self, collection: &str, query: &[f32], k: usize) -> Result<Vec<VectorHit>, String>;
}

#[derive(Default)]
struct Stored {
    model: String,
    chunks: Vec<VectorChunk>,
}

/// Collections kept in memory for as long as this value lives.
#[derive(Default)]
pub struct MemoryVectors(Mutex<BTreeMap<String, BTreeMap<String, Stored>>>);

/// The vector length a collection holds, and the model that made them.
fn collection_dims<'a>(sources: impl IntoIterator<Item = &'a Stored>) -> Option<(usize, &'a str)> {
    sources
        .into_iter()
        .find_map(|s| s.chunks.first().map(|c| (c.vector.len(), s.model.as_str())))
}

impl VectorStore for MemoryVectors {
    fn replace(
        &self,
        collection: &str,
        source: &str,
        model: &str,
        chunks: Vec<VectorChunk>,
    ) -> Result<(), String> {
        let mut all = self.0.lock().map_err(|e| e.to_string())?;
        let sources = all.entry(collection.to_string()).or_default();
        let others = sources.iter().filter(|(s, _)| *s != source).map(|(_, v)| v);
        if let (Some((stored, by)), Some(first)) = (collection_dims(others), chunks.first())
            && stored != first.vector.len()
        {
            return Err(dims_mismatch(collection, stored, by, first.vector.len()));
        }
        if chunks.is_empty() {
            sources.remove(source);
        } else {
            sources.insert(
                source.to_string(),
                Stored {
                    model: model.to_string(),
                    chunks,
                },
            );
        }
        Ok(())
    }

    fn remove(&self, collection: &str, source: &str) -> Result<usize, String> {
        let mut all = self.0.lock().map_err(|e| e.to_string())?;
        Ok(all
            .get_mut(collection)
            .and_then(|sources| sources.remove(source))
            .map_or(0, |s| s.chunks.len()))
    }

    fn search(&self, collection: &str, query: &[f32], k: usize) -> Result<Vec<VectorHit>, String> {
        let all = self.0.lock().map_err(|e| e.to_string())?;
        let Some(sources) = all.get(collection) else {
            return Ok(Vec::new());
        };
        if let Some((stored, by)) = collection_dims(sources.values())
            && stored != query.len()
        {
            return Err(dims_mismatch(collection, stored, by, query.len()));
        }
        let hits = sources
            .iter()
            .flat_map(|(source, s)| {
                s.chunks.iter().map(move |c| VectorHit {
                    source: source.clone(),
                    seq: c.seq,
                    text: c.text.clone(),
                    score: cosine(query, &c.vector),
                })
            })
            .collect();
        Ok(top_k(hits, k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(seq: u32, text: &str, vector: &[f32]) -> VectorChunk {
        VectorChunk {
            seq,
            text: text.into(),
            vector: vector.to_vec(),
        }
    }

    #[test]
    fn memory_store_replaces_removes_and_searches() {
        let store = MemoryVectors::default();
        store
            .replace("n", "a.md", "m", vec![chunk(0, "east", &[1.0, 0.0])])
            .unwrap();
        store
            .replace("n", "b.md", "m", vec![chunk(0, "north", &[0.0, 1.0])])
            .unwrap();
        let hits = store.search("n", &[0.9, 0.1], 1).unwrap();
        assert_eq!(hits[0].source, "a.md");
        assert_eq!(hits[0].text, "east");

        // Re-indexing a source replaces its chunks.
        store
            .replace("n", "a.md", "m", vec![chunk(0, "west", &[-1.0, 0.0])])
            .unwrap();
        let hits = store.search("n", &[0.9, 0.1], 5).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].text, "north");

        let err = store
            .replace("n", "c.md", "other", vec![chunk(0, "x", &[1.0, 0.0, 0.0])])
            .unwrap_err();
        assert!(err.contains("2-number vectors from m"), "{err}");
        let err = store.search("n", &[1.0], 1).unwrap_err();
        assert!(err.contains("re-index"), "{err}");

        assert_eq!(store.remove("n", "a.md").unwrap(), 1);
        assert_eq!(store.remove("n", "a.md").unwrap(), 0);
        assert!(store.search("missing", &[1.0], 3).unwrap().is_empty());
    }
}
