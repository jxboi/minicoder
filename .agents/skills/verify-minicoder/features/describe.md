# Draft and revise a workflow

From the Chat home page, choose **New workflow (⌘N)** to open an empty canvas, generate a draft, run it with sample input, and undo an accepted edit.

## Sub-features

- `describe-draft` populates an empty canvas.
- `describe-preview` shows a result for input entered in Preview.
- `describe-undo` restores the draft after a proposed edit is accepted.
- `describe-question` leaves the canvas empty when the composer needs a clarification.

## How to get to it (user POV)

In the workflow sidebar use the button titled **New workflow (⌘N)**. On the empty canvas choose **Describe a workflow**, **Try a sample workflow** (opens **Singapore Shift Brief** with no AI key or account), or **Browse templates**. In an empty Preview, use **Try a sample workflow** or **Open editor**. On an existing workflow choose **Command menu → Describe a workflow… → Edit this one**.

## Driving it with the browser simulator

Preconditions: the [simulator](../SKILL.md#browser-simulator) in a fresh browser context. Use only the prompts below.

1. Choose **New workflow (⌘N)** and **Describe a workflow**. Fill the textbox with placeholder starting `Describe a workflow,` with `Turn a short note into a checklist.` Use the button titled **Generate workflow**. The canvas should show **Start → Do the task → Result**.
2. Select **Preview**, fill the `input` field with `Pack a notebook`, and use the button titled **Run with these inputs (⌘↵)**. Check the **Result** output and a new run in **History**. The response is simulated.
3. Return via **Editor** and open **Command menu → Describe a workflow… → Edit this one**. Fill the textbox with placeholder starting `What should change?` with `Summarize before showing the result`, then choose **Propose changes** by tooltip. Verify the proposal adds **Summarize**. Choose **Accept** and confirm the node remains on the canvas after review closes. Use **Undo (⌘Z)** by tooltip and verify **Summarize** is absent while the original nodes remain.
4. On another empty workflow, submit `Run every morning, but only when I press Run.` Check the clarification about schedule versus manual operation, the empty canvas, and disabled **Run**.

Capture the result and the edit review or before/after Undo, then close the disposable browser context.

## Verify draft requirements and the published RSVP

Use the disposable editor and foreground runner from the [Published form recipe](forms.md#published-form). Keep both local and use `--no-keychain`. The browser regression configures a scripted loopback model in the disposable profile. It requires no provider credentials.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright node ui/tests/copilot-draft-quality.browser.cjs http://127.0.0.1:15347 http://127.0.0.1:15349 /absolute/path/to/evidence
```

- **Exact echo**. The fixture connects Display to the whole input. Verify the draft warns about the output before the user runs it. With a corrected draft, run an ordinary phrase and JSON-looking text in Preview and check that both appear unchanged.
- **Workshop signup**. The first model reply puts respondent instructions in the clarification slot. The composer retries and shows a draft with required Name and Email, optional dietary notes, and a fixed thank-you.
- **Workshop RSVP**. The incomplete draft must flag optional Email, missing Guests, the passthrough calculation, and the fixed reply. With the complete fixture, publish the workflow, open the guest link, confirm Name, Email and Guests are required, and submit Maya with 2 additional guests. The guest page must show `Maya booked for 3 people.`

Close the browser and follow [verification cleanup](../SKILL.md#cleanup). Keep the screenshots outside the disposable profile.

## Gotchas

- These prompts exercise simulator rules. Draft quality and provider failures need a separate backend run with a deterministic provider fixture.
- [#116](https://github.com/jxboi/minicoder/issues/116) tracks draft warnings hidden by a template suggestion. [#117](https://github.com/jxboi/minicoder/issues/117) tracks Ollama prompt truncation. Both were reported on PR #115.
