# Phase 7.1: the headless CLI

`minicoder-cli` runs workflows, and serves their triggers, without the desktop window. It is built on `flow-app`, the services crate the desktop app now uses too, so it adds no workflow logic of its own: the same runtime, engine, nodes, MCP hub and trigger hub, over the same database and keychain.

![minicoder-cli running a workflow, then serving a webhook](media/p7-walkthrough.gif)

The walkthrough (`media/p7-walkthrough.mp4`, `media/p7-walkthrough.gif`) and the images below replay real sessions. The commands were run against this branch's binary, and their stdout, stderr and exit codes were captured, then replayed in a terminal-styled page. Typing is animated and the output lines are spaced out for readability: the runs themselves take a few milliseconds. In each image, bold text is stdout (the result) and grey text is stderr (progress).

| | |
|---|---|
| ![Running the Greet example](media/p7-02-run.jpg) | ![--json output](media/p7-03-json.jpg) |
| ![A failing run exits 1](media/p7-04-failure.jpg) | ![The help screen](media/p7-01-help.jpg) |

![serve with a webhook, called by curl](media/p7-05-serve.jpg)

```bash
cargo build --release -p minicoder-cli
```

The binary is `target/release/minicoder-cli`. (The desktop app's binary is already named `minicoder`, so this one can't share the name in one Cargo workspace.)

## Commands

| Command | What it does |
|---|---|
| `minicoder-cli run <workflow>` | Runs once. `<workflow>` is a JSON file, or a saved workflow's id or exact name. Progress goes to stderr, and what the Display nodes showed goes to stdout. |
| `minicoder-cli serve [workflow…]` | Turns on schedule, webhook and file triggers and keeps running until Ctrl-C. With no workflows named, it turns on the ones whose triggers are on in the app. |
| `minicoder-cli list` | Lists saved workflows, with whether they're published and whether their triggers are on. |
| `minicoder-cli publish <workflow>` | Publishes a workflow's draft as its next revision, for the background runner. See [Published routines](#published-routines-headless). |
| `minicoder-cli pause\|resume\|unpublish <workflow>` | Pauses a routine (no new runs; queued ones wait), resumes it from now, or hands it back to the editor's triggers. See [Desktop publishing](#desktop-publishing-and-the-runners-agent). |
| `minicoder-cli routines [workflow] [--repair]` | Live status of every routine and the runner; with a workflow, its History too. `--repair` installs, reloads or removes the runner's agent to match. `--published-webhooks on\|off`, `--webhook-port` and `--queue-capacity` change the development settings of [published webhooks](#published-webhooks-development). |
| `minicoder-cli rerun <run>` | Queues an interrupted run again on its revision. |
| `minicoder-cli export <workflow> -o <file>` | Saves a workflow and the workflows it calls as a `.minicoder` bundle. See `PHASE-7-BUNDLES.md`. |
| `minicoder-cli import <file>` | Adds a bundle's workflows under new ids and lists what isn't set up here. `--template <id>` imports a built-in template. |
| `minicoder-cli templates` | Lists the built-in templates. |

### `run`

| Option | |
|---|---|
| `-i, --input <JSON>` | The run's input (what the Manual trigger emits). Also `@file.json`, or `-` for stdin. |
| `-s, --set key=value` | Sets one input field. Repeatable. A value that parses as JSON is used as JSON, otherwise as text. |
| `--with <file>` | Saves a workflow file first, so that Call workflow nodes can find it by id or name. Repeatable. |
| `--json` | Prints `{ ok, runId, workflowId, status, error, durationMs, tokens, outputs }`. `outputs` has the same shape as the webhook's "after run" reply. |
| `-q, --quiet` / `-v, --verbose` | `--quiet` hides progress, but a failure is still reported. `--verbose` adds node logs and skipped nodes. |

Exit codes: `0` the run succeeded, `1` it failed, `2` it couldn't start (bad arguments, an unknown workflow, a graph that doesn't validate), `3` it paused, `130` Ctrl-C cancelled it.

**Paused runs.** A run that reaches an Approve or Wait for webhook node can't be answered from `run`, so the command stops there and exits `3`. The run stays saved as waiting: the desktop app's Preview can answer it, or `minicoder-cli serve` picks it up and prints its approval link. With `--json`, the result also lists the open `waits`. Under `--memory` nothing is saved, so the run ends there.

### `serve`

`--port <n>` sets the webhook port for this session only, and `0` picks a free one. On start, `serve` also picks up runs that were paused when the app or a CLI run stopped. It prints each wait as it opens, with its approval link (or, for a webhook wait, the URL that resumes it), and a line when a picked-up run finishes. Approval links are signed with the same key the desktop app uses, so a link works whichever of the two is serving. Each trigger prints where it listens or when it fires next, and each run prints a line as it finishes. Workflows named on the command line run for this session only: `serve` never changes a workflow's saved on/off switch.

Don't `serve` the same workflows while the desktop app has their triggers on, or while it holds paused runs. Both would fire, and the second webhook server can't bind the port.

## Where data comes from

| | Default | Override |
|---|---|---|
| Database and settings | The desktop app's data folder (`~/Library/Application Support/dev.minicoder.desktop` on macOS) | `--data-dir <dir>` or `MINICODER_DATA_DIR` |
| Model keys | `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `OPENROUTER_API_KEY`, then the OS keychain | |
| Connection values | The OS keychain, as set in the app | |
| File nodes | Under your home folder, as in the app | |
| `output.notify` | A `notify:` line on stderr | |
| Approval link key | The OS keychain, shared with the app | |

`--memory` uses an empty in-memory database and no keychain, so nothing is read from or written to disk. This mode is for CI and one-off runs. `--no-keychain` keeps the data folder but never reads the system keychain; keys then come only from environment variables. This mode is for CI machines where a keychain prompt would block. Both commands share the database safely: SQLite waits up to 5 s for the other's writes.

## Example: two workflows, one calling the other

`docs/examples/cli/approve.json` asks for approval before showing a note; the CLI's tests use it for the paused-run path.

`docs/examples/cli/greet.json` builds a greeting from its `name` field and passes it to `shout.json` through a Call workflow node. `shout.json` upper-cases its `text` field.

```bash
minicoder-cli --memory run docs/examples/cli/greet.json --with docs/examples/cli/shout.json --set name=CI
```

```
Running “Greet” (run b10a381b)
  ✓ Manual trigger  0 ms
  ✓ Greeting  2 ms
  ✓ Shout it  2 ms
  ✓ Show  0 ms
succeeded in 4 ms (run b10a381b)
HELLO, CI!
```

Only the last line is on stdout. `crates/minicoder-cli/tests/cli.rs` runs this example with the built binary, so `cargo test` covers it in CI. Those tests also cover `--json`, the exit codes, and a data folder whose history and saved workflows carry over between runs.

## A webhook served headless

`docs/examples/cli/echo-hook.json` is a Webhook trigger (path `echo`, respond "after run") → Code (`"got " + input.body.msg`) → Display:

```bash
minicoder-cli --memory serve docs/examples/cli/echo-hook.json --port 0
```

```
Echo hook
  Webhook: http://127.0.0.1:51919/hooks/echo
Serving 1 workflow(s). Ctrl-C to stop.
23:57:00  Echo hook (POST /hooks/echo): succeeded in 3 ms (run d66cd9ad)
```

```bash
curl -X POST -d '{"msg":"hi"}' http://127.0.0.1:51919/hooks/echo
```

```
{"ok":true,"outputs":[{"node":"show","title":"Reply","value":"got hi"}],"runId":"d66cd9ad-…","status":"succeeded","error":null}
```

## Published routines, headless

Phases 0–2 of [`PUBLISHED-ROUTINES-PLAN.md`](PUBLISHED-ROUTINES-PLAN.md). `publish` stores the workflow's draft as an immutable revision and makes it the active one; `serve --published` is the background runner, which runs the active revisions' schedules with the desktop app closed. Edits saved afterwards stay drafts until the next `publish`. In this release a routine may use only Schedule, Manual trigger, Transform and Display nodes (what Singapore Shift Brief needs).

```bash
minicoder-cli --data-dir demo publish docs/examples/cli/shift-brief.json
minicoder-cli --data-dir demo list
minicoder-cli --data-dir demo serve --published
```

Real output, with no desktop app running (`--no-keychain` omitted). The runner admits each due minute into the run queue with a new run id and the active revision, then dispatches it; stdout has what the Display node showed:

```
Published “M6 · Singapore Shift Brief” as revision 1 (8ba405d7).
  Singapore minute tick: * * * * * (Asia/Singapore), next at 2026-12-03 16:44
`minicoder-cli serve --published` runs it in the background.

m6-shift-brief  M6 · Singapore Shift Brief    6 nodes  published r1

M6 · Singapore Shift Brief (revision 1)
  Singapore minute tick: * * * * * (Asia/Singapore), next at 2026-12-03 16:44
Serving 1 published routine(s) from demo. Ctrl-C to stop.
16:44:00  M6 · Singapore Shift Brief: queued run 8f7a2279 for 16:44 (revision 1)
16:44:00  M6 · Singapore Shift Brief (revision 1, * * * * *): succeeded in 2 ms (run 8f7a2279)
Shift pulse at 2026-12-03T16:44:00+08:00 (Asia/Singapore)
16:45:00  M6 · Singapore Shift Brief: queued run b754f073 for 16:45 (revision 1)
16:45:00  M6 · Singapore Shift Brief (revision 1, * * * * *): succeeded in 4 ms (run b754f073)
Shift pulse at 2026-12-03T16:45:00+08:00 (Asia/Singapore)
Stopping…
```

A second runner on the same data folder, started while this one served, exits 2:

```
error: another runner is already serving published routines from demo
```

- **One runner per data folder.** `serve --published` holds `routines.lock` in the data folder (an exclusive SQLite lock, released by the OS if the process dies). It can't run with `--memory`.
- **Ownership.** Once a workflow is published, the desktop app and plain `serve` stop admitting its trigger events, even with its triggers still on in memory: each event checks the database first (a webhook answers 409). They no longer turn it on at startup, and `serve <workflow>` refuses it.
- **Restarts.** Admitting a due time writes the queued run (its id, the pinned revision, the scheduled time) and advances the schedule's cursor in one transaction. On start, the runner dispatches queued runs under their original ids and revisions, and saves runs that were executing as **Interrupted**. It doesn't retry them. The desktop app's own recovery leaves the runner's runs alone.
- **Missed times.** A runner that was stopped through several due times admits one run for the latest of them. Its input keeps the scheduled `time` and `timezone`, with `late: true` and `missed`, the count of earlier times it stands for. It looks back at most 7 days.

## Desktop publishing and the runner's agent

Phase 3 of [`PUBLISHED-ROUTINES-PLAN.md`](PUBLISHED-ROUTINES-PLAN.md). The desktop app's **Publish** button (top bar), the server's `routine_*` commands and the CLI commands above all call `flow_app::routines::Routines`; none has logic of its own.

- **Pause** stops admissions: due times pass without runs, and runs already queued stay queued (listed in **Live**) until **Resume**, which carries on from now (times missed while paused are skipped). Republishing a paused routine keeps it paused.
- **Unpublish** drops runs still queued, keeps revisions and History, and gives the workflow back to the editor's triggers.
- **Rerun** queues a run that ended **Interrupted** again: same trigger input and pinned revision, a new run id, `rerun of <id>` in History. Once per run, and only while the workflow is published.

On macOS the runner is kept alive by a per-user `launchd` agent, `~/Library/LaunchAgents/<label>.plist`, that runs `minicoder-cli --data-dir <folder> --no-keychain serve --published` at login (`RunAtLoad`) and restarts it when it exits (`KeepAlive`, at most every 30 s), logging to `runner.log` in the data folder. The label is `dev.minicoder.desktop.runner` for the app's own data folder, and `dev.minicoder.desktop.runner.<hash>` for any other (`MINICODER_AGENT_LABEL` overrides it). Publishing the first routine that isn't paused installs and loads it (`launchctl bootstrap gui/<uid>`); pausing or unpublishing the last one unloads and removes it (`launchctl bootout`, which the runner takes as SIGTERM). **Live** shows the agent as running, stopped, not loaded, missing or outdated (starting a different `minicoder-cli`), and **Repair** puts it right. `MINICODER_LAUNCH_AGENTS=off` turns this off for a process (the CLI tests set it). Other platforms report that runner supervision isn't supported yet; run `serve --published` yourself there.

Which `minicoder-cli` the agent starts (`flow_app::supervisor::find_cli`), in order:

1. `MINICODER_CLI`, if set.
2. The running process, when it is `minicoder-cli` (the CLI, or `serve --http` behind `pnpm dev:ui`).
3. A `minicoder-cli` beside the running executable. In development the desktop app and the CLI share `target/<profile>/` (`cargo build -p minicoder-cli` first). A bundled app ships it as a sidecar: `pnpm build` (`scripts/build.mjs`) builds `minicoder-cli`, copies it to `src-tauri/binaries/minicoder-cli-<target triple>` and runs `tauri build` with `src-tauri/tauri.bundle.conf.json`, whose `bundle.externalBin` puts it in `Minicoder.app/Contents/MacOS/`, next to the app. That setting is kept out of `tauri.conf.json` because Tauri requires the file on every build of `src-tauri` once it is on, `cargo test` included. `pnpm build --debug` builds both debug. An agent installed by an app that later moves starts a path that is gone: **Live** shows it as outdated, and **Repair** points it at the new place.
4. `minicoder-cli` on `PATH`.

If none is found, **Live** says so and publishing still succeeds.

## Published webhooks (development)

Phase 4 of [`PUBLISHED-ROUTINES-PLAN.md`](PUBLISHED-ROUTINES-PLAN.md). With the development setting on (desktop: **Settings → Developer → Published webhooks**; CLI: `routines --published-webhooks on`; server: `routine_save_settings`), a workflow with a Webhook trigger can be published, and `serve --published` serves it on its own port, `8788` by default, which isn't the editor's webhook port (both may listen at once). The setting is off by default until Phase 5 deduplicates retried deliveries, and it lives in `routine-settings.json` in the data folder, where a running runner rereads it every 5 seconds.

- **Saved before it's answered.** Each request is checked the way the editor's webhooks check it (method, `X-Webhook-Secret`), then the event, the pinned active revision and a queued run are written in one transaction. Only then does the caller get its acknowledgement (the node's response status and body, `202 {ok, runId}` by default). The run comes later from the queue, under that id, even if the runner is killed first.
- **Full queue.** A routine may have `queueCapacity` runs queued or going (32 by default). A request beyond that gets `429` with `Retry-After: 5`, and nothing is saved. A paused routine answers `503` with `Retry-After: 60`.
- **After run.** "After run" webhooks wait for the admitted run and answer with its Display output (`200`, or `500` for a failed run), like the editor's. If the run hasn't ended within 30 seconds (dispatch is behind or held), the answer is `202` with the `runId` and `"status": "queued"`: the request is saved and will run, so it shouldn't be sent again.
- **Nothing secret is stored.** The stored event (the run's input) keeps no authentication header (`X-Webhook-Secret`, `Authorization`, `Proxy-Authorization`, `Cookie`, `X-Api-Key`, `X-Auth-Token`, `X-Hub-Signature[-256]`), and no header or query value that contains the webhook's secret.
- **What a routine may contain.** Schedule, Webhook and Manual triggers, Transform, Code (Rhai, sandboxed: no files, network, processes or imports), If and Display. Call workflow, AI nodes and their tools, HTTP, files, plugins and approvals are refused at publish. Two published routines can't serve the same `/hooks/<path>`.

Real output (`--no-keychain` and `MINICODER_LAUNCH_AGENTS=off` omitted; [`shipment-intake.json`](examples/cli/shipment-intake.json) with its secret set to `demo-secret`):

```
$ minicoder-cli --data-dir demo publish demo/shipment-intake.json
error: couldn't publish “Shipment Intake”:
  “Shipment request”: published webhooks are a development setting, off (Settings → Developer → Published webhooks)

$ minicoder-cli --data-dir demo routines --published-webhooks on --queue-capacity 1
Published webhooks (development): on; the runner's port 8788, at most 1 run(s) queued per routine.

$ minicoder-cli --data-dir demo publish demo/shipment-intake.json
Published “Shipment Intake” as revision 1 (cf98c410).
  Shipment request: POST http://127.0.0.1:8788/hooks/shipments

$ minicoder-cli --data-dir demo serve --published --hold-dispatch
Shipment Intake (revision 1)
  Shipment request: POST http://127.0.0.1:8788/hooks/shipments
Dispatch is held: runs are admitted and stay queued.
Serving 1 published routine(s) from demo. Ctrl-C to stop.
Serving published webhooks on http://127.0.0.1:8788/hooks/…
21:42:38  Shipment Intake: POST /hooks/shipments saved, queued run 25ad1737
21:43:08  Shipment Intake: POST /hooks/shipments refused (429): 1 run(s) already queued
```

Meanwhile, from another shell (dispatch is held, so the "after run" answer gives up after 30 s):

```
$ curl -si "http://127.0.0.1:8788/hooks/shipments?depot=east" -H "X-Webhook-Secret: demo-secret" \
    -H "Authorization: Bearer not-stored" -H "Content-Type: application/json" -d '{"id":"SH-41","weightKg":19.5}'
HTTP/1.1 202 Accepted
content-type: application/json

{"message":"Saved; the run hasn't finished yet","ok":true,"runId":"25ad1737-b2fa-4f28-8dda-1e39e2acd995","status":"queued"}

$ curl -si "http://127.0.0.1:8788/hooks/shipments?depot=east" -H "X-Webhook-Secret: demo-secret" \
    -H "Content-Type: application/json" -d '{"id":"SH-42","weightKg":20}'
HTTP/1.1 429 Too Many Requests
content-type: application/json
retry-after: 5

{"error":"This routine's queue is full; try again shortly","ok":false}
```

The runner is then killed (`kill -9`). The queue still holds the request, with no secret or `Authorization` header:

```
$ sqlite3 demo/minicoder.db "select substr(run_id,1,8), state, input from run_queue"
25ad1737|queued|{"body":{"id":"SH-41","weightKg":19.5},"headers":{"accept":"*/*","content-length":"30","content-type":"application/json","host":"127.0.0.1:8788","user-agent":"curl/8.7.1"},"method":"POST","path":"/hooks/shipments","query":{"depot":"east"},"receivedAt":"2026-12-03T21:42:38+08:00"}
```

The next runner dispatches it under its id and revision, and has room for new requests again:

```
$ minicoder-cli --data-dir demo serve --published
Resuming 1 queued run(s): 25ad1737
…
21:43:08  Shipment Intake (revision 1, POST /hooks/shipments): succeeded in 3 ms (run 25ad1737)
{
  "depot": "east",
  "id": "SH-41",
  "weightKg": 19.5
}
21:43:08  Shipment Intake: POST /hooks/shipments saved, queued run 55986a80
21:43:08  Shipment Intake (revision 1, POST /hooks/shipments): succeeded in 4 ms (run 55986a80)

$ curl -si "http://127.0.0.1:8788/hooks/shipments?depot=east" -H "X-Webhook-Secret: demo-secret" \
    -H "Content-Type: application/json" -d '{"id":"SH-42","weightKg":20}'
HTTP/1.1 200 OK
content-type: application/json

{"error":null,"ok":true,"outputs":[{"node":"review","title":"Manual handling","value":{"depot":"east","id":"SH-42","weightKg":20}}],"runId":"55986a80-8598-42c9-a69e-7a0f174d7886","status":"succeeded"}

$ minicoder-cli --data-dir demo routines "Shipment Intake"
Shipment Intake
  Revision 1 (published 2026-12-03 21:42)
  Last run 2026-12-03 21:43 r1: Succeeded
History
  2026-12-03 21:43  55986a80  r1  Succeeded  POST /hooks/shipments
      {"depot":"east","id":"SH-42","weightKg":20}
  2026-12-03 21:43  25ad1737  r1  Succeeded  POST /hooks/shipments
      {"depot":"east","id":"SH-41","weightKg":19.5}
```

**Queue cleanup.** A finished queue row (done or interrupted) is kept exactly as long as its run is in History: when saving a run prunes History to the newest 100 runs per workflow (`RUNS_KEPT`), the queue rows of the runs it dropped go too (`Store::prune_queue`). Queued and running rows are never pruned. Phase 5's delivery keys will live in a table of their own, with their own retention window, which this pruning doesn't touch.

## What moved

- **`crates/flow-app`** holds `AppServices::build(AppConfig)`, which builds the store, AI settings, connections vault, MCP hub, runtime, copilot and trigger hub. It also holds `Db` (moved from `src-tauri/src/db.rs`), the settings files, and `triggers::{enable, disable, restore, save_workflow}`. The desktop app's `lib.rs` and its trigger, workflow and AI commands now call these.
- **`flow_runtime::shown(record)`** returns what each Display node showed. The webhook's "after run" reply and the CLI share it.
- **`Store::import(&workflow)`** saves a workflow under its own id, adding it if it is new. Phase 7.3 import will need it too.
- **`Store::open`** sets a 5 s busy timeout.
- **Phase 5's startup wiring** moved into `flow-app` too: the approval-link key (`link_secret`), the run history with a per-save hook (the desktop app emits `run-saved` from it), and `restore_paused`.
