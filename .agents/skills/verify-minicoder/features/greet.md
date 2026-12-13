# Run a workflow that calls another workflow

Run the shipped Greet workflow with a supplied name. Greet calls Shout and displays its uppercased greeting.

## Sub-features

- `greet-text` supplies the name as a field and prints the Display result.
- `greet-json` supplies the same name as JSON and includes the result and status in JSON.
- `greet-child` checks that the Shout workflow saved via `--with` can be listed from a separate process.

## How to get to it (user POV)

- In a terminal, run `minicoder-cli run docs/examples/cli/greet.json --with docs/examples/cli/shout.json --set name=CI`.
- Supply the same name with `--input '{"name":"CI"}' --json` for structured output.
- Use `minicoder-cli list` with the same data directory to see the saved child workflow.

## Driving it with scripts/greet

Preconditions: a debug MiniCoder CLI and the repository's Greet and Shout examples.

- Run `.agents/skills/verify-minicoder/scripts/greet /absolute/path/to/minicoder-cli`. Doctor must find an empty store.
- The first run must exit 0 and print `HELLO, CI!`. The second must exit 0 and report `succeeded` with a single Display output titled `Greeting` and the same value.
- A new CLI process running `list` must show `cli-shout` named `Shout`. This checks persistence through a user command.

## Gotchas

- Keep both invocations on the same disposable data directory so the second run can resolve the child workflow saved by the first.
- Keep stderr separate from stdout. The progress and run summary are on stderr.
- The standalone Greet JSON runs from its file. The documented saved workflow in this recipe is Shout.

## Driving it with the browser and script

Preconditions: start the [Rust-backed browser](../SKILL.md#browser-with-rust-backend) with the in-memory store and seeded examples. Greet and Shout must both be present.

1. In the workflow sidebar open **Shout**, choose **Fit view (F)** by tooltip, then **Preview**. Fill the textbox labelled **Text** with `Maya`. Use the button with tooltip **Run with these inputs (⌘↵)**. Check **Shouted** reads `MAYA!` and **History** contains one run.
2. Click the run row's number to open it, then click **Save as test** in the run header. In the **Save as test** dialog fill **Name** with `Shout Maya`, keep the Shouted expectation, and click **Save test**. Check that the **Tests** region shows the test. Clearing **Name** before saving must disable **Save test**.
3. Click **Run test** for one saved test (**Run tests** for several). Check **1 passed**, and that test execution did not create a second History row. Confirm from the same backend:

   ```bash
   curl -fsS http://127.0.0.1:15317/api/run_list -H 'Content-Type: application/json' \
     -d '{"workflowId":"cli-shout"}'
   ```

   Expect a one-element array with status `succeeded`. Save a screenshot of Shouted, History and Tests together.
4. Open **Edit test** on the saved test to rename or revise inputs/checks, confirm live **Changes** (and preserved `[redacted]` inputs), then click **Save & run test** to update in place and rerun cleanly against the draft.
5. Focus **Run test** and press Tab to reach the saved test name. Press Enter to expand the expectation and Space to collapse it. In **Editor**, select the **Upper-case** Code step and replace the script with `throw "Synthetic regression";`. In **Preview**, expect **Results out of date** with the previous pass count hidden. Run once in Preview to produce a failed run alongside passing runs, check **Failed** / **Waiting** status filters and search in **History** preserve original `#N` run numbers, and choose **Run test** again to confirm **1 failed**. Use a fresh seeded store for another passing run.

For CLI coverage, follow [the existing Greet helper](#driving-it-with-scriptsgreet). The simulator has no saved-test persistence. Make a new disposable run before repeating either recipe.

Open Greet and repeat the run with **Name** set to `Maya`. Verify **Greeting** shows `HELLO, MAYA!`. Opening its successful History run for review should explain that runs which call another workflow can’t be saved as tests yet. Use Shout for the saved-test path. Close the context and stop the server when finished.

## Open original runs with the keyboard

In Preview History, Tab from **Pick for comparison** to **Open run #1**. Press Enter to show that run's stored result. Repeat with a failed run and verify its original error appears without adding another run. Comparison, Replay and Delete must remain separate controls.

## Compare two matching runs (#404)

Run **Shout** twice in Preview with the same **Text**. In **History** tick **Pick for comparison** on both and choose **Compare runs**. Expect **Same outcome everywhere**, the **Earlier** / **Later** run details and the input rows, then **Show all 3 matching steps** with no step rows under it. One click shows all three and turns it into **Hide all 3 matching steps**. With one changed step it reads **Show N matching steps** under the changed one (#328). [The browser regression](../../../../ui/tests/compare-all-match-404.browser.cjs) drives this.

## Copy workflows and export selected saved tests

1. In **Shout** Preview, run with synthetic input and save two named tests. Use the standard **Export** action and confirm the file has no saved tests.
2. Open the command menu and choose **Export with saved tests**. Expand a test and verify its input, expectations and recorded outputs are visible. Select one test and use **Export selected tests**. Import the file in a separate empty profile, open **Tests**, and run the imported test. Confirm only the selected test was imported and it passes.
3. Choose **Duplicate as draft** in the command menu, then repeat from the original's sidebar actions. Each copy should open in Editor with a distinct name, triggers off, and no History or saved tests. Check that Call workflow steps keep their target references and webhook secrets and form access codes are cleared from the copy.
