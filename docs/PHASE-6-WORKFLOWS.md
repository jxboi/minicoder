# Phase 6 workflow example: Notes Q&A

Phase 6 of `CAPABILITIES-PLAN.md` adds documents and retrieval. **Notes Q&A** answers questions from a folder of notes. It is three small workflows, and together they use every new piece:

- **Parse document** (`data.parse`)
- **Index** (`data.index`)
- **Retrieve** (`data.retrieve`)
- Display's new **table** format

```
Index notes       Index (Manual) → Read the folder (Parse document) → Index notes (Index)

Keep notes fresh  Notes change (File watcher) → Each change (Transform) → For each file (Loop) → Removed? (Switch)
                                                                                       ├─ case:delete → Drop from index (Index, remove)
                                                                                       └─ default     → Read the file (Parse document) → Re-index (Index)

Ask my notes      Question (Manual) → Find notes (Retrieve) ─ context → Answer (Prompt) → Answer (Display, text)
                                                           └ out     → Matching notes (Display, table)
```

The graphs live in `crates/flow-engine/examples/notes/mod.rs`. `cargo test -p flow-engine --test notes_qa` runs all three in CI with no network and no keys:

- Files are confined to a temporary folder.
- Embeddings come from `flow_ai::testing::HashEmbedder`. It's a deterministic stand-in that hashes words into 256 slots, so notes that share words with the question score highest.
- The answer is a scripted reply.

## Run from a terminal

```sh
cargo run -p flow-engine --example notes_qa -- "$(mktemp -d)"
```

The example writes three notes into `notes/` in the folder: `garden.md`, `bikes.md` and `home/wifi.txt`. Then it does the following:

1. Indexes the folder. You'll see `"chunks": 3`, one per note, because each is shorter than a chunk.
2. Asks "How hard should I pump my bike tyres?". **Matching notes** lists `bikes.md` first. Its text, "Pump road bike tyres to 80 psi…", is what the Prompt node receives.
3. Edits `garden.md`, deletes `bikes.md`, and sends both changes through **Keep notes fresh** as one file-watcher batch. `garden.md` is re-indexed with its new text, `bikes.md` is removed, and the chunks left are from `garden.md` and `wifi.txt`.

## What each node does

- **Parse document** reads its input, or a file or folder under the same allowed folders as Read file (`FsPolicy`).
  - **CSV** becomes a table, a list of rows. With **First row is headers** on, each row is an object keyed by the header. Cells that read as numbers become numbers, but values like `02134` and `+1` stay text.
  - **PDF** becomes text, through `pdf-extract`.
  - **DOCX** becomes text: each paragraph is a line, and table cells are separated by tabs.
  - **HTML** becomes readable text without scripts or styles, through `html2text`.
  - **auto** goes by the file extension. For input it looks at the content: `%PDF-` means PDF, a ZIP header means DOCX, and a leading `<html>` means HTML.
  - Empty **Path** parses the input. That can be text, or `{ "base64": "…" }` for binary documents.
  - A folder gives `[{ source, text }]`, one item per supported file (`.md`, `.txt`, `.csv`, `.pdf`, `.docx`, `.html` and similar). It recurses, skips hidden files, and stops at 500 files or 50 MB. Each file is checked against the allowed folders on its own, so a symlink can't lead out.
  - Files over 10 MB are refused.
- **Index** splits text into chunks of about **Chunk size** characters. Paragraphs stay whole where they fit. Each chunk repeats up to **Overlap** characters from the one before.
  - It embeds every chunk through the same provider path as **Embed** (`Provider::embed`, OpenAI or Ollama).
  - It files the chunks under their **source** in the named **collection**. Input items that carry a `source` keep it, like folder output from Parse. Otherwise the **Source** template names it, for example `{{ item.path }}`.
  - Indexing a source again replaces its chunks, so editing a note never leaves stale text behind.
  - **Mode** `remove` drops a source instead.
  - Output: `{ collection, sources, chunks, model, dims }`.
- **Retrieve** embeds **Query** with the same model and returns the **Results** closest chunks by cosine similarity.
  - `out` is `[{ source, seq, text, score }]`.
  - `context` is the same chunks as one block of text, each under `[source]`, ready for a prompt.
  - **Minimum score** drops weak matches. An empty collection gives no matches rather than an error.
  - Index and retrieve with the same model. Vectors of a different length are refused with a message that says to re-index.
- **Display** with **Format** `table` shows a list of objects, or a list of lists, as a table on the Preview page:
  - Click a header to sort ascending, then descending, then unsorted. Numbers sort as numbers, and blanks go last.
  - Type in **Filter rows** to keep rows where any cell contains the text.
  - The copy button copies the rows shown as CSV, and the download button saves them as `<title>.csv`.

## Where vectors are kept

| | Store |
|---|---|
| Desktop app | The app's SQLite database (`minicoder.db`), table `vector_chunks`, added by store migration 5 |
| Tests, examples, `NodeDeps::new` | In memory (`flow_nodes::MemoryVectors`) |

Each chunk row holds the collection, source, position, text, model, vector length, and the vector as little-endian `f32` bytes.

A search scores every chunk in the collection in Rust. A folder of notes is a few thousand chunks, which takes milliseconds.

The plan called for `sqlite-vec`. Loading a SQLite extension from Rust means registering its C entry point through `unsafe` FFI (`sqlite3_auto_extension`), and the workspace sets `unsafe_code = "forbid"`, which a crate can't relax. The nodes only see the `VectorStore` trait in `flow-nodes`. If collections grow past brute force, an indexed store can replace this one in `src-tauri` without touching the nodes.

Layering stays as `scripts/check-layers.mjs` describes:

- `flow-core` defines the shared types (`flow_core::vector`).
- `flow-nodes` defines the trait.
- `flow-store` stores the rows.
- `src-tauri` joins them (`impl VectorStore for Db` in `src-tauri/src/db.rs`, wired in `manage_services`).

## Try it in Minicoder

1. Put some notes in `~/Minicoder/notes`.
2. In Settings → AI providers, set up an embedding model. Either:
   - run `ollama pull nomic-embed-text` and keep the model `nomic-embed-text`, or
   - add an OpenAI key and set each node's model to `text-embedding-3-small`.
3. Build **Index notes** and run it once.
4. Build **Keep notes fresh** and turn its triggers on. The watcher's folder is `~/Minicoder/notes`, with subfolders included and created, changed and removed files all on. Saving a note re-indexes it, and deleting one removes it.
5. Build **Ask my notes**, then ask questions in Preview. The answer shows as text and the matches show as a table you can sort, filter and export.

The simulator build (`pnpm dev:ui:sim`) simulates the three nodes. Parse returns sample content for paths, Index keeps collections in memory for the session, and Retrieve ranks by shared words.

## Limits

- One run indexes at most 5,000 chunks, and embeds them one request at a time.
- PDFs with scanned pages have no text to extract; there's no OCR.
- Legacy `.doc` files aren't read, only `.docx`.
- The watcher's **Debounce** groups quick saves into one batch. The Loop handles each change in the batch in order (concurrency 1).
