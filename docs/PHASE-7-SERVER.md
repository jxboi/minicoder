# Phase 7.2: the HTTP server

`flow-server` exposes the desktop app's commands over HTTP, with run events over SSE. Like the CLI, it is an adapter over `flow-app` (`AppServices`) and adds no workflow logic: the same runtime, engine, nodes, copilot, MCP hub and trigger hub, over the same database and keychain.

It does two jobs:

- **The dev UI runs on real Rust.** `pnpm dev:ui` starts the server and the Vite dev server, and the UI's API layer (`ui/src/lib/ipc.ts`) talks to it over HTTP instead of the in-browser simulators. Real runs, real validation, real history, real keys.
- **The base for a hosted build** (Open decision #4). The server can serve a built UI (`--ui dist`) next to the API on one origin, and a token can guard it.

![The dev UI running workflows on flow-server](media/p7-2-walkthrough.gif)

The walkthrough (`media/p7-2-walkthrough.mp4`, `media/p7-2-walkthrough.gif`) and the images below come from `pnpm dev:ui -- --memory` (then called `pnpm dev:ui:server`), captured with headless Chrome. The workflows were saved through the API (`workflow_create`, `workflow_save`). Every run in them is a real run on the server: Greet calls the saved Shout workflow, the Nightly report's 30 s Delay is stopped from the toolbar, and the approval is answered in Preview.

| | |
|---|---|
| ![A real run: Greet calls Shout on the server](media/p7-2-01-run.jpg) | ![A run in progress, streamed over SSE](media/p7-2-02-running.jpg) |
| Greet calls Shout through a Call workflow node, on the server | A run in progress, its events streamed over SSE |
| ![Stopped from the toolbar](media/p7-2-03-cancelled.jpg) | ![Paused on an approval](media/p7-2-04-approval.jpg) |
| Stop sends `cancel_run`, and the stream ends with a cancelled `runFinished` | Paused on an Approve node: `waits_list`, with the server's signed approval link |
| ![Answered in Preview](media/p7-2-05-history.jpg) | ![Settings → Connections](media/p7-2-06-connections.jpg) |
| Answered with `run_answer`, and the run finishes | A connection created over the API: "Value saved", and the value never comes back |

![Dark theme](media/p7-2-07-dark.jpg)

## Running it

The server is a mode of the CLI: `minicoder-cli serve --http <port>`. `serve` already ran the app's triggers without the window; with `--http` it is the whole desktop app without its window, so the HTTP API sits on the same process as the trigger hub, the paused-run pickup and the approval links.

```bash
cargo run -p minicoder-cli -- serve --http 4317
```

```
HTTP: http://127.0.0.1:4317/api
Serving 0 workflow(s). Ctrl-C to stop.
```

All of the CLI's global options apply: `--memory` for an empty in-memory database, `--data-dir`, `--no-keychain`. Without them, the server uses the desktop app's data folder and keychain, so it sees the same workflows. As with `serve` alone, don't run it while the desktop app has triggers on.

| Option | |
|---|---|
| `--http <PORT>` | Serve the API on this port. `0` picks a free one. |
| `--host <IP>` | The address to listen on. Defaults to `127.0.0.1`. Any address that isn't loopback needs `--token`. |
| `--token <TOKEN>` | Every `/api` request must carry `Authorization: Bearer <token>`, or `?token=<token>`. Also read from `MINICODER_SERVER_TOKEN`. |
| `--ui <DIR>` | Serve a built UI (`pnpm build:ui` writes `dist/`) at `/`. |
| `--seed <PATH>` | Add the workflow files in a file or folder before serving, skipping any whose id or name is already saved, so edits are kept. Repeatable. |
| `--port <PORT>` | The webhook server's port, as before. It is separate from the API's. |

### The dev UI against the server

```bash
pnpm dev:ui                            # data in .dev-data/ (git-ignored), examples seeded
pnpm dev:ui -- --memory                # an empty in-memory database plus the examples
pnpm dev:ui -- --data-dir ~/Minicoder  # another data folder, e.g. the desktop app's
pnpm dev:ui -- --port 4400 --no-seed
pnpm dev:ui -- --keychain              # use the OS keychain
```

`pnpm dev:ui` (`scripts/dev-ui.mjs`) starts `minicoder-cli serve --http 4317 --seed docs/examples/cli` (building it on first run), waits for `/api/health`, then starts Vite with `MINICODER_SERVER=http://127.0.0.1:4317`. Vite proxies `/api` to the server, adding `MINICODER_SERVER_TOKEN` as a bearer token if it is set. To run Vite against a server that is already running:

```bash
MINICODER_SERVER=http://127.0.0.1:4317 pnpm dev:ui
```

Its own data folder keeps dev workflows apart from the desktop app's. The OS keychain is off (`--no-keychain`), because macOS asks again for access after every rebuild of `minicoder-cli`: model keys come from the environment (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, …) and connection values last for the session. Pass `--keychain` to use the keychain like the desktop app. AI nodes and the copilot call real providers, so they need keys.

![pnpm dev:ui with the examples seeded](media/p7-2-dev-ui-walkthrough.gif)

`pnpm dev:ui -- --memory` right after start: the four examples are already there, Greet runs on the server, and Review a note pauses for an approval answered in Preview (`media/p7-2-dev-ui-*.jpg`, `media/p7-2-dev-ui-walkthrough.mp4`).

### The simulators: `pnpm dev:ui:sim`

`pnpm dev:ui:sim` is plain Vite with no server: the UI runs on the in-browser simulators (`ui/src/lib/simulate*.ts`) and keeps workflows in `localStorage`. Its AI nodes and copilot make up replies, so it needs no keys or network. It's kept for screenshots of AI features (see `CLAUDE.md`), and the desktop app's Vite (`beforeDevCommand`) is plain Vite too.

### A built UI from the server

```bash
pnpm build:ui
cargo run --release -p minicoder-cli -- serve --http 4317 --ui dist
```

Open `http://127.0.0.1:4317/`. A production build that isn't inside Tauri always talks to `/api` on its own origin. With `--token`, open the page once as `/?token=<token>`. The UI keeps the token for the tab and sends it as a bearer token.

## The API

Every desktop command is `POST /api/<command>`, with the same name and the same arguments as the Tauri command, as a JSON object with camelCase fields. The reply is what the Tauri command returns:

- **Success:** `200` with the value as JSON (`null` for commands that return nothing).
- **Failure:** `400` with the error as the desktop app would get it: a message string, or a `CopilotError` object for the copilot. A graph that can't run fails `run_workflow` with one problem per line, as in the app.
- **Unknown command:** `404`. **Missing or wrong token:** `401`.

| Area | Commands |
|---|---|
| Workflows | `node_catalog`, `workflow_list`, `workflow_create {name}`, `workflow_load {id}`, `workflow_save {workflow}`, `workflow_rename {id, name}`, `workflow_delete {id}` |
| Bundles | `bundle_export {id, description?}` → the bundle, `bundle_import {bundle}` → an import report, `template_list`, `template_use {id}` (see `PHASE-7-BUNDLES.md`) |
| Runs | `run_workflow {workflow \| workflowId, input?, options?}` → run id, `cancel_run {runId}` → bool, `run_list {workflowId}`, `run_load {id}`, `run_delete {id}` |
| Paused runs | `waits_list`, `run_answer {runId, key, choice, comment?}` |
| Models | `ai_settings`, `ai_save_settings {settings}`, `ai_providers`, `ai_set_key {provider, key}`, `ai_clear_key {provider}` |
| Connections | `connection_list`, `connection_create {name, kind, header?, hostAllowlist, value}`, `connection_update {connection, value?}`, `connection_delete {id}` |
| MCP servers | `mcp_list`, `mcp_save {server, previous?}`, `mcp_delete {name}`, `mcp_tools {name}` |
| Copilot | `copilot_validate {workflow}`, `copilot_describe {prompt, request?}`, `copilot_edit {workflow, prompt, request?}`, `copilot_fix {workflow, request?}`, `copilot_cancel {request}`, `copilot_suggest {workflow, nodeId}`, `copilot_explain {workflow, nodeId}`, `copilot_test_inputs {workflow}` |
| Triggers | `triggers_enable {workflowId}`, `triggers_disable {workflowId}`, `triggers_status`, `trigger_preview {workflowId, kind, config}`, `trigger_settings`, `trigger_save_settings {settings}` |
| Routines | `routine_publish {workflowId}`, `routine_pause {workflowId}`, `routine_resume {workflowId}`, `routine_unpublish {workflowId}`, `routine_status {workflowId}`, `routine_list`, `routine_history {workflowId}`, `routine_rerun {runId}`, `routine_settings`, `routine_save_settings {settings}`, `runner_status`, `runner_repair` (see `PUBLISHED-ROUTINES-PLAN.md`) |
| Mini apps | `mini_app_list`, `mini_app_get {id}`, `mini_app_save {app}` (no `id` creates one), `mini_app_delete_state {id}` → confirmation state, `mini_app_delete {id, confirmed}` → deleted or changed with current confirmation state, `mini_app_submit {id, values}` (**Try it**), `mini_app_records {id, query?}`, `mini_app_records_csv {id, query?}` → CSV text, `mini_app_record_delete {id}` (see `MINI-APPS-PLAN.md`) |

`run_workflow` also takes `workflowId`, a saved workflow's id or exact name, in place of the graph the UI sends. This makes it usable from `curl`.

Besides the commands:

| Route | |
|---|---|
| `GET /api/health` | `{ ok, version }` |
| `GET /api/runs/<id>/events` | The run's `RunEvent`s as SSE, from `runStarted` to `runFinished`, then the stream ends. Events are kept from the moment the run starts, so subscribing after `run_workflow` returns misses nothing. Each event's SSE id is its index, so a client that reconnects with `Last-Event-ID` picks up where it left off. A finished run stays streamable for 5 minutes. A run that wasn't started here (by a trigger, or before a restart) is a `404`. Its record is in `run_load`. |
| `GET /api/events` | The events the desktop app sends its window, as SSE named after them: `run-saved` (a `RunSummary`), `waits-changed`, `trigger-status` (a `WorkflowTriggers`) and `trigger-run` (a `RunSummary`). |
| `POST /api/copilot_describe` / `copilot_edit` / `copilot_fix` | These take a progress channel in Tauri. Over HTTP they answer SSE: `progress` events, then one `result` or `error`. `copilot_cancel {request}` stops one by the id it was sent with, model request included, as does closing the connection. |

### Example

```bash
cargo run -p minicoder-cli -- --memory serve --http 4317 &
curl -s localhost:4317/api/workflow_create -H 'content-type: application/json' -d '{"name":"Hello"}'
curl -s localhost:4317/api/run_workflow -H 'content-type: application/json' \
  -d "{\"workflow\": $(cat docs/examples/cli/shout.json), \"input\": {\"text\": \"hi\"}}"
# "3f0c…"
curl -sN localhost:4317/api/runs/3f0c…/events
```

```
id: 0
data: {"type":"runStarted","runId":"3f0c…","workflowId":"cli-shout",…}

id: 1
data: {"type":"nodeStarted","runId":"3f0c…","nodeId":"start",…}
…
data: {"type":"runFinished","runId":"3f0c…","status":"succeeded","durationMs":3}
```

## Secrets

Secrets never leave the server:

- **Connection values and model keys only go in.** `connection_create`, `connection_update` and `ai_set_key` take a value; no command returns one. `connection_list` and `ai_providers` say only whether a value is set.
- **Workflows reference connections by name.** The saved graph has no values.
- **Run events are masked before they are streamed.** The engine runs every event through the run's `Redactor` before the server's sink sees it. The test `secrets_never_leave_the_server` sends a connection value to a local server that echoes it back into the node's output. It then checks that neither the SSE stream nor the saved record contains it.

## How the UI picks a transport

`ui/src/lib/ipc.ts` exports `transport`:

| | When | `api` |
|---|---|---|
| `tauri` | Inside the desktop app | Tauri IPC |
| `server` | `VITE_MINICODER_SERVER` is set (the dev proxy sets it), or a production build outside Tauri | `httpApi` in `ui/src/lib/http.ts` |
| `simulator` | `pnpm dev:ui:sim` (no server) | `simulate*.ts` and `localStorage` |

`httpApi` implements the same `Api` interface as the Tauri one, command for command. It rejects with the same values, so the stores and components don't know which transport they're on. Settings uses `realBackend` (Tauri or server) to choose its wording, in place of `inTauri`.

## Tests

`crates/flow-server/tests/server.rs` starts the server in-process, on real services over an in-memory store and a free port, and talks to it over HTTP:

- **`runs_a_saved_workflow_and_streams_its_events`** runs the CLI's offline example (`greet.json` calling `shout.json`) by name with an input. It reads the SSE stream from `runStarted` to `runFinished`, checks the Display output, resumes the stream with `Last-Event-ID`, and finds the run in `run_list` and `run_load`.
- **`cancels_a_run_over_http`** starts a workflow with a 60 s Delay, waits for the Delay's `nodeStarted` on the stream, then calls `cancel_run`. The stream ends with a cancelled `runFinished`, and a second `cancel_run` answers `false`.
- **`answers_a_paused_run`** covers an Approve node, `waits_list` and `run_answer`.
- **`streams_app_events`** checks that `run-saved` arrives on `/api/events`.
- **`secrets_never_leave_the_server`** is described above.
- **`errors_come_back_as_the_desktop_app_sends_them`** covers 404, 400 with a string, bad arguments and an invalid graph.
- **`a_token_guards_every_api_route`** covers the token by header and by query, and that a non-loopback bind needs a token.

## What moved

To keep the server free of logic, the few command bodies in `src-tauri` that did more than call a service moved into `flow-app`, and the desktop commands now call them too:

- `flow_app::connections::{statuses, create, update, delete}`: trimming and checking a connection, and never returning values.
- `flow_app::mcp::{statuses, save, delete}` and `McpServerStatus`.
- `flow_app::waits::{open, answer}` and `OpenWait`.
- `flow_app::triggers::delete_workflow`.

`scripts/check-layers.mjs` has a row for `flow-server`. It may use `flow-app` and the crates whose types its commands take, but not `flow-store` or `flow-mcp` directly, so it can't grow its own storage or process logic.

## What remains

- **The simulators stay, as `pnpm dev:ui:sim`.** `pnpm dev:ui` now runs on the server, seeded with the examples, and so do the default screenshot workflow and `pnpm bench:ui`. The simulators remain only because the server has no offline AI: its AI nodes and copilot need real keys, while the simulators make replies up. Deleting `simulate*.ts`, `browserApi` and the Vite webhook plugin needs a demo AI provider in `flow-ai` (made-up node replies and copilot answers, behind a flag such as `serve --demo-ai`).
- **Webhooks in server mode** go to the trigger hub's own port (`--port`, 8787 by default), not through Vite's `/hooks` plugin, which is off when `MINICODER_SERVER` is set.
- **Hosted build.** There is a single shared token, no users, and no TLS (put a proxy in front). Approval links and OAuth redirects still use the local webhook server's address. A stable public URL is the open part of decision #4.
- **Generated bindings.** `http.ts` and `commands.rs` both list the commands by hand, like `ipc.ts` does for Tauri. A generated command table (architecture step 4, "Generate command bindings") would cover all three.
- **CORS.** The API has none, because the UI reaches it on its own origin (through the Vite proxy, or `--ui`). A UI on another origin would need it.
