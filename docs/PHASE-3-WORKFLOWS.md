# Phase 3 workflow example: Trip Planner

Phase 3 of `CAPABILITIES-PLAN.md` adds composition: a node that runs another saved workflow, workflows as agent tools, an opt-in error output on every node, and new Loop settings. **Trip Planner** uses the first three together. It runs offline: a scripted model stands in for the agent's provider, and the "forecast API" is a local server that always answers 500.

```
Request (Manual) ─→ Planner (Agent) ─→ Plan (Display)
                │     └─ tools: Weather (Call workflow → “City weather”)
                │               Fahrenheit (Call workflow → “Celsius to Fahrenheit”)
                └─→ Fetch forecast (HTTP, Error output on)
                      ├─ out   → Forecast (Display)        skipped: the request failed
                      └─ error → Fallback (Transform) → Note (Display)
```

The two saved workflows are small:

- **City weather**: Manual (`city`: text) → Transform `Sunny and 21°C in {{ input.city }}` → Display.
- **Celsius to Fahrenheit**: Manual (`celsius`: number) → Code `input.celsius * 9 / 5 + 32` → Display.

The test `an_agent_calls_workflows_as_tools_and_an_error_branch_catches_a_failure` in `crates/flow-runtime/src/tests.rs` builds all three workflows and runs Trip Planner through a real `Runtime`. It runs in CI with `cargo test -p flow-runtime`, with no network and no keys.

## What the run shows

- **The run succeeds** even though Fetch forecast failed. Fetch forecast finishes **Done** with the reason "failed; sent to its error output", and its trace keeps the error (`HTTP 500 …`). Forecast is **Skipped** because its branch wasn't taken. The Note shows `Forecast unavailable (HTTP 500 …)`.
- **The agent sees each workflow as a tool.** The tool named `weather` has the input schema `{ "city": { "type": "string" } }` and the description `Weather: Runs the workflow “City weather” with its inputs city.` The tool named `fahrenheit` requires `celsius`. The model calls both tools in one step with `{ "city": "Oslo" }` and `{ "celsius": 20 }`. It gets back what each workflow displayed, `Sunny and 21°C in Oslo` and `68`, and answers.
- **Each call is a run of its own.** The history keeps three runs. Each child run's trigger is `logic.call_workflow`, and its `parent` is `{ runId: <Trip Planner's run>, nodeId: "weather" | "fahrenheit", depth: 1 }`. On the parent's side, each Call workflow node outputs `run: { runId, workflowId }` and logs `child run <id> of “…”`.

Two more runtime tests cover the limits. `a_workflow_that_calls_itself_stops_at_the_depth_cap` shows that a workflow that calls itself with **Max depth** 3 fails at the fourth level, with all four runs saved. `cancelling_a_parent_cancels_its_child_run` shows that stopping the parent stops the child too.

## The pieces

### Call workflow (`logic.call_workflow`)

| Setting | Default | |
|---|---|---|
| Workflow | none | A saved workflow, picked by name in the inspector and stored by id. The runtime also accepts an exact name, which is what the copilot writes. |
| Input | `{{ input }}` | The child's run input, merged into its Manual trigger's form. An object is used as is. Any other value fills the form's only field, or a field named `input`. |
| Return | empty | Empty returns what the child's Display nodes showed: one value, or an object keyed by Display label. Otherwise, a node's id or label, and that node's output is returned. |
| Max depth | 8 | A call chain deeper than this fails, which catches workflows that call each other in a cycle. |

Outputs: **Result** (`out`) and **Child run** (`run`). A child that fails fails the node with `“<name>” failed: <error>`, so an error output can catch it. The node has no timeout of its own, because the child's nodes keep theirs.

**Why it's in the Logic category.** A kind's prefix must match its category, and the plan's working name `flow.call` would have needed a new `Flow` category. That category would need a TS binding, a palette group, copilot wording and simulator support, all for one node. Calling a workflow is control flow, like Loop and Switch, so the node is `logic.call_workflow`. That kept the change additive and the merge with Phase 6 trivial.

**Layering.** `flow-nodes` can't depend on `flow-runtime` or `flow-store`, so the node talks to a `WorkflowCaller` trait (`crates/flow-nodes/src/workflows.rs`), held in `NodeDeps::workflows`. The default, `NoWorkflows`, fails with "calling other workflows isn't available here". `flow_runtime::SubRuns` implements the trait. It loads workflows from a `WorkflowSource`, which the app implements on its SQLite store in `src-tauri/src/db.rs`. It starts each child through `Runtime::start` with a parent-linked `RunTrigger`, so the child is recorded, saved and cancellable like any other run. The engine is built before the runtime exists, so `SubRuns` is attached afterwards and holds the runtime weakly.

### Workflows as agent tools

`NodeExecutor::as_tool` lets a node describe itself to an agent. Call workflow returns the workflow's name and its Manual-trigger form as a JSON Schema (text → string, number → number, boolean → boolean, file → string). The agent passes the model's arguments object straight to the tool. Other nodes keep the single `input` argument.

### Error outputs

Turn on **Error output** in the inspector of any node except a trigger. It is stored in the config as `"onError": true`, and the node grows an **Error** port of type Object. Turning it off removes the edges from that port. When the node fails after its retries, the engine sends `{ error, input }` to `error`, the node finishes Done with a reason, and the run carries on. The other outputs get nothing, so their branches are skipped. This is `RunPolicy::on_error`, which the plan sets from the config for every node, so no executor has code for it. The validator and the copilot's repair know the flag too.

### Loop settings

| Setting | Default | |
|---|---|---|
| Batch size | 1 | Above 1, the branch runs once per batch and `item` is a list of up to that many items. `index` is the batch's index. |
| Done emits | each result | **each result**: one result per branch run, as before. **flattened results**: lists spliced into one list, which suits per-batch results. **the input items**: the items unchanged, for loops run for their side effects. |
| Continue on item failure | off | A failed item's result becomes `{ error: "“Node”: message", item }` and the loop goes on. The branch nodes finish Done with "failed for N of M items". |

With continue off, the first failure fails the loop ("item 2 failed at “Check”: …" or "batch 2 …"). A loop with an error output sends that message to `error` instead. The engine tests in `crates/flow-engine/src/tests.rs` cover each mode.

## In the app

![Trip Planner in the editor](media/p3-01-trip-planner.jpg)

The images and the walkthrough (`media/p3-walkthrough.mp4`, `media/p3-walkthrough.gif`) come from the browser-only dev build (`pnpm dev:ui`, now `pnpm dev:ui:sim`), not the Tauri window. That build runs workflows in `ui/src/lib/simulate.ts`, which runs Call workflow nodes as recorded child runs from its localStorage store, routes failures to error outputs, and has agents fill a workflow tool's form from the task. Its agent and Prompt replies are canned, and it doesn't run loops per item. The simulator has no script engine, so in the media the agent's second tool is **Local tips** (Manual → Prompt → Display) instead of the Fahrenheit converter.

| | |
|---|---|
| ![Call workflow inspector](media/p3-02-call-workflow-inspector.jpg) | ![Error output on an HTTP node](media/p3-03-error-output-inspector.jpg) |
| ![The agent calls both workflows](media/p3-04-agent-workflow-tools.jpg) | ![The error branch is taken](media/p3-05-error-branch-taken.jpg) |
| ![A child run, with a link back to its parent](media/p3-06-child-run.jpg) | ![Loop batch, collect and continue settings](media/p3-07-loop-options.jpg) |

## Not in this phase

- The trace links a child run to its parent and back. It doesn't nest the child's trace inside the parent's.
- A child run's events aren't streamed live. The parent's node shows the child's result when it finishes, and **Open child run** shows the full trace.
- A Call workflow node keeps a workflow's id. If that workflow is deleted, the node fails with "there's no saved workflow …" and the picker shows "(missing)".
