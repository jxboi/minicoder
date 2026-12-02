//! Embedded chunks for the retrieval nodes, in the `vector_chunks` table.
//! Vectors are little-endian `f32` blobs, and a search scores every chunk
//! in the collection: a folder of notes is a few thousand chunks, which
//! takes milliseconds. (`sqlite-vec` would index them, but loading it needs
//! `unsafe` FFI, which this workspace forbids.)

use flow_core::vector::{VectorChunk, VectorHit, cosine, dims_mismatch, top_k};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store, StoreError, now_ms};

fn to_blob(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn from_blob(blob: &[u8]) -> Vec<f32> {
    blob.chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

impl Store {
    /// The vector length and model of what `collection` holds, leaving out
    /// `except` (the source about to be replaced).
    fn vector_dims(&self, collection: &str, except: &str) -> Result<Option<(usize, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT dims, model FROM vector_chunks WHERE collection = ?1 AND source != ?2 LIMIT 1",
                params![collection, except],
                |r| Ok((r.get::<_, i64>(0)? as usize, r.get(1)?)),
            )
            .optional()?)
    }

    /// Replaces `source`'s chunks in `collection` (none removes it).
    pub fn vectors_replace(
        &self,
        collection: &str,
        source: &str,
        model: &str,
        chunks: &[VectorChunk],
    ) -> Result<()> {
        if let (Some((stored, by)), Some(first)) =
            (self.vector_dims(collection, source)?, chunks.first())
            && stored != first.vector.len()
        {
            return Err(StoreError::Vector(dims_mismatch(
                collection,
                stored,
                &by,
                first.vector.len(),
            )));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM vector_chunks WHERE collection = ?1 AND source = ?2",
            params![collection, source],
        )?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO vector_chunks (collection, source, seq, text, model, dims, vector, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            let now = now_ms();
            for c in chunks {
                insert.execute(params![
                    collection,
                    source,
                    c.seq,
                    c.text,
                    model,
                    c.vector.len() as i64,
                    to_blob(&c.vector),
                    now,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops `source` from `collection`; returns how many chunks went.
    pub fn vectors_remove(&self, collection: &str, source: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM vector_chunks WHERE collection = ?1 AND source = ?2",
            params![collection, source],
        )?)
    }

    /// The `k` chunks in `collection` closest to `query`, best first.
    pub fn vectors_search(
        &self,
        collection: &str,
        query: &[f32],
        k: usize,
    ) -> Result<Vec<VectorHit>> {
        if let Some((stored, by)) = self.vector_dims(collection, "")?
            && stored != query.len()
        {
            return Err(StoreError::Vector(dims_mismatch(
                collection,
                stored,
                &by,
                query.len(),
            )));
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT source, seq, text, vector FROM vector_chunks WHERE collection = ?1",
        )?;
        let rows = stmt.query_map([collection], |r| {
            let blob: Vec<u8> = r.get(3)?;
            Ok(VectorHit {
                source: r.get(0)?,
                seq: r.get(1)?,
                text: r.get(2)?,
                score: cosine(query, &from_blob(&blob)),
            })
        })?;
        Ok(top_k(rows.collect::<rusqlite::Result<_>>()?, k))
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
    fn blobs_round_trip() {
        let v = [0.25f32, -1.5, 3.0e-7];
        assert_eq!(from_blob(&to_blob(&v)), v);
    }

    #[test]
    fn replace_remove_and_search() {
        let store = Store::open_in_memory().unwrap();
        store
            .vectors_replace(
                "notes",
                "a.md",
                "m",
                &[
                    chunk(0, "east", &[1.0, 0.0]),
                    chunk(1, "north-east", &[1.0, 1.0]),
                ],
            )
            .unwrap();
        store
            .vectors_replace("notes", "b.md", "m", &[chunk(0, "north", &[0.0, 1.0])])
            .unwrap();
        // Another collection doesn't mix in, even with other dims.
        store
            .vectors_replace("other", "c.md", "m3", &[chunk(0, "x", &[1.0, 0.0, 0.0])])
            .unwrap();

        let hits = store.vectors_search("notes", &[0.0, 2.0], 2).unwrap();
        let texts: Vec<_> = hits.iter().map(|h| h.text.as_str()).collect();
        assert_eq!(texts, ["north", "north-east"]);
        assert_eq!(hits[0].source, "b.md");
        assert!((hits[0].score - 1.0).abs() < 1e-6);

        // Replacing a source drops its old chunks.
        store
            .vectors_replace("notes", "a.md", "m", &[chunk(0, "west", &[-1.0, 0.0])])
            .unwrap();
        let hits = store.vectors_search("notes", &[1.0, 0.0], 10).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits.last().unwrap().text, "west");

        let err = store
            .vectors_replace("notes", "z.md", "big", &[chunk(0, "z", &[1.0, 2.0, 3.0])])
            .unwrap_err();
        assert!(err.to_string().contains("2-number vectors from m"), "{err}");
        let err = store.vectors_search("notes", &[1.0], 1).unwrap_err();
        assert!(err.to_string().contains("re-index"), "{err}");
        // The only source may change model, since nothing else would clash.
        store
            .vectors_replace("other", "c.md", "m2", &[chunk(0, "y", &[1.0, 0.0])])
            .unwrap();

        assert_eq!(store.vectors_remove("notes", "a.md").unwrap(), 1);
        assert_eq!(store.vectors_remove("notes", "a.md").unwrap(), 0);
        assert!(store.vectors_search("empty", &[1.0], 3).unwrap().is_empty());
    }
}
