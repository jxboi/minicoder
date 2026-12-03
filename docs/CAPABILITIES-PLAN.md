# Capabilities expansion plan

M0–M6 shipped a working builder: 23 node types, an engine with retries/timeouts/parallel branches, four triggers, a copilot, and a Preview page. The architecture plan (`ARCHITECTURE-PLAN.md`) made adding capabilities cheap: one file per node, `NodeDeps`, a shared `Runtime`, one validator, typed configs. This plan spends that leverage.

The aim is to move Minicoder from "can call an API and an LLM" to "can do real work on its own": reach the user's tools and data safely, compose and reuse workflows, pause for a human, and run outside the desktop window.

## Status

Checked against the code on 2026-12-03 (`claude/phase-7-4-plugins-557866`). Phases 1–6 have shipped, as have the CLI (7.1), the HTTP server (7.2), `.minicoder` bundles with the templates gallery (7.3) and plugin nodes on wasmtime (7.4, see `PHASE-7-PLUGINS.md`). What's left:

- **OAuth2 connections** (Phase 2.5). Bearer, basic and header connections work; there is no OAuth flow.
- **`data.search`** (Phase 4.2, optional). No search provider node.
- **Bundles** (from 7.3): a bundle carries connection and MCP server names and kinds, not their host allowlists or commands, so the importer fills those in; templates are the `docs/examples` workflows only. See `PHASE-7-BUNDLES.md`.
- **Retiring `ui/src/lib/simulate*.ts`** (from 7.2). `pnpm dev:ui` now runs on `flow-server` with the examples seeded (`serve --seed`), and so do the screenshot workflow and `bench:ui`. The simulators remain as `pnpm dev:ui:sim`, for AI screenshots with no keys; deleting them needs a demo AI provider. See `PHASE-7-SERVER.md`.
- **Open decisions** #1 and #4. `flow-mcp` is a client only. #3 is resolved: plugins are WASM.

Each phase below ends with a **Shipped** or **Status** line recording what was built and where it differs from the plan.

## Where things stood at the start

| Area | Then | Gap |
|---|---|---|
| Catalog | 19 runnable kinds | `logic.switch`, `output.write_file`, `output.notify`, `ai.embed` are palette-only (`catalog.rs` test pins the list) |
| Secrets | AI keys in the keychain (`flow-ai/keys.rs`) | HTTP auth goes in plain `headers` config, so it's saved in SQLite and shows in traces |
| Composition | One workflow = one graph | No sub-workflows, no calling a workflow as an agent tool, no per-node error branch |
| Agent | Tools = nodes wired to the Tools port | No MCP, no built-in file/web tools, no memory across runs |
| Run model | A run lives in memory until it finishes | Can't pause, wait for approval, or survive an app restart |
| Data | HTTP, JSON parse, Transform, Code (Rhai) | No file reading/parsing, no tables, no vector search |
| Where it runs | Tauri window only | No CLI, no server, no shareable package |

## Principles

- **Every new node starts with a typed config** (`flow_nodes::config`), not `config["key"]`. New nodes are the cheapest place to finish step 4 of the architecture plan.
- **Services go through `NodeDeps`.** A node never reaches for a global client, path or keychain.
- **Anything that touches the outside world is scoped.** File nodes use a sandbox root, secrets are references, and network nodes show their host in the trace.
- **The copilot learns each capability in the same PR.** A node it can't place is a node most users won't find.
- **Each phase ends with an example workflow** in `docs/`, like `M6-WORKFLOWS.md`, run in CI where it needs no network.

---

## Phase 1: finish the catalog (S)

Close the four `planned` kinds. Each is one file plus one `NodeDeps` field at most.

| Node | Work | `NodeDeps` addition |
|---|---|---|
| `logic.switch` | Match `value` against N cases → one output port per case plus `default`. Port list derived from config, like Loop's. | none |
| `output.write_file` | Write/append text or JSON. Path must resolve inside an allowed root. Returns the written path. | `fs: FsPolicy { roots, default_root }` |
| `output.notify` | Desktop notification via `tauri-plugin-notification`. | `notifier: Arc<dyn Notifier>` (no-op in tests/CLI) |
| `ai.embed` | `Provider::embed` on OpenAI + Ollama; Anthropic returns "not supported" with a hint. Output `{ vector, model, dims }`. | none (uses `ai`) |

Add `data.read_file` alongside `write_file`; it shares the `FsPolicy`.

**Done when** the `planned` list in `catalog.rs` is empty and every kind has an executor test.

**Shipped:** all five nodes. The catalog test now asserts that every built-in kind has an executor. Example: `PHASE-1-WORKFLOWS.md`.

## Phase 2: connections and secrets (M) — unlocks every integration

1. **`Connection` model in `flow-core`**: `{ id, name, kind: bearer | basic | header | oauth2, host_allowlist }`. The secret value lives in the keychain under the connection id; SQLite stores only metadata.
2. **Reference, don't inline.** HTTP gets an `auth` field (a connection picker). Templates gain `{{ secrets.<name> }}`, resolved only inside executors, never in `Scope` snapshots sent to the UI.
3. **Redaction.** `Recorder` masks any resolved secret string in inputs, outputs and errors before a trace is saved or streamed. One test asserts a secret never reaches `RunRecord` JSON.
4. **Settings → Connections** pane, reusing the AI-keys UI. The copilot can reference connections by name but never sees values.
5. **OAuth2 (later in the phase)**: loopback redirect on the existing webhook server, refresh tokens in the keychain. Start with GitHub and Google since examples already lean on them.

**Done when** the repo-health and HN-digest examples run with no secret in their saved graph.

**Shipped** except OAuth2 (step 5): the `Connection` model (`flow-core/src/connection.rs`), keychain secrets, HTTP auth through a connection picker, `{{ secrets.* }}`, a `Redactor` that masks secrets in every run event, the Settings → Connections pane, and copilot support by name. The repo-health fixture authenticates through a connection. There is no Phase 2 walkthrough doc.

## Phase 3: composition (M) — built on `flow-runtime`

1. **`flow.call` node (sub-workflow).** Picks a workflow by id, maps input, runs it through `Runtime::start` with `RunTrigger::Parent { run_id, node_id }`, and returns the child's Display outputs (or a chosen node's output). The child run is saved and linked; the trace shows "open child run". Recursion depth capped (default 8).
2. **Workflows as agent tools.** A `flow.call` wired to an agent's Tools port exposes the child's Manual-trigger input schema as the tool schema. This turns a library of small workflows into an agent's toolbox with no new concepts.
3. **Error ports.** An opt-in `onError` output on every node (a `RunPolicy` flag, not per-node code). When set, a failure routes `{ error, input }` there instead of failing the run. The engine's skip logic already handles untaken branches.
4. **Loop upgrades.** "Collect results" mode (Loop + its body → array), `continue on item failure`, and a batch size.

**Done when** an example agent calls two sub-workflows as tools and a failing HTTP step is handled on its error branch.

**Shipped:** all four steps. The node is `logic.call_workflow`, not `flow.call`; depth is capped at 8. Loop has `batch_size`, `collect` and `continue_on_error`. Example: `PHASE-3-WORKFLOWS.md` (Trip Planner).

## Phase 4: agent reach (M–L)

1. **MCP client in `flow-ai`** (`rmcp` crate, stdio + streamable HTTP). Settings lists MCP servers; each server's tools appear (a) as tools an Agent can use via an `ai.mcp_tools` node on its Tools port, and (b) as a standalone `data.mcp_call` node. Server processes are owned by the app, started lazily, and shared across runs.
2. **Built-in tool nodes** that are safe by construction: `data.fetch_page` (URL → readable text), `data.read_file`/`list_dir` under `FsPolicy`, `data.search` if a search provider is configured.
3. **Memory.** `data.kv_get` / `data.kv_set` backed by a SQLite table scoped per workflow (optionally global). Gives scheduled workflows state between runs ("only report new items").
4. **Attachments.** Let `ai.prompt`/`ai.agent` accept files and images (`Part::Image`, `Part::Document`) so a file-watch trigger can feed a PDF or screenshot straight to the model.
5. **Agent guardrails.** Per-agent max tool calls, max cost (uses existing token/cost tracking), and an "ask before calling" list that feeds Phase 5.

**Done when** an agent uses one MCP server and one sub-workflow in the same run, and the trace shows each tool call.

**Shipped** except `data.search`: the `flow-mcp` crate (stdio and streamable HTTP, secrets from connections), `ai.mcp_tools`, `data.mcp_call`, `data.fetch_page`, `data.list_dir`, `data.kv_get`/`data.kv_set`, image and document attachments, and `max_tool_calls`/`max_cost`. `ask_before` pauses the run through Phase 5's wait mechanism, so an answer survives a restart. Example: `PHASE-4-WORKFLOWS.md`.

## Phase 5: durable runs and human-in-the-loop (L) — the biggest engine change

Today a run is a future in memory. Pausing needs run state on disk.

1. **Checkpoint per node.** After each node finishes, the runtime persists completed outputs (it already records traces; add the scope needed to resume). A run gets a `Waiting` status.
2. **Resume.** `Runtime::resume(run_id, node_id, value)` rebuilds the plan, marks completed nodes from the checkpoint, and continues. Same mechanism gives "resume after app restart" and "re-run from node" for free (Preview already fakes the latter with pinned data).
3. **`flow.approve` node.** Pauses with a message and options; the run waits. Approve from the Preview page, a desktop notification action, or a signed link on the webhook server. Timeout → configurable branch.
4. **`flow.wait_for_webhook` node.** Pauses until a matching request arrives (correlation key templated from run data).
5. **Agent "ask before calling".** Uses the same pause, so a risky tool call shows up as an approval.

**Done when** a run paused on approval survives quitting and reopening the app, then completes. **Shipped:** the nodes are `logic.approve` and `logic.wait_for_webhook`, and the example and its limits are in `PHASE-5-WORKFLOWS.md`.

## Phase 6: data and retrieval (M)

1. **Parsers**: `data.parse` for CSV, PDF text, DOCX, HTML → text/table. Pure Rust crates where possible.
2. **Table output**: Display `format: table` with sort/filter in Preview; CSV export.
3. **Local vector store**: `sqlite-vec` in the existing database. Nodes `data.index` (text → chunks → `ai.embed` → upsert into a named collection) and `data.retrieve` (query → top-k). Enough for "answer from my folder of notes" with a file-watch trigger keeping it fresh.

**Shipped:** `data.parse` (CSV, PDF, DOCX, HTML), Display `format: table` with sort, filter and CSV export, and `data.index`/`data.retrieve`. Vectors are `f32` blobs in a `vector_chunks` table, and a search scores every chunk in the collection, instead of using `sqlite-vec`: loading that extension needs `unsafe` FFI, which the workspace forbids (`flow-store/src/vectors.rs`). Example: `PHASE-6-WORKFLOWS.md` (Notes Q&A).

## Phase 7: run anywhere and extend (L, incremental)

1. **Headless CLI** (`minicoder run <workflow.json|id> --input ...`, `minicoder serve` for triggers). Built on `AppServices`; no new logic. Also the cheapest way to run examples in CI. *Done:* `minicoder-cli run | serve | list` on the new `flow-app` crate (`AppServices`), which the desktop app now builds on too; see `PHASE-7-CLI.md`. The binary is `minicoder-cli` because the desktop binary already owns `minicoder`.
2. **`flow-server`** (axum): the same commands over HTTP/SSE. Serves the dev UI (retiring `simulate*.ts`, architecture step 4) and is the base for a hosted build (Open decision #1). *Done:* every desktop command as `POST /api/<command>`, run events and app events over SSE, served by `minicoder-cli serve --http <port>` (localhost by default, optional token, optional `--ui dist`). `pnpm dev:ui` runs the dev UI on it, with the examples seeded; the simulators remain as `pnpm dev:ui:sim` for offline AI. See `PHASE-7-SERVER.md`.
3. **Export/import**: a `.minicoder` bundle (graph + connection *names*, never values) and a templates gallery built from the `docs/` examples. *Done:* a versioned JSON bundle (`flow_core::Bundle`) with the workflow, the sub-workflows its Call workflow nodes run (new ids on import, calls rewritten), and the connections, MCP servers and node kinds it needs, by name. Import validates, saves, and reports what's missing without failing. `flow_app::bundle` is called by Tauri commands (with save/open dialogs), `flow-server` endpoints and `minicoder-cli export | import | templates`. The gallery is built at compile time from `docs/examples`, and the copilot can point "describe" at a template. See `PHASE-7-BUNDLES.md`.
4. **Plugin nodes via WASM** (`wasmtime` + WIT): a plugin ships a descriptor (same JSON Schema the UI already renders) and an `execute` export. Host functions limited to HTTP through connections and `FsPolicy` file access. This is the long-term answer to "add a node without rebuilding the app". *Done:* the `node-plugin` world in `wit/plugin.wit` (exports `describe` and `execute`; imports only `http-fetch` through a connection, `read-file`/`write-file` under `FsPolicy`, and `log`), hosted by the new `flow-plugins` crate with no WASI, a fresh instance per execution, epoch time limits (which also honor Stop), a memory cap and output caps. Plugin nodes register as `plugin.<id>.<kind>` next to the built-ins, so the validator, inspector, engine, copilot, CLI (`plugins list | install | remove`) and server all see them. Settings → Plugins installs and removes them. Example: `plugins/text-tools` with a prebuilt `docs/examples/plugins/text-tools.wasm`. See `PHASE-7-PLUGINS.md`.

**Status:** 7.1–7.4 shipped. Since 7.2, `pnpm dev:ui` runs on the server; the simulators remain as `pnpm dev:ui:sim` for offline AI, and have no bundles, templates or plugins.

---

## Order and size

| Phase | Size | Needs | Why this position | Status |
|---|---|---|---|---|
| 1 Finish catalog | S | — | Quick wins; establishes `FsPolicy` used later | Shipped |
| 2 Connections & secrets | M | — | Every integration and MCP server needs it; fixes secrets-in-graph today | Shipped, except OAuth2 |
| 3 Composition | M | `flow-runtime` (done) | Highest leverage per line of code | Shipped |
| 4 Agent reach | M–L | 2, 3 | MCP needs connections; workflows-as-tools needs 3 | Shipped, except `data.search` |
| 5 Durable runs | L | 3 | Hardest; do once composition settles the run-linking model | Shipped |
| 6 Data & retrieval | M | 1 (`embed`) | Independent of 4–5; can run in parallel with them | Shipped |
| 7 Run anywhere | L | 2 (no secrets in bundles) | CLI can start any time after 2 | Shipped |

Phases 1 and 2 touch disjoint files and can run in parallel. 6 can run alongside 4 or 5. The CLI from 7 can start as soon as 2 lands.

## Open decisions

1. **MCP scope**: client only (consume servers) or also expose Minicoder workflows *as* an MCP server so Claude Code/Desktop can call them? The server side is small now that `logic.call_workflow` exists and is a strong distribution story. Today `flow-mcp` is a client only.
2. ~~**Durable runs**: checkpoint-and-replay inside the current engine (recommended), or adopt an external durable-execution library?~~ **Resolved in Phase 5:** checkpoint-and-replay inside the current engine. See `PHASE-5-WORKFLOWS.md`.
3. ~~**Plugins**: WASM (safe, portable, more work) vs. "a subprocess speaking JSON over stdio" (fast to build, weaker isolation)?~~ **Resolved in Phase 7.4:** WASM components on wasmtime, with the WIT interface as the security boundary. See `PHASE-7-PLUGINS.md`.
4. **Hosted build**: still desktop-first? Phase 7.2 keeps the door open either way, but OAuth redirect and approval links get simpler with a stable public URL.
