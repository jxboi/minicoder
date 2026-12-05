# Phase 5 workflow example: Refund approval

Phase 5 of `CAPABILITIES-PLAN.md` lets a run pause. Two new nodes do this:

- **Approve** (`logic.approve`) waits for someone to pick an option.
- **Wait for webhook** (`logic.wait_for_webhook`) waits for a request that names its key.

An agent's **Ask before calling** list uses the same pause: a call to a listed tool becomes an approval. Paused runs are saved, so they survive quitting the app and finish after it reopens.

**Refund approval** uses both nodes:

```
Request (Manual: order, amount) ─→ Manager OK (Approve: Approve / Reject, 24 h)
     choice:Approve ─→ Payment (Wait for webhook “refund-{{ input.input.order }}”) ─→ Refunded (Display)
     choice:Reject  ─→ Declined (Display)
     timeout        ─→ Expired (Display)
```

- **Manager OK** has the message `Refund {{ input.amount }} USD for order {{ input.order }}?`, the options `Approve` and `Reject`, and **Timeout (minutes)** 1440.
- Each option has its own output: `choice:Approve` and `choice:Reject`. Each carries `{ choice, comment, via, input }`, where `via` is `preview`, `link` or `webhook`. A run that isn't answered in time goes out on `timeout` with the node's input.
- **Payment** waits until something calls `/wait/refund-<order>` on the webhook server. Its `out` is the request (`method`, `path`, `headers`, `query`, `body`) plus the `input` it waited with. The key is a template, and characters other than letters, digits, `-`, `_` and `.` become `-`. Its timeout defaults to 60 minutes.

## Trying it

1. Run it from Preview. Manager OK turns amber, the run shows **Paused, waiting**, and a card above the run map shows the message.
   - In the desktop app, a notification also says the workflow needs approval.
2. Answer in one of two ways:
   - Pick an option on the card, with an optional comment.
   - **Copy approval link** and open it in a browser. It shows a small page with a button per option.
   
   Links are signed with HMAC-SHA256. The key lives in the keychain as `approval-links`, so a link only works for its own run and wait.
3. After **Approve**, the card shows Payment's URL, `http://127.0.0.1:8787/wait/refund-<order>`. Send it a request:

   ```bash
   curl -X POST http://127.0.0.1:8787/wait/refund-A-42 -H 'content-type: application/json' -d '{"paid": true}'
   ```

   The run finishes, and **Refunded** shows the request.
4. To test the restart, quit the app while the run waits and open it again. History still lists the run as waiting. Its card is back in Preview, and the approval link still works. Answer it, and the run carries on from Manager OK. Request isn't run again.

The webhook server listens while any wait is open, not only while a workflow has a Webhook trigger. After the last wait closes it keeps listening for another minute, so a link opened a moment late still gets an answer.

In `pnpm dev:ui:sim` (no Rust engine), both nodes and agent asks pause in the simulator. Answer from the Preview card. To resume a webhook wait, run `(await import("/src/lib/simulate-waits.ts")).deliver("refund-A-42", { paid: true })` in the dev console.

## How it works

- **Waits.** A paused node opens a `Wait` in the engine's `Waits` hub. A wait has a key, a kind (`approval` or `webhook`), a message, options, an optional correlation key and an optional deadline. Keys are stable across restarts:
  - the node id, for most nodes
  - `#<iteration>` added inside a loop
  - `/tool:<name>:<hash of the arguments>` for an agent's ask

  Time spent waiting doesn't count against the node's timeout.
- **Checkpoints.** The runtime saves the run when a node starts or finishes, when a wait opens and when one closes. Each save has status `running` or `waiting`, the node traces and the open waits. Unfinished runs are never pruned from history.
- **Resume.** `Runtime::resume` rebuilds the run from its record. Nodes that finished keep their outputs and aren't run again. A node that was waiting opens its wait again, with the same `since` and `deadline`, and the other nodes run as usual.
  - If the deadline passed while the app was closed, the wait times out as soon as it reopens.
  - `Runtime::answer` answers an open wait. If the run is saved as waiting but isn't going, it picks the run up first.
- **Startup.** `Runtime::restore` resumes every run saved as waiting, and any run that called one through Call workflow. A child run is picked up by its parent's Call workflow node, which attaches to the child instead of starting a new one. A run saved as `running` was cut off mid-step, so it's marked cancelled with "Minicoder quit while this run was going".
- **Agent asks.** A call to a tool on **Ask before calling** opens an approval with the options `Allow` and `Deny`. The message shows the tool and its arguments. If the call is denied, the model gets a tool error that says the user didn't allow it, plus their comment if there was one.

## Tests

| Test | What it covers |
|---|---|
| `a_paused_run_survives_quitting_the_app` (`src-tauri/src/tests.rs`) | The "done when", on the app's SQLite store. A run pauses, the app's tokio runtime is dropped mid-wait, and a new runtime on the same database file restores the run. Approving it then finishes it. |
| `a_run_paused_on_approval_survives_a_restart_and_completes` (`flow-runtime`) | The same restart with an in-memory history. Also checks that nodes that finished first aren't run again and that the wait keeps its deadline. |
| `answering_a_saved_waiting_run_resumes_it`, `a_deadline_that_passed_while_closed_times_out_on_restore`, `interrupted_runs_are_cancelled_and_saved_waiting_runs_can_be_cancelled`, `a_paused_sub_workflow_is_picked_up_by_its_parent` (`flow-runtime`) | The other restart paths. |
| `an_approval_pauses_its_branch_while_the_rest_runs`, `cancelling_a_waiting_run_closes_its_wait`, `a_resumed_run_keeps_what_settled_and_runs_the_rest` (`flow-engine`) | Pausing, cancelling and resuming in the engine. |
| `paused_runs_are_answered_over_http` (`flow-trigger/tests/hub.rs`) | Approval links (a bad signature is refused) and `/wait/<key>`. |
| `tools_on_the_ask_before_list_wait_for_approval` (`flow-nodes`) | Agent asks: Allow runs the tool, Deny returns the error. |
| `approval_branches_come_from_its_options` (`flow-copilot`) | The copilot knows both nodes and their ports. |

## Limits

- **A node that was running when the app quit runs again on restore**, unless it was waiting. Only waiting runs are resumed. A run that was mid-step is cancelled, not replayed, because replaying could repeat a side effect (an HTTP POST, a written file).
- **An agent's answer matches its exact call.** After a restart, the agent runs again from the start. Its earlier answers apply only if the model makes the same call with the same arguments. Otherwise it asks again.
- **Notifications have no buttons.** The desktop notification says where to answer: Preview, or the link shown there. It can't answer by itself.
- **Approval links work on this computer only.** The webhook server listens on 127.0.0.1. To approve from a phone you need a tunnel, or the hosted build (open decision #4).
- **Call workflow inside a loop** attaches each iteration to the first paused child run it finds for that node.
