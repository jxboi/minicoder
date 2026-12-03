# An always-on runtime for Minicoder

Research snapshot for December 2, 2026. Minicoder baseline: `6dcde65`. The references are xAI’s Grok Bot, built on Cursor infrastructure, and Meta’s personal Muse agent.

**Recommendation.** Make the existing workflow engine available through a durable headless runtime. Use published workflows as routines with explicit triggers and permissions. Add a persistent agent profile over those routines once work can survive desktop exit, restarts, and approval waits. Start with one read-only workflow that produces a useful deliverable while the desktop is closed.

## What the reference products do

| Dimension | Grok Bot | Meta Muse |
| --- | --- | --- |
| Execution | Multiple Bots serve distinct roles and share a persistent cloud computer, browser, files, and logins within a user account. The isolation boundary is a per-user Firecracker microVM. Local-machine execution has a separate policy. [Security FAQ](https://docs.grok.com/grok-bot/security-faq) · [Security](https://docs.grok.com/grok-bot/security) | A dedicated persistent Linux VM holds the user’s workspace. The Hatch harness and tool processes run in an unprivileged runtime container within that VM. Durable application state lives in Postgres outside the container and credential store. [Technical architecture](https://muse.ai/blog/security-and-safety-for-ai-agents-our-approach-with-muse) |
| What starts work | A message or a routine. Routines have instructions and a schedule or event trigger, including webhooks and filtered app events. Skills capture reusable instructions. Bots can wake one another through asynchronous handoffs. [Skills and routines](https://docs.grok.com/grok-bot/skills-routines-and-automations) · [Routine triggers](https://docs.grok.com/grok-bot/routine-triggers) · [Collaboration](https://docs.grok.com/grok-bot/chat-and-collaboration#let-bots-hand-work-off) | A user task or goal can continue across scheduled and event-driven work, concurrently with chat and while the app is closed. Muse surfaces meaningful results and asks when it needs input. [Product design](https://muse.ai/blog/how-we-designed-muse) |
| Continuity | Roles, conversations, and Bot memory persist. Conversation reset preserves memory. The shared computer also keeps durable files. Enterprise docs distinguish a controlled upgrade at a safe point from termination, which stops in-flight work. [Bots and memory](https://docs.grok.com/grok-bot/bots) · [Computer lifecycle](https://docs.grok.com/grok-bot/computers) | Memory spans conversations, is editable by the user, and sits alongside visible background activity and granted permissions. [Product design](https://muse.ai/blog/how-we-designed-muse) |
| Authority | Connected apps and computer actions are governed by permissions and Auto Review. A Bot role does not isolate the shared files or logins from other Bots on that user’s computer. [How Grok Bot works](https://docs.grok.com/grok-bot/how-grok-bot-works) · [Security FAQ](https://docs.grok.com/grok-bot/security-faq) | Host-side Sentinel authorizes connector actions and network egress. Separately scoped workers perform connector calls, while a credential service keeps real tokens out of the harness. Users approve a concrete action through the client and can review activity. [Technical architecture](https://muse.ai/blog/security-and-safety-for-ai-agents-our-approach-with-muse) |

Grok Bot offers a useful product model for Minicoder: named owners, reusable instructions, and inspectable routines with event filters. Muse offers the stronger technical reference for separating execution, durable state, and authority. The public sources describe behavior and selected boundaries. Queue storage, deduplication, and general crash replay semantics remain undocumented in the sources reviewed.

## Where Minicoder stands

| Existing behavior | Implication for unattended work |
| --- | --- |
| Tauri owns the database, provider setup, engine, and trigger hub. On startup it reads the enabled flags and re-arms workflows. The M6 example already hosts the engine and triggers in a terminal process. [Tauri startup](../src-tauri/src/lib.rs#L491) · [Headless M6 example](../crates/flow-trigger/examples/m6_workflows.rs#L232) | Extract the host and reuse the existing Rust crates. A running desktop and a terminal example currently provide different lifecycles and persistence. |
| Schedules, webhooks, and file watchers dispatch directly into the engine. Each active workflow has four background permits. At saturation webhook callers get a retryable HTTP 429, while schedule and file events are skipped with a status error. The live scheduler fires one pending tick after sleep and skips intervening occurrences. [Trigger dispatch](../crates/flow-trigger/src/lib.rs#L570) · [Scheduling](../crates/flow-trigger/src/schedule.rs#L137) · [Webhook handler](../crates/flow-trigger/src/webhook.rs#L298) | Separate event acceptance from execution. Define policies for duplicate delivery, backlog, missed schedules, and file changes during downtime. |
| SQLite stores workflow graphs and completed run records. Manual and triggered runs each accumulate a recorder in memory and persist on `RunFinished`. The engine can rerun from a node using supplied outputs from a previous run. [Store](../crates/flow-store/src/lib.rs#L54) · [Manual runs](../src-tauri/src/lib.rs#L191) · [Trigger recorder](../crates/flow-trigger/src/lib.rs#L674) · [Rerun options](../crates/flow-engine/src/lib.rs#L30) | There is a good history and debugging model to build on. Recovery needs a durable record before dispatch, with explicit state for interrupted work. |
| The Agent node starts a fresh message list per invocation, bounds model steps, and uses workflow nodes wired to its tools port. The HTTP node can make configured network requests, and the AI setup uses an OS keychain for provider credentials. [Agent loop](../crates/flow-nodes/src/nodes/ai.rs#L323) · [HTTP node](../crates/flow-nodes/src/nodes/http.rs#L45) · [Keychain](../crates/flow-ai/src/keys.rs#L15) | Keep model turns bounded. Add cross-run context at the runtime boundary and enforce unattended permissions for both graph nodes and model tool calls. |

## Proposed architecture

```mermaid
flowchart LR
    E["Manual, schedule, file, webhook"] --> R["Headless runtime"]
    U["Tauri editor and activity"] <-->|"Local API and replayable events"| R
    R <-->|"Events, runs, revisions, approvals"| S[("SQLite")]
    R --> W["Existing DAG engine and Agent node"]
    W --> P["Action policy and connector broker"]
    P --> C["Scoped connector operations"]
```

Give the runtime exclusive ownership of trigger activation and run dispatch. Keep it single-host and SQLite-backed initially. The runtime can run locally under an OS supervisor or on an always-available host. The local service survives desktop exit and continues when its host is awake. Cloud-side events can keep arriving with the laptop asleep when the runtime is hosted. A file watcher still needs access to the filesystem it watches. Starting local minimizes migration work and preserves Minicoder’s desktop workflow. Hosting becomes the first milestone if laptop-off operation is the priority. Hosted webhooks need authenticated ingress that verifies provider signatures, filters the payload, and forwards validated events. The current webhook listener binds to loopback. [Webhook listener](../crates/flow-trigger/src/webhook.rs#L149)

Publish an immutable workflow revision when enabling a routine. Store that revision with each admitted event, run, and policy reference. Existing canvas saves can remain drafts until the next publish. Manual preview can run the draft and keep its existing rerun and event-streaming behavior. Treat workflow execution and approvals as runtime state so reopening the UI reconstructs current status from durable records.

## Implementation sequence

1. **Headless runner with durable admission.** Move trigger setup, provider initialization, and run lifecycle ownership out of Tauri into a shared runtime. Route manual runs and trigger adapters through one submission API. Commit an event and queued run before acknowledging async webhooks, using the same stable run ID for the trace and webhook result. Preserve the existing respond-after-run contract for local workflows. Set a queue limit and dedupe provider deliveries by source, binding, and provider delivery ID. For cron, persist the cursor and coalesce missed occurrences by default. For critical file intake, reconcile the configured folder on startup and dedupe against what the routine has processed.
2. **Make restart behavior explicit.** Start with `queued → running → succeeded/failed/interrupted` plus cancellation. Claim runs atomically and recover queued work on restart. Automatically retry an interrupted run only when its operations are known to be replay-safe. Record action intent before a write and retain the outcome or external receipt. Where a connector supports idempotency, reuse the same action key on retry. If the process dies after sending a write and before recording its result, show the outcome as unknown and reconcile it with the provider or user. Add checkpoints later at persisted node or tool boundaries using the pinned graph revision, node/iteration identity, and completed outputs.
3. **Add approvals and a persistent agent profile.** Run unattended workflows with explicit capability grants. Start with read-only operations and approved destinations, and route both graph and Agent calls through the same checks. Keep connector credentials behind the broker, and keep raw HTTP or arbitrary code outside unattended profiles until equivalent enforcement exists. Persist approval requests as waiting work that releases its worker slot. Bind each approval to exact action arguments, destination, scope, and expiry, then recheck policy before sending. Log approvals and denials at the action boundary with secrets redacted. Add an agent profile with a goal, enabled routines, scoped memory, and a notification destination. Let it suggest routines for the user to publish. Show in-progress and queued work, last success, and approvals in Live and History. Give users separate controls for pausing a routine and muting its notifications.

## First slice and acceptance checks

Host the existing **Singapore Shift Brief** as a supervised, read-only routine and wire its Display output to a persistent activity feed. Use the **Shipment Intake** example to exercise webhook acknowledgement and deduplication. Preserve the manual preview path. These examples use the real scheduler and webhook server. [M6 examples](M6-WORKFLOWS.md)

- Quit Tauri and observe a scheduled result. Reopen the editor and see the same run ID, trigger, pinned revision, and result.
- Stop the runtime after a webhook is acknowledged and before dispatch. Restart it, redeliver the same event ID, and observe one queued run and one result.
- Edit the draft while an event is queued and verify that the accepted run uses its published revision. Saturate the worker and verify admitted work remains visible and drains.
- Before enabling writes, interrupt a run after the external call and before local recording. Verify idempotent recovery or a visible unknown outcome. Verify an approval survives restart and can authorize only its original action.

A successful first slice gives Minicoder background work users can verify even when the editor is closed. Persistent goals and selective notifications can build on the same run and permission records.
