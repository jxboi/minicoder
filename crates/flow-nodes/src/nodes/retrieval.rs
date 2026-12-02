//! Retrieval: `data.index` splits text into chunks, embeds them and files
//! them in a named collection; `data.retrieve` embeds a query and returns
//! the closest chunks. Both embed through the same path as `ai.embed` and
//! keep vectors in [`crate::VectorStore`].

use std::sync::Arc;

use async_trait::async_trait;
use flow_ai::Ai;
use flow_core::vector::{VectorChunk, VectorHit};
use serde::Deserialize;
use serde_json::{Value, json};

use super::ai::{ai_policy, embed};
use super::{input, out, scope_with_input};
use crate::{
    FsPolicy, NodeContext, NodeError, NodeExecutor, Ports, RunPolicy, VectorStore, template,
};

/// One run indexes at most this many chunks.
const MAX_CHUNKS: usize = 5_000;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IndexConfig {
    pub collection: String,
    /// `upsert` replaces each source's chunks; `remove` drops the source.
    pub mode: String,
    /// A template naming the input's source (usually its file path), for
    /// input that doesn't carry one.
    pub source: String,
    pub provider: String,
    pub model: String,
    /// Target chunk length, in characters.
    pub chunk_size: i64,
    /// Characters each chunk repeats from the end of the one before.
    pub overlap: i64,
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            collection: "notes".into(),
            mode: "upsert".into(),
            source: String::new(),
            provider: "default".into(),
            model: "text-embedding-3-small".into(),
            chunk_size: 800,
            overlap: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RetrieveConfig {
    pub collection: String,
    /// A template.
    pub query: String,
    pub provider: String,
    pub model: String,
    pub top_k: i64,
    /// Hits scoring below this (cosine, -1 to 1) are dropped.
    pub min_score: f64,
}

impl Default for RetrieveConfig {
    fn default() -> Self {
        Self {
            collection: "notes".into(),
            query: "{{ input }}".into(),
            provider: "default".into(),
            model: "text-embedding-3-small".into(),
            top_k: 4,
            min_score: 0.0,
        }
    }
}

fn collection_name(raw: &str) -> Result<String, NodeError> {
    let name = raw.trim();
    if name.is_empty() {
        Err(NodeError::new("name the collection"))
    } else {
        Ok(name.to_string())
    }
}

/// Splits `text` into chunks of about `size` characters. Paragraphs are
/// kept whole where they fit; longer ones are split between words. Each
/// chunk after the first starts with up to `overlap` characters (whole
/// words) from the end of the one before, so a fact split across a
/// boundary still reads whole in one of them.
pub fn chunk_text(text: &str, size: usize, overlap: usize) -> Vec<String> {
    let size = size.max(1);
    let overlap = overlap.min(size / 2);
    // Pieces no longer than `size`: paragraphs, or word runs of long ones.
    let mut pieces: Vec<String> = Vec::new();
    for para in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        if para.chars().count() <= size {
            pieces.push(para.to_string());
            continue;
        }
        let mut cur = String::new();
        for word in para.split_whitespace() {
            if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > size {
                pieces.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        if !cur.is_empty() {
            pieces.push(cur);
        }
    }

    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for piece in pieces {
        if !cur.is_empty() && cur.chars().count() + 2 + piece.chars().count() > size {
            let tail = tail_words(&cur, overlap);
            chunks.push(std::mem::take(&mut cur));
            cur = tail;
        }
        if !cur.is_empty() {
            cur.push_str("\n\n");
        }
        cur.push_str(&piece);
    }
    if !cur.trim().is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// The last whole words of `text` within `max` characters.
fn tail_words(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let mut words: Vec<&str> = Vec::new();
    let mut len = 0;
    for word in text.split_whitespace().rev() {
        let add = word.chars().count() + usize::from(!words.is_empty());
        if len + add > max {
            break;
        }
        len += add;
        words.push(word);
    }
    words.reverse();
    words.join(" ")
}

/// One document to index: where it came from and its text.
struct Doc {
    source: String,
    text: String,
}

/// Reads documents from the input: text, `{ text, source }` (what a
/// folder `data.parse` gives), or a list of either. `fallback` names
/// sources the input doesn't.
fn docs(value: &Value, fallback: &str) -> Result<Vec<Doc>, NodeError> {
    let items: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        Value::Null => Vec::new(),
        other => vec![other],
    };
    let many = items.len() > 1;
    items
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            let unnamed = || {
                if !fallback.is_empty() {
                    fallback.to_string()
                } else if many {
                    format!("input-{}", i + 1)
                } else {
                    "input".to_string()
                }
            };
            match item {
                Value::String(text) => Ok(Doc {
                    source: unnamed(),
                    text: text.clone(),
                }),
                Value::Object(o) if o.get("text").is_some_and(Value::is_string) => Ok(Doc {
                    source: o
                        .get("source")
                        .or_else(|| o.get("path"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map_or_else(unnamed, str::to_string),
                    text: o["text"].as_str().unwrap_or_default().to_string(),
                }),
                _ => Err(NodeError::new(
                    "the input should be text, { text, source }, or a list of them",
                )),
            }
        })
        .collect()
}

/// Runs a blocking store call off the async workers.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, NodeError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| NodeError(format!("the vector store stopped: {e}")))?
        .map_err(NodeError)
}

pub struct Index {
    pub ai: Arc<Ai>,
    pub vectors: Arc<dyn VectorStore>,
    /// Spells file paths used as sources one way (see
    /// [`FsPolicy::source_name`]).
    pub fs: FsPolicy,
}

#[async_trait]
impl NodeExecutor for Index {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let c: IndexConfig = crate::config::parse(config)?;
        let collection = collection_name(&c.collection)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let source = template::render(&c.source, &scope)?.trim().to_string();
        let name = |s: String| self.fs.source_name(&s);

        if c.mode == "remove" {
            let sources: Vec<String> = if source.is_empty() {
                docs(&input(&inputs), "")?
                    .into_iter()
                    .map(|d| name(d.source))
                    .collect()
            } else {
                vec![name(source)]
            };
            let store = self.vectors.clone();
            let name = collection.clone();
            let removed = blocking(move || {
                sources
                    .iter()
                    .map(|s| store.remove(&name, s))
                    .sum::<Result<usize, String>>()
            })
            .await?;
            return Ok(out(
                "out",
                json!({ "collection": collection, "removed": removed }),
            ));
        }
        if c.mode != "upsert" {
            return Err(NodeError(format!("unknown mode `{}`", c.mode)));
        }

        let size = usize::try_from(c.chunk_size.clamp(100, 20_000)).unwrap_or(800);
        let overlap = usize::try_from(c.overlap.max(0)).unwrap_or(0);
        let docs = docs(&input(&inputs), &source)?;
        if docs.is_empty() {
            return Err(NodeError::new("nothing to index: the input is empty"));
        }
        let pieces: Vec<(String, Vec<String>)> = docs
            .into_iter()
            .map(|d| (name(d.source), chunk_text(&d.text, size, overlap)))
            .collect();
        let total: usize = pieces.iter().map(|(_, c)| c.len()).sum();
        if total > MAX_CHUNKS {
            return Err(NodeError(format!(
                "that's {total} chunks; one run indexes at most {MAX_CHUNKS}. Raise Chunk size or index fewer files"
            )));
        }

        let mut model = c.model.trim().to_string();
        let mut dims = 0;
        let mut batches = Vec::with_capacity(pieces.len());
        for (source, texts) in pieces {
            let mut chunks = Vec::with_capacity(texts.len());
            for (seq, text) in texts.into_iter().enumerate() {
                let e = embed(&self.ai, &c.provider, &c.model, &text, ctx).await?;
                model = e.model;
                dims = e.vector.len();
                chunks.push(VectorChunk {
                    seq: seq as u32,
                    text,
                    vector: e.vector.into_iter().map(|x| x as f32).collect(),
                });
            }
            batches.push((source, chunks));
        }

        let sources: Vec<String> = batches.iter().map(|(s, _)| s.clone()).collect();
        let store = self.vectors.clone();
        let (name, by) = (collection.clone(), model.clone());
        blocking(move || {
            for (source, chunks) in batches {
                store.replace(&name, &source, &by, chunks)?;
            }
            Ok(())
        })
        .await?;
        Ok(out(
            "out",
            json!({
                "collection": collection,
                "sources": sources,
                "chunks": total,
                "model": model,
                "dims": dims,
            }),
        ))
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        ai_policy(config)
    }
}

pub struct Retrieve {
    pub ai: Arc<Ai>,
    pub vectors: Arc<dyn VectorStore>,
}

fn hit_json(h: &VectorHit) -> Value {
    json!({
        "source": h.source,
        "seq": h.seq,
        "text": h.text,
        "score": (f64::from(h.score) * 10_000.0).round() / 10_000.0,
    })
}

/// The hits as one block of text for a prompt, each under its source.
fn context(hits: &[VectorHit]) -> String {
    hits.iter()
        .map(|h| format!("[{}]\n{}", h.source, h.text))
        .collect::<Vec<_>>()
        .join("\n\n---\n\n")
}

#[async_trait]
impl NodeExecutor for Retrieve {
    async fn execute(
        &self,
        inputs: Ports,
        config: &Value,
        ctx: &NodeContext,
    ) -> Result<Ports, NodeError> {
        let c: RetrieveConfig = crate::config::parse(config)?;
        let collection = collection_name(&c.collection)?;
        let scope = scope_with_input(&ctx.scope, &inputs);
        let query = template::render(&c.query, &scope)?;
        let query = query.trim();
        if query.is_empty() {
            return Err(NodeError::new("the query is empty"));
        }
        let e = embed(&self.ai, &c.provider, &c.model, query, ctx).await?;
        let vector: Vec<f32> = e.vector.into_iter().map(|x| x as f32).collect();
        let k = usize::try_from(c.top_k.clamp(1, 50)).unwrap_or(4);
        let store = self.vectors.clone();
        let hits = blocking(move || store.search(&collection, &vector, k)).await?;
        let hits: Vec<VectorHit> = hits
            .into_iter()
            .filter(|h| f64::from(h.score) >= c.min_score)
            .collect();
        let mut ports = out("out", hits.iter().map(hit_json).collect());
        ports.insert("context".into(), Value::String(context(&hits)));
        Ok(ports)
    }

    fn policy(&self, config: &Value) -> RunPolicy {
        ai_policy(config)
    }
}

/// The provider and model fields both nodes share.
fn embed_fields() -> Vec<(&'static str, Value)> {
    use crate::schema::*;
    vec![
        (
            "provider",
            about(
                choice(
                    "Provider",
                    &["default", "openrouter", "anthropic", "openai", "ollama"],
                    "default",
                ),
                "“default” follows the model name. OpenAI and Ollama offer embeddings.",
            ),
        ),
        (
            "model",
            about(
                suggest(
                    text("Model", "text-embedding-3-small", None),
                    &[
                        "text-embedding-3-small",
                        "text-embedding-3-large",
                        "nomic-embed-text",
                        "mxbai-embed-large",
                    ],
                ),
                "Index and retrieve with the same model: vectors from different models can't be compared.",
            ),
        ),
    ]
}

/// This module's node types, in palette order.
pub(super) fn builtins() -> Vec<crate::Builtin> {
    use crate::Builtin;
    use crate::schema::*;
    use flow_core::NodeCategory::*;
    use flow_core::PortType::*;

    let collection = || {
        (
            "collection",
            about(
                text("Collection", "notes", None),
                "A name for this set of documents. Index and Retrieve nodes with the same name share it.",
            ),
        )
    };
    let mut index_fields = vec![
        collection(),
        (
            "mode",
            about(
                choice("Mode", &["upsert", "remove"], "upsert"),
                "“upsert” replaces each source's chunks with the new ones; “remove” drops the source from the collection.",
            ),
        ),
        (
            "source",
            about(
                placeholder(text("Source", "", Some("template")), "{{ input.path }}"),
                "Names the input's document, usually its file path. Items that carry a `source` (a folder from Parse) keep their own.",
            ),
        ),
    ];
    index_fields.extend(embed_fields());
    index_fields.extend([
        (
            "chunkSize",
            about(
                integer("Chunk size", 100, 20_000, 800),
                "Characters per chunk. Paragraphs stay whole where they fit.",
            ),
        ),
        (
            "overlap",
            about(
                integer("Overlap", 0, 10_000, 100),
                "Characters each chunk repeats from the one before.",
            ),
        ),
    ]);

    let mut retrieve_fields = vec![
        collection(),
        (
            "query",
            about(
                text("Query", "{{ input }}", Some("template")),
                "What to look for. Outputs the closest chunks on `out` and them as one block of text on `context`.",
            ),
        ),
    ];
    retrieve_fields.extend(embed_fields());
    retrieve_fields.extend([
        ("topK", integer("Results", 1, 50, 4)),
        (
            "minScore",
            about(
                number("Minimum score", -1.0, 1.0, 0.0),
                "Drops chunks less similar than this (cosine, 1 is identical).",
            ),
        ),
    ]);

    vec![
        Builtin::runs(
            cfg(
                io(
                    def(
                        "data.index",
                        "Index",
                        Data,
                        "Chunk, embed and store text for retrieval",
                        "database",
                    ),
                    vec![port("in", "Documents", Any)],
                    vec![port("out", "Indexed", Object)],
                ),
                index_fields,
            )
            .summary("collection"),
            |deps| {
                Arc::new(Index {
                    ai: deps.ai.clone(),
                    vectors: deps.vectors.clone(),
                    fs: deps.fs.clone(),
                })
            },
        ),
        Builtin::runs(
            cfg(
                io(
                    def(
                        "data.retrieve",
                        "Retrieve",
                        Data,
                        "Find the stored chunks closest to a query",
                        "search",
                    ),
                    vec![port("in", "Query", Any)],
                    vec![
                        port("out", "Matches", List),
                        port("context", "Context", Text),
                    ],
                ),
                retrieve_fields,
            )
            .summary("collection"),
            |deps| {
                Arc::new(Retrieve {
                    ai: deps.ai.clone(),
                    vectors: deps.vectors.clone(),
                })
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryVectors;
    use flow_ai::testing::HashEmbedder;

    #[test]
    fn chunks_keep_paragraphs_and_overlap() {
        let text = "Alpha one.\n\nBeta two.\n\nGamma three.";
        assert_eq!(
            chunk_text(text, 100, 0),
            ["Alpha one.\n\nBeta two.\n\nGamma three."]
        );
        assert_eq!(
            chunk_text(text, 22, 0),
            ["Alpha one.\n\nBeta two.", "Gamma three."]
        );
        assert_eq!(
            chunk_text(text, 22, 5),
            ["Alpha one.\n\nBeta two.", "two.\n\nGamma three."]
        );
        let long = "word ".repeat(30);
        let chunks = chunk_text(&long, 20, 0);
        assert!(chunks.iter().all(|c| c.chars().count() <= 20), "{chunks:?}");
        assert_eq!(chunks.join(" ").split_whitespace().count(), 30);
        assert!(chunk_text("  \n\n ", 100, 10).is_empty());
    }

    fn nodes() -> (Index, Retrieve) {
        let ai = Arc::new(Ai::with_provider(Arc::new(HashEmbedder)));
        let vectors: Arc<dyn VectorStore> = Arc::new(MemoryVectors::default());
        (
            Index {
                ai: ai.clone(),
                vectors: vectors.clone(),
                fs: FsPolicy::default(),
            },
            Retrieve { ai, vectors },
        )
    }

    #[tokio::test]
    async fn indexes_then_retrieves_the_matching_chunk() {
        let (index, retrieve) = nodes();
        let ctx = NodeContext::detached(json!({}));
        let notes = json!([
            { "source": "garden.md", "text": "Tomatoes need full sun and deep watering twice a week." },
            { "source": "bikes.md", "text": "Pump road bike tyres to 80 psi before long rides." },
        ]);
        let got = index
            .execute(out("in", notes), &json!({}), &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"]["chunks"], json!(2));
        assert_eq!(got["out"]["sources"], json!(["garden.md", "bikes.md"]));

        let top = json!({ "topK": 1 });
        let ask = |q: &'static str| retrieve.execute(out("in", json!(q)), &top, &ctx);
        let got = ask("what pressure for my bike tyres?").await.unwrap();
        assert_eq!(got["out"][0]["source"], json!("bikes.md"));
        assert!(
            got["context"]
                .as_str()
                .unwrap()
                .starts_with("[bikes.md]\nPump")
        );

        // Re-indexing a source with a source template replaces it.
        let got = index
            .execute(
                out(
                    "in",
                    json!("Tomatoes prefer afternoon shade in hot climates."),
                ),
                &json!({ "source": "garden.md" }),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(got["out"]["sources"], json!(["garden.md"]));
        let got = ask("tomatoes shade").await.unwrap();
        assert!(got["out"][0]["text"].as_str().unwrap().contains("shade"));

        // Removing it leaves only the bikes.
        let got = index
            .execute(
                out("in", json!({ "path": "garden.md" })),
                &json!({ "mode": "remove", "source": "{{ input.path }}" }),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(got["out"]["removed"], json!(1));
        let got = ask("tomatoes shade").await.unwrap();
        assert_eq!(got["out"][0]["source"], json!("bikes.md"));

        // A floor on the score drops weak matches.
        let got = retrieve
            .execute(
                out("in", json!("tomatoes")),
                &json!({ "minScore": 0.5 }),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(got["out"], json!([]));
        assert_eq!(got["context"], json!(""));
    }

    #[tokio::test]
    async fn bad_input_and_settings_are_explained() {
        let (index, retrieve) = nodes();
        let ctx = NodeContext::detached(json!({}));
        let err = index
            .execute(out("in", json!(3)), &json!({}), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("should be text"), "{err}");
        let err = index
            .execute(out("in", Value::Null), &json!({}), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("nothing to index"), "{err}");
        let err = index
            .execute(out("in", json!("x")), &json!({ "collection": " " }), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("name the collection"), "{err}");
        let err = retrieve
            .execute(out("in", json!("  ")), &json!({}), &ctx)
            .await
            .unwrap_err();
        assert!(err.0.contains("query is empty"), "{err}");
        // Nothing indexed yet: no hits, not an error.
        let got = retrieve
            .execute(out("in", json!("q")), &json!({}), &ctx)
            .await
            .unwrap();
        assert_eq!(got["out"], json!([]));
    }
}
