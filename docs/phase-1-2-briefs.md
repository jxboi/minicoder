# Session briefs: capabilities Phase 1 and Phase 2

Start each brief as its own session in `minicoder`, with its own worktree cut from `arch/phase-1`. The two phases run in parallel. Both may add a field to `NodeDeps` in `crates/flow-nodes/src/builtin.rs`, so keep that change small to make the merge trivial. See `docs/CAPABILITIES-PLAN.md` for the full plan. It isn't committed yet, so commit it first if the sessions should be able to read it.

---

## Phase 1: finish the node catalog (branch `cap/phase-1-catalog`)

Make every catalog node runnable. Don't touch `nodes/http.rs`, `flow-ai/src/keys.rs`, the Recorder in `flow-engine`, or the template secrets work. Phase 2 owns those.

1. `logic.switch` (`crates/flow-nodes/src/nodes/logic.rs`, currently `Builtin::planned`): match the templated `value` against N configured cases. Give it one output port per case plus `default`, and derive the ports from the config the way Loop does.
2. `output.write_file` (`nodes/output.rs`): write or append text or JSON, and return the written path. Add `fs: FsPolicy { roots, default_root }` to `NodeDeps`. The path must resolve inside an allowed root: reject `..` and symlink escapes.
3. `data.read_file` (new): read text or JSON under the same `FsPolicy`.
4. `output.notify`: send a desktop notification with `tauri-plugin-notification`, behind a `Notifier` trait in `NodeDeps`. Tests and offline use get a no-op implementation. Wire the real one in `src-tauri`.
5. `ai.embed` (`nodes/ai.rs`): add `Provider::embed` for OpenAI and Ollama. Anthropic returns a clear error saying it isn't supported and to pick OpenAI or Ollama. The node outputs `{ vector, model, dims }`.

Parse every new config with `flow_nodes::config::parse` (Display and Delay show the pattern). Update the copilot if it lists kinds, and update `ui/src/lib/simulate.ts` just enough that `pnpm dev:ui` still works.

**Done when:**
- The `planned` list asserted in `crates/flow-nodes/src/catalog.rs` is empty, with the test updated.
- Each new kind has an executor test.
- `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace` and `pnpm check:layers` pass.
- An offline example is in `docs/`, like `docs/M6-WORKFLOWS.md`.

Commit on the branch. Don't push.

---

## Phase 2: connections and secrets (branch `cap/phase-2-connections`)

Today HTTP auth is stored as plain `headers` config, so it's saved in SQLite and shows up in run traces. Fix that. Don't touch `logic.rs`, `output.rs`, the embed work, or `FsPolicy`. Phase 1 owns those.

1. Add a `Connection` model in `flow-core`: `{ id, name, kind: bearer | basic | header, host_allowlist }`. The secret value lives in the OS keychain under the connection id, next to the AI keys in `crates/flow-ai/src/keys.rs`. SQLite stores only metadata (migration plus store API).
2. Give `data.http` (`nodes/http.rs`) an `auth` field that picks a connection, and parse its config with `config::parse`. Refuse requests to hosts outside the connection's `host_allowlist`.
3. Support `{{ secrets.<connection name> }}` in templates, resolved only inside executors. Resolved values must never reach `Scope` snapshots, `RunEvent`s or `RunRecord`s.
4. Redaction: the Recorder and run events mask any resolved secret string in inputs, outputs and errors before a trace is saved or streamed. Add a test asserting that a secret never appears in `RunRecord` JSON or in streamed events.
5. Add Tauri commands to list, create, update and delete connections (values are write-only from the UI), plus a Settings → Connections pane that reuses the AI-keys UI. The copilot can reference connections by name but never sees values. Leave OAuth2 for later.

**Done when:**
- The repo-health and HN-digest examples (on branches `examples/repo-health` and `examples/m6-workflows`) can be rewritten to keep no secret in their saved graph, with one converted as a fixture or test.
- `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace` and `pnpm check:layers` pass.

Commit on the branch. Don't push.
