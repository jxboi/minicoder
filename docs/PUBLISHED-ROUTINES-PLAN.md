# Publish workflows as background routines

A Minicoder user can preview a workflow, publish it, and close the editor. While the machine is awake and the local runner is available, the workflow continues to run. When the user reopens Minicoder, **Live** shows the routine's status and **History** shows the result, trigger, and revision for each run.

The first release uses one local runner and the existing SQLite database. It supports schedules and loopback webhooks for workflows that compute and display results. Start with **Singapore Shift Brief** and **Shipment Intake**. The [always-on runtime research](ALWAYS-ON-AGENT-RESEARCH.md) covers future work on hosted operation, unattended writes, and persistent agent profiles.

## Start from the current runtime

- `minicoder-cli serve` and Tauri already use `flow_app::AppServices`. Both can restore enabled triggers and resume persisted approval waits. Reuse the existing runner, engine, and History records. [CLI architecture](PHASE-7-CLI.md#what-moved)
- Saving a workflow currently updates its active triggers. Introduce a separate publish action so editing a draft leaves the active revision in place. [`save_workflow`](../crates/flow-app/src/triggers.rs)
- On startup, `Runtime::restore` picks up waiting runs and cancels interrupted runs whose in-flight step may have taken effect. Preserve that recovery behavior for existing workflows. Give the new queue its own explicit interrupted state. [`Runtime::restore`](../crates/flow-runtime/src/lib.rs)

## Phase order

| Phase | Deliverable | Depends on |
| --- | --- | --- |
| 0 | Compatibility baseline | — |
| 1 | Stored workflow revisions | 0 |
| 2 | Durable local schedule runner | 1 |
| 3 | Desktop publishing and activity | 2 |
| 4 | Durable webhook admission | 2 |
| 5 | Webhook deduplication and rollout | 3, 4 |
| 6 | Saved workflow tests | 5 |
| 7 | Publish checks | 6 |

Phases 2 and 4 can be verified through the CLI before their desktop controls ship. Phase 3 is the first user-facing release. Phase 5 makes published webhooks available, and Phase 7 completes the test-and-publish workflow.

## Phase 0. Establish the compatibility baseline

Run the existing CLI and trigger integration tests for manual runs, legacy triggers, and approval recovery. Add a temporary on-disk SQLite fixture with an enabled workflow, run history, and a pending approval. Reuse the paused clock for scheduler tests and loopback ports for webhook tests. When Phase 2 adds dispatch, give its tests a way to stop the runner between admission and dispatch. [CLI tests](../crates/minicoder-cli/tests/cli.rs) · [Trigger tests](../crates/flow-trigger/tests/hub.rs)

**Done when** the fixture opens in the current build, its legacy workflow still runs, and the saved approval can be answered after a restart. Record the manual Preview behavior for comparison in Phase 3.

**Status: shipped.** `crates/flow-app/tests/fixtures/legacy/minicoder.db` is a schema-6 database written by the pre-routines build (`write_legacy_fixture`, ignored by default): Singapore Shift Brief with its triggers on and two finished runs, and Publish note paused on its approval. `tests/legacy_fixture.rs` copies it to a temp folder and checks that it opens, the legacy workflow runs by hand and from its schedule on the paused clock, and the approval is answered after a restart. Manual Preview behavior, recorded for Phase 3: a Run starts at the Manual trigger with the form's values and the schedule branch is skipped. The stop between admission and dispatch is `RunnerOptions::hold_dispatch` (`serve --published --hold-dispatch`, hidden), added with Phase 2. The existing CLI and trigger suites run unchanged.

## Phase 1. Store immutable workflow revisions

In `flow-store`, add immutable revisions and an active revision pointer. Keep the current workflow record as the draft. In `flow-app`, validate a draft and write its revision and active pointer in one transaction. Start with the schedule, manual trigger, transform, and Display node kinds used by Singapore Shift Brief. Leave the service behind an internal entry point until the runner is ready. [Store migrations (`MIGRATIONS`)](../crates/flow-store/src/lib.rs)

**Done when** a draft edit leaves the stored revision intact, a successful publish advances the pointer, and a failed publish preserves the previous revision. The Phase 0 fixture keeps its history and trigger settings after migration.

**Status: shipped.** Schema 7 adds `workflow_revisions` (an SQLite trigger refuses updates), `published` (the active pointer), `trigger_cursors` and `run_queue` (`flow_store::routines`). `flow_app::routines::publish` checks the draft (allowed kinds `trigger.schedule`, `trigger.manual`, `data.transform`, `output.display`, at least one valid schedule, and the engine's own check), then writes the revision and pointer in one transaction. Difference: besides the internal entry point, `minicoder-cli publish <workflow>` exposes it, so Phase 2 can be verified headless; the desktop has no UI for it yet. Deleting a workflow drops its revisions and queue.

## Phase 2. Run published schedules headless

Add a published-routine mode to `minicoder-cli serve`. Use a per-data-directory process lock to give one runner ownership of published triggers. Make Tauri and the legacy CLI check persisted ownership when admitting work, even if they still have an old trigger in memory. Existing workflows stay in legacy mode until publication transfers ownership. [Shared trigger service](../crates/flow-app/src/triggers.rs) · [CLI runner](../crates/minicoder-cli/src/serve.rs)

In one SQLite transaction, queue the schedule event with its `runId` and revision, then advance the trigger cursor. Claim queued runs atomically and dispatch the pinned revision through `Runtime`. On restart, resume queued work and mark runs that were executing as **Interrupted**. Coalesce missed schedule occurrences into one run per trigger, and retain the scheduled time and timezone. [`Runtime::restore`](../crates/flow-runtime/src/lib.rs)

**Done when** Singapore Shift Brief runs with Tauri closed, a second runner cannot start against the same data directory, and a restart recovers one queued run with its original ID and revision. Verify that an old trigger stops admitting work after publication and that an already executing run ends up **Interrupted** after a crash. [Singapore Shift Brief](M6-WORKFLOWS.md#singapore-shift-brief)

**Status: shipped.** `minicoder-cli serve --published` runs `flow_app::routines::Runner` under a per-data-folder `RunnerLock`. `AppServices::build` installs `triggers::guard`, so the desktop app and plain `serve` check the `published` table before admitting each event (a webhook answers 409), and `triggers::restore`/`enable` skip published workflows. Runs are queued with a preassigned id (new `RunOptions::run_id`) and dispatched through `Runtime`. `RunStatus::Interrupted` is new (Preview labels it “Interrupted”); `Store::unfinished_runs` leaves queue runs out, so `Runtime::restore` neither resumes nor cancels them. Differences: while a trigger already has a run queued, later due times fold into it (cursor still advances); coalescing looks back at most 7 days; a revision that can't start is saved as a failed run. Tests: `flow-store` unit tests, `crates/flow-app/tests/routines.rs` (paused clock), and `crates/minicoder-cli/tests/routines.rs` (the built binary: publish, hold, kill, a refused second runner, and a restart that dispatches the same run id and revision). Real output is in [PHASE-7-CLI.md](PHASE-7-CLI.md#published-routines-headless).

## Phase 3. Ship desktop publishing and activity

Add **Publish**, **Pause**, and **Resume**. Pause stops new admissions and leaves queued work visible. Show the active revision, unpublished edits, runner availability, next scheduled run, and last result in **Live**. Show the trigger, revision, outcome, and Display output in **History**. Add explicit rerun for supported interrupted routines. On macOS, keep the runner alive with a per-user `launchd` agent (a LaunchAgent plist in `~/Library/LaunchAgents` that starts `minicoder-cli serve` in published-routine mode at login and restarts it if it exits). Publishing the first routine installs the agent, unpublishing the last one removes it, and **Live** reports when the agent is missing or stopped. Other platforms come later.

**Done when** a user can publish Singapore Shift Brief, quit and reopen Tauri, and find the scheduled result in History. Verify that manual Preview uses the draft, scheduled runs use the active revision, and republishing changes the revision used by the next admission. Check that Pause, Resume, and runner-offline status are visible and accurate.

**Status: shipped.** `flow_app::routines::Routines` (built into `AppServices`) has publish, pause, resume, unpublish, rerun, **Live** (`RoutineStatus`) and **History** (`RoutineRun`); the desktop app's `routine_*`/`runner_*` commands, the same commands in `flow-server`, and `minicoder-cli pause|resume|unpublish|routines|rerun` only map arguments onto it. The top bar's **Publish** button becomes the routine's state (Live, Paused, Runner offline) with a panel: Live shows the active revision, unpublished edits (with "Publish r*n*"), the next run, a due time the runner missed, the last result with what it showed, the queue and the runner; History lists the runner's runs with trigger, revision, outcome and Display output, and **Rerun** on interrupted ones. Schema 8 adds `published.paused_at` and `run_queue.rerun_of`. Pause stops admission and dispatch (queued runs stay listed); Resume moves the cursors to now, so times missed while paused are skipped; republishing keeps a paused routine paused. Unpublish drops runs still queued. A rerun queues the interrupted run's input on its pinned revision under a new id, once, while the workflow is published. On macOS `flow_app::supervisor` keeps a per-user LaunchAgent (`dev.minicoder.desktop.runner[.<hash>]`) installed and loaded while at least one routine isn't paused, through the `LaunchAgents` trait (`Launchctl` for real, a fake in tests); Live reports it running, stopped, not loaded, missing or outdated, and **Repair** fixes it. How the agent finds `minicoder-cli` (dev and bundled) is in [PHASE-7-CLI.md](PHASE-7-CLI.md#desktop-publishing-and-the-runners-agent). Other platforms report that supervision isn't supported yet. The editor's legacy trigger switch hides for a published workflow. The copilot is told what publishing does, what a routine may contain, and which workflows are published. Runner availability is a read-only probe of the data folder's `routines.lock`. `pnpm build` ships `minicoder-cli` inside the app as a Tauri sidecar (`scripts/build.mjs`, `src-tauri/tauri.bundle.conf.json`). Differences: the runner pushes nothing to the app, so Live polls (every 4 s with the panel open); "quit and reopen" was checked with `pnpm dev:ui` (the browser UI on the real backend) and a real LaunchAgent for a temporary data folder, not the Tauri window. Tests: `crates/flow-app/tests/routines_live.rs` (Pause/Resume, draft vs. revision, rerun, Live, the agent against a fake), the command tests in `crates/flow-server/tests/server.rs`, `src-tauri/src/tests.rs` and `crates/minicoder-cli/tests/routines.rs`, and the copilot prompt test.

## Phase 4. Persist webhook events before acknowledging them

Extend the schedule queue to accept loopback webhook events and enforce a capacity limit. Commit the event, pinned revision, and queued run before returning the acknowledgement. Keep respond-after-run mode by waiting on the admitted run. Return a retryable HTTP 429 when a new delivery cannot fit. Keep published webhook endpoints behind a development setting until Phase 5. [Webhook handler (`handle`)](../crates/flow-trigger/src/webhook.rs)

Allow the webhook and branch nodes used by Shipment Intake. Include its bounded `logic.code` executor after verifying it has no host I/O. Keep `logic.call_workflow`, AI tool calls, file writes, and outbound HTTP outside this release. Use a test-specific webhook secret from the existing configuration path and exclude authentication headers from stored events. [Shipment Intake graph (`shipment_intake`)](../crates/flow-trigger/examples/m6_workflows.rs) · [Code executor](../crates/flow-nodes/src/nodes/code.rs)

**Done when** an acknowledged event survives a stop between admission and dispatch, a saturated queue drains and accepts new events, and respond-after-run returns the expected Display output. Verify that the stored event excludes authentication headers.

**Status: shipped, behind a development setting.** `flow_trigger::admission::AdmissionServer` is the runner's webhook listener: it checks each request the way the editor's webhooks do, then hands it to the runner (`flow_app::routines::Runner`, through the `Admitter` trait), which calls `Store::admit` with `Admission::delivery`: the event (the run's input), the pinned active revision and a queued run are committed in one transaction before the request is answered. Deliveries never coalesce. A routine with `queueCapacity` runs queued or going (32 by default) answers 429 with `Retry-After: 5` and saves nothing; a paused one answers 503 with `Retry-After: 60`. Respond-after-run waits on the admitted run (the runner answers waiters once the run's queue row is done) and answers with its Display output. The allowed kinds add `trigger.webhook`, `logic.if` and `logic.code`; the Rhai executor has no host I/O (no file, network, process or environment functions, a dummy module resolver, `print`/`debug` to the node's log; `scripts_have_no_host_io` checks it). The stored event drops `AUTH_HEADERS` (the secret header, `Authorization`, `Cookie`, API-key and signature headers) and any header or query value containing the secret. `RoutineSettings` (`routine-settings.json` in the data folder: `publishedWebhooks`, off by default, `webhookPort`, 8788, and `queueCapacity`) is in desktop **Settings → Developer**, `minicoder-cli routines --published-webhooks on|off --webhook-port --queue-capacity`, and the server's `routine_settings`/`routine_save_settings`; with it off, a workflow with a webhook can't be published and the runner listens on nothing. The copilot is told all of this. Phase 3's follow-up is done too: finished queue rows go when `save_run` prunes their run from History (`Store::prune_queue`), and queued or running rows never do. Differences: the runner listens on its own port, not the editor's, so the desktop app and the runner can both run; publish also refuses a webhook path another published routine serves; and an "after run" request whose run hasn't ended in 30 s is answered 202 with its `runId` and `"status": "queued"` (it is saved and will run), not the editor's 504, so callers don't resend it before Phase 5. Tests: `crates/flow-app/tests/routines_webhooks.rs` (stop between admission and dispatch, 429 then drain, both Shipment Intake boundary cases, the stored event, the setting, refused kinds), `flow-store` unit tests (capacity, pruning), `crates/minicoder-cli/tests/routines.rs` (the built binary: 202, 429, kill, recovered run) and the copilot prompt test. Real output is in [PHASE-7-CLI.md](PHASE-7-CLI.md#published-webhooks-development). The real Tauri window wasn't checked.

## Phase 5. Deduplicate webhook retries and enable published webhooks

Add a unique delivery key scoped to the webhook binding and a configured delivery ID header. Require the header when deduplication is enabled. Look up duplicates before checking capacity so retries can still return the original `runId` from a full queue. Document the deduplication window and retain delivery keys for that period independently of History pruning. Enable published loopback webhooks after the restart and concurrency checks pass. [History retention (`Db::save_run`, `RUNS_KEPT`)](../crates/flow-store/src/lib.rs)

**Done when** an async Shipment Intake delivery is acknowledged, the runner stops before dispatch, and the runner restarts with dispatch held. Publish a draft that keeps the same binding, resend the delivery, and release dispatch. History shows one run with the original `runId` and revision. Concurrent duplicates and retries at capacity also return that same ID. [Shipment Intake](M6-WORKFLOWS.md#shipment-intake)

## Phase 6. Save and run workflow tests

Add **Save as test** to supported History entries. Let users review and redact captured inputs, then save the trigger node ID and an expected branch or Display output. Keep test cases independently of source run retention. Run them on demand against a draft snapshot through `flow-runtime` in an isolated context with the same allowed node kinds as the local runner. Show the case, node, expected value, and actual value on failure. Flag assertions that reference deleted nodes.

**Done when** a user can save the 19.5 kg and 20 kg Shipment Intake runs, reopen the database, and run both saved cases. Changing the threshold to 21 kg produces a failure that identifies the 20 kg case and the unexpected route. [Shipment Intake boundary cases](M6-WORKFLOWS.md#shipment-intake)

## Phase 7. Require passing tests before publishing

When a workflow has saved tests, **Publish** runs them against the draft snapshot. Commit the snapshot that passed only if the draft and saved tests still match the versions used for the check. If a test fails or the draft or tests change during the check, keep the current revision active and explain how to retry.

**Done when** the 21 kg draft fails to publish and the active revision still routes 20 kg to **Manual handling**. Fix the threshold and verify that the checked revision becomes active and new deliveries use it. Save a concurrent draft edit during a test run and verify that it requires a fresh check before publication.

## Release checks

- Run `cargo test --workspace`, `pnpm check:layers`, `pnpm typecheck`, and `pnpm build:ui`. Use the real desktop and runner for the quit, restart, and reopen checks. [CI checks](../.github/workflows/ci.yml)
- Test upgrade with a database that contains an enabled legacy workflow, run history, and an approval wait. Verify that each remains usable and that published runs keep their revision after the draft changes.
- Verify the recovery controls. Pause an unhealthy routine, see which work is already queued, and republish a known good snapshot. Verify that a failed publication leaves the active revision in service.
- Capture a walkthrough of one schedule firing with the editor closed, one webhook recovering across a runner restart, and one test catching a changed route. Include the walkthrough with the implementation PR. [Repository PR instructions](../CLAUDE.md)
