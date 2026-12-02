//! What a vector store keeps: chunks of text with their embeddings, grouped
//! into named collections and by the source (usually a file) they came
//! from. Shared by the retrieval nodes and the SQLite store, which don't
//! depend on each other.

/// One embedded piece of a source.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorChunk {
    /// Its position in the source, from 0.
    pub seq: u32,
    pub text: String,
    pub vector: Vec<f32>,
}

/// A chunk that matched a query, best first.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorHit {
    pub source: String,
    pub seq: u32,
    pub text: String,
    /// Cosine similarity, from -1 to 1.
    pub score: f32,
}

/// Cosine similarity of two vectors of the same length; 0 when either is
/// all zeros.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut dot, mut na, mut nb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

/// Keeps the `k` best hits, best first; ties go to the earlier source and
/// chunk so results are stable.
pub fn top_k(mut hits: Vec<VectorHit>, k: usize) -> Vec<VectorHit> {
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.seq.cmp(&b.seq))
    });
    hits.truncate(k);
    hits
}

/// Why a query can't be compared with a collection's vectors.
pub fn dims_mismatch(collection: &str, stored: usize, model: &str, query: usize) -> String {
    format!(
        "collection `{collection}` holds {stored}-number vectors from {model}, but the query has {query}; \
         retrieve with the model the collection was indexed with, or re-index it"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_and_top_k() {
        assert!((cosine(&[1.0, 0.0], &[2.0, 0.0]) - 1.0).abs() < 1e-6);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 3.0]), 0.0);
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 1.0]), 0.0);
        let hit = |source: &str, seq, score| VectorHit {
            source: source.into(),
            seq,
            text: String::new(),
            score,
        };
        let best = top_k(
            vec![hit("b", 0, 0.5), hit("a", 1, 0.9), hit("a", 0, 0.5)],
            2,
        );
        assert_eq!(best, vec![hit("a", 1, 0.9), hit("a", 0, 0.5)]);
    }
}
