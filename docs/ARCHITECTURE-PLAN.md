# Architecture improvement plan

Goal: make the next milestones (M6 triggers, more node types, a possible hosted/axum build from Open decision #1) cheap to add, and keep the crates from drifting apart. Each step below says what to change, why, and how to tell it's done. They are ordered so each phase is mergeable on its own and nothing needs a big-bang rewrite.

## Status (branch `arch/phase-1`)

| Step | State |
|---|---|
| 0 Land in-flight work | Done |
| 1.1 + 1.2 Node co-location, `NodeDeps`, `kinds` | Done. `catalog.json` unchanged; a test pins the planned-only kinds |
| 1.3 Run types to `flow_core::run` | Done. `flow-store` depends on `flow-core` only |
| 1.4 Layering check | Done. `pnpm check:layers`, in CI |
| 2.1 `flow-runtime` | Done. The Run button and triggers share one `Runtime` |
| 2.2 Split `src-tauri`, store off the main thread | Done. `Db::call` uses `spawn_blocking`. Run saves stay synchronous in the event sink, so the UI hears `runFinished` only after the run is saved |
| 3.1 One validator | Done. `flow_core::check`. Runs now also fail on schema-breaking configs. `Invalid` still carries strings, not `Issue`s |
| 4 Typed configs | Pilot: Display and Delay use `flow_nodes::config::parse`. The rest move one at a time via `config::TYPED`. `schemars` generation is not adopted yet |
| 4 Store versioning | Done. The graph JSON has a `version`. Newer graphs are refused, and v1 workflows load and re-save |
| 4 Retire TS simulators (dev server) | Not started. Needs an axum adapter over the same services plus `ipc.ts` changes. Do it with someone at the UI |
| 4 Generated command bindings | Not started. Same reason |

## Where things stood

```
flow-core ◄── flow-ai          (independent)
   ▲  ▲          ▲
   │  └── flow-nodes ──────────┘   (re-exports flow_ai)
   │          ▲
   ├── flow-engine (Plan, Run, Recorder, RunRecord, RunEvent)
   │          ▲
   ├── flow-store ──► flow-engine     ◄─ storage depends on the executor
   ├── flow-copilot (core, nodes, ai)
   └── src-tauri: 30 commands + state + run orchestration in one 567-line lib.rs
       (858 lines on the M6 branch, plus flow-trigger)
```

The crates are small and well tested, and descriptors-as-source-of-truth already works. The problems are the seams between crates:

| # | Problem | Evidence |
|---|---|---|
| 1 | **A node type lives in three places.** The descriptor is in a 781-line `defs()` list, the executor comes from a string `match` in `nodes/mod.rs`, and summary fields sit in a `SUMMARY_FIELDS` side table. If they drift apart, the result is a silent "can't run yet" at plan time. | `flow-nodes/src/catalog.rs`, `flow-nodes/src/nodes/mod.rs:executor` |
| 2 | **Storage depends on the engine.** `flow-store` imports `RunRecord`, `RunSummary` and `RunStatus` from `flow-engine`, so any engine change rebuilds and re-couples persistence. | `flow-store/src/lib.rs:9`, `flow-store/Cargo.toml` |
| 3 | **Run orchestration is duplicated.** "Start a run, feed a `Recorder`, save on `RunFinished`, track a cancel token" is written once in the `run_workflow` command and again in `flow-trigger`'s `TriggerHub` on the M6 branch. A third caller (an HTTP server or a sub-workflow node) would copy it again. | `src-tauri/src/lib.rs:171-224`, M6 `flow-trigger/src/lib.rs:675-704` |
| 4 | **The Tauri crate is both transport and application.** Commands, state structs, AI settings and run bookkeeping all live in one file. Synchronous rusqlite runs behind `Arc<Mutex<Store>>` inside async commands. | `src-tauri/src/lib.rs` |
| 5 | **Validation is implemented twice.** The engine (`Plan::build`: validate, ports, "can't run", humanize to `Invalid(Vec<String>)`) and the copilot (`check.rs`: its own `Catalog` index, JSON-Schema config checks, repair) each do it. The UI gets strings from one and `Issue`s from the other. | `flow-engine/src/plan.rs:62`, `flow-copilot/src/check.rs` |
| 6 | **Node config is stringly typed.** Executors read `config["key"].as_str()` against hand-written JSON Schemas, so schema and code can disagree without any test noticing. | `nodes/mod.rs:text`, `exec.rs:RunPolicy::from_config` |
| 7 | **The UI has a second engine and a second copilot.** `simulate.ts` (371 lines) and `simulate-copilot.ts` (559 lines) re-implement Rust behaviour for `pnpm dev:ui` and will drift with every feature. | `ui/src/lib/simulate*.ts` |
| 8 | **Well-known kinds are bare strings across crates.** | `flow-copilot/src/lib.rs:617` (`"trigger.manual"`) |

## Target shape

```
flow-core      model + rules: Workflow, NodeDescriptor, Issue, validate(),
               config-schema check, run-record types (RunRecord, NodeTrace,
               RunSummary, RunStatus)
flow-ai        providers (unchanged)
flow-nodes     one module per node type = descriptor + executor; Registry
flow-engine    Plan + Run + RunEvent + Recorder (pure execution)
flow-store     SQLite; depends on flow-core only
flow-runtime   NEW: Runtime { engine, runs, history } — start/cancel/subscribe,
               records + persists every run, whoever started it
flow-trigger   depends on flow-runtime, not on engine+store internals
flow-copilot   uses flow-core validation; owns prompting/repair only
src-tauri      thin adapter: commands/{workflow,run,ai,copilot,trigger}.rs
(later) flow-server  axum adapter over the same Runtime/AppServices
```

Rule: arrows point down only, and adapters (`src-tauri`, a future server) contain no business logic.

---

## Phase 0: land in-flight work first

- Done. M6 landed through PR #8, its leftover examples through PR #10, and the pending copilot schema fix is committed on `arch/phase-1`. Start every refactor branch from `main`. Some line references above come from the pre-M6 tree and will have shifted.

## Phase 1: cheap structural fixes (low risk, high leverage)

**1.1 Co-locate each node type.** *(fixes #1, #8)*
- Add a `NodeType` trait in `flow-nodes`: `fn descriptor() -> NodeDescriptor` and `fn build(deps: &NodeDeps) -> Arc<dyn NodeExecutor>`. Move each descriptor out of `catalog.rs` into its node's module next to the executor. `x-summary` becomes a descriptor field or builder call, which removes the side table.
- `Registry::builtin_with` iterates one `BUILTIN: &[&dyn NodeType]` list. Nodes that are planned but not implemented say so explicitly (`planned: true`) instead of falling out of a `match`.
- Move the schema helpers (`text`, `choice`, `number`…) into `flow-nodes::schema` as a small builder.
- Add `pub mod kinds { pub const MANUAL: &str = "trigger.manual"; … }` and use it in copilot, engine and tests.
- Done when adding a node means one new file plus one list entry, and a test fails if a non-`planned` kind has no executor.

**1.2 Introduce `NodeDeps`.** *(prepares #1 for growth)*
- Replace `builtin_with(Arc<Ai>)` with `builtin_with(NodeDeps { ai, http: reqwest::Client, fs_root, … })`. Write file, Notify and Embed nodes then add a field instead of changing every constructor signature.

**1.3 Move run-record types into `flow-core`.** *(fixes #2)*
- Move `RunRecord`, `RunSummary`, `NodeTrace`, `TokenUsage`, `RunStatus` and `NodeStatus` to `flow_core::run`. `Recorder` and `RunEvent` stay in the engine.
- `flow-store` then depends only on `flow-core`. `flow-engine` re-exports the moved types so callers don't break.
- Done when `cargo tree -p flow-store` shows no `flow-engine`.

**1.4 Enforce layering in CI.**
- Add a test or script over `cargo metadata` that asserts the allowed dependency edges from "Target shape", so regressions fail CI instead of review.

## Phase 2: one runtime, thin adapters

**2.1 Extract `flow-runtime`.** *(fixes #3, the main enabler)*
- `Runtime::start(workflow, input, options, origin: RunOrigin) -> RunId`, `cancel(id)`, `subscribe(id) -> broadcast::Receiver<RunEvent>`, `active()`.
- It owns the engine, the active-run map and recording. History goes through a `RunHistory` trait (`save_run`, `load_run`, `list_runs`) that `flow-store` implements. Tests use an in-memory implementation.
- Events fan out over a `tokio::sync::broadcast`, so the UI window, the recorder and trigger status can all listen without nesting closures.
- `run_workflow` in Tauri becomes "start, then forward the subscription to the Channel". `TriggerHub` calls the same `Runtime` (its `RunTrigger` becomes the `RunOrigin`).
- Done when `Recorder::new` and `save_run` each appear in exactly one non-test place.

**2.2 Split `src-tauri`.** *(fixes #4)*
- Create `AppServices { store, ai, runtime, copilot, triggers }`, built in one `fn build(paths, keys) -> AppServices` that tests and a future server can reuse.
- Move commands into `commands/{workflow,run,ai,copilot,trigger}.rs`, each a few lines mapping IPC arguments to a service call. Use one `CmdError` type serialized for the UI.
- Move SQLite off the async workers: wrap `Store` in an actor (a dedicated thread plus an mpsc channel) or call `spawn_blocking`. The `Mutex<Store>` stops blocking tokio threads during run saves.
- Done when `lib.rs` is about 100 lines of wiring and no command body exceeds about 15 lines.

## Phase 3: one validator

**3.1 Unify validation in `flow-core`.** *(fixes #5)*
- Move `Issue { node, code, message }` to `flow-core`.
- Add `validate(workflow, catalog: &impl Describe) -> Vec<Issue>`, which covers structure, ports and config against schema (moved from `copilot/check.rs::check_config`/`check_value`). `Registry` implements `Describe`, so the copilot's private `Catalog` goes away.
- The engine's `Plan::build` calls it and adds only engine-specific checks ("can't run yet"). `Invalid` wraps `Vec<Issue>`, and humanizing node ids to labels happens once, at the edge.
- The copilot keeps only the *repair* pass on top.
- Done when the editor, Run button and copilot report the same issue for the same graph, and there is one schema-checking implementation.

## Phase 4: optional, when the pain shows

- **Typed node configs.** *(fixes #6)* Per node, `#[derive(Deserialize, JsonSchema)] struct HttpConfig`, with the descriptor's `config_schema` generated by `schemars` and UI hints (`widget`, `x-summary`) set through `#[schemars(extend(...))]`. Executors get a typed struct, so schema and code cannot disagree. Migrate one node at a time. The existing `config_schemas_are_ordered_objects_with_valid_defaults` test guards ordering and defaults.
- **Retire the TS simulators.** *(fixes #7)* With `AppServices` from 2.2, a small `flow-dev-server` (axum, local only) can expose the same commands over HTTP/SSE. `ipc.ts` then talks to it when not in Tauri, so `pnpm dev:ui` runs real Rust. Until then, add golden-fixture tests that run the same workflows through `simulate.ts` and the engine and compare event shapes.
- **Generate command bindings.** ts-rs already generates types. `tauri-specta` (or a hand-rolled macro) would generate the `ipc.ts` wrappers too, removing the last hand-synced layer.
- **Store migrations.** Keep the `MIGRATIONS` array but add a test that opens a v1 database fixture and migrates it. Version the `graph` JSON (a `schemaVersion` field) before Frames, triggers and other additions accumulate.

## Suggested order and size

| Step | Size | Blocks |
|---|---|---|
| 0 Merge M6 | S | everything |
| 1.1 + 1.2 Node co-location, NodeDeps | M | new nodes in M6+ |
| 1.3 Run types to core | S | 2.1 |
| 1.4 Layering check | S | none |
| 2.1 flow-runtime | M | hosted build, sub-workflows |
| 2.2 Split src-tauri, store off async | M | dev server |
| 3.1 Unified validation | M | none |
| 4.x Typed configs, dev server, bindings | L, incremental | none |

Steps 1.1, 1.3 and 1.4 touch disjoint files and can run in parallel. 2.1 needs 1.3, and 2.2 needs 2.1.
