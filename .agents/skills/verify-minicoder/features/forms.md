# Submit a published form and resume a waiting run

## Published form

Use the [Rust-backed browser launch](../SKILL.md#browser-with-rust-backend) and the disposable SQLite profile and foreground runner from [Publish and stop a routine](published.md). Use editor HTTP port `15347`, set the editor's `--port` to `15348` for answer links, and set `webhookPort` to `15349` in `routine-settings.json`. Reserve all three loopback ports before starting. Seed `docs/examples/cli` and leave the other workflows' triggers off.

1. Open **Workshop sign-up**. Choose **Publish** in the top bar and **Publish** inside the panel. In **Live**, confirm revision `r1` and runner status **Online**. Copy the form link ending in `:15349/forms/workshop`, then open **History** and confirm **No runs yet**.
2. Open the form link in another tab. Submit with Guests set to `-2` and then `1.5`. Both should show **Enter a whole number of zero or more** beside Guests and leave History empty. A valid submission with `0` should confirm one person. Reload the form and check the two-guest case below. Enter **Your name** as `Grace Example`, **Email** as `grace@example.test`, **Session** as **Afternoon (1–4)**, and **Guests** as `2`. Choose **Save my seat**. Confirm **Booking** shows `Grace Example <grace@example.test> booked Afternoon (1–4) for 3 people.`
3. Back in the editor, confirm exactly two successful `r1` entries labeled **Form /forms/workshop**. Use **Open this run in Preview** and verify the same booking. Capture the booking and History entry.
4. On a form configured with **What guests see after submitting: Wait for a workflow result** (and optional **Organizer contact**) whose downstream workflow fails, submitting shows `The workflow could not finish, so no result or booking was confirmed`, the run reference, guidance to contact the organizer without submitting again, no `Send another response` button, and no raw internal error.

Previously saved Workshop copies can enable **Whole numbers, zero or more** in the Guests field settings. Republish the workflow to update its guest page.

## Wait for answers

Keep the same disposable editor running. Seed the [Verify form answer fixture](../../../../docs/examples/verification/form-answer.json) from the repository root. The API creates a workflow and saves the fixture under its generated ID.

```bash
node --input-type=module <<'JS'
import { readFile } from "node:fs/promises";

const workflow = JSON.parse(await readFile("docs/examples/verification/form-answer.json", "utf8"));
async function call(command, args) {
  const response = await fetch(`http://127.0.0.1:15347/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(args),
  });
  if (!response.ok) throw new Error(`${command}: ${await response.text()}`);
  return response.json();
}

workflow.id = (await call("workflow_create", { name: workflow.name })).id;
await call("workflow_save", { workflow });
JS
```

1. Reload the editor, open **Verify form answer**, and go to **Preview**. Choose **Run with these inputs (⌘↵)** by tooltip. Confirm **Waiting for your answers** and **Choose a room**.
2. Use **Copy answer link** and open it in a guest tab. The link uses the editor trigger hub at `127.0.0.1:15348`. Enter `Studio 4` in **Room** and submit the form.
3. Return to **Preview**. Confirm the wait clears, the same run succeeds, and **Submitted answers** contains `Studio 4`. Verify **History** contains one run. Capture the result after the wait clears so the signed URL stays out of the evidence.

Close both tabs and follow [verification cleanup](../SKILL.md#cleanup) for the editor, runner, and disposable profile. Keep screenshots and tab snapshots outside the profile.
