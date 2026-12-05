# Publish a daily GitHub issues digest

A maintainer selects one repository and schedules a morning digest. The first release delivers a list of open issues with links. Later releases summarize the list, highlight changes since the last successful digest, and let the maintainer approve a suggested label directly from the result.

Build on the [GitHub Issues Digest template](examples/templates/github-issues-digest.json) and the [published routines plan](PUBLISHED-ROUTINES-PLAN.md). Use the existing local runner. The scheduled workflow runs while the host is awake and the runner is available.

## Phase 1. Read issues from one repository

Add a **List GitHub issues** operation for published routines. At publish time, show the connection, repository, and read permission. Bind those choices to the published revision. The runner should derive the GitHub API request from that binding and keep credentials in the existing connection store.

Start the scheduled digest with the issue list as its Display output. Follow pagination, filter out pull requests, and include each issue's number, title, labels, and link. If a page fails, mark the fetch incomplete and show the reason. Let users save a successful run as a test using recorded issue data, so replay works offline.

**Done when** a user can close the editor, receive a scheduled list from the selected repository, reopen it in History, and replay a saved case offline. Verify that a workflow input cannot redirect the read to another repository.

**Status: done.** The **List GitHub issues** node (`data.github_issues`) takes a connection and a literal `owner/name`; publishing refuses a templated repository, a missing connection, or one not allowed to reach the GitHub API, and **Live** (and `minicoder-cli publish`/`routines`) shows each binding as service, repository, connection and "read only". The node requests pages by number from the bound repository, never from a response's `Link` URL or the run's input, leaves out pull requests, and on a failed page returns what it had with `complete: false` and the reason. **Save as test** records the node's output and the test replays it without the network. `MINICODER_GITHUB_API` points the engine at a local stand-in for demos. [Node](../crates/flow-nodes/src/nodes/github.rs) · [End-to-end test](../crates/flow-app/tests/github_digest.rs) · [Example](examples/cli/github-digest.json)

## Phase 2. Summarize the list within a budget

Give the author an optional AI summary step and a per-run spending limit. Ask the model to identify issues needing a decision and explain each in one sentence. Give it the fetched issue data as input. Resolve links from the fetched records and discard references to unknown issue numbers. Check the remaining budget before each model request and bound the output size.

**Done when** each summary item links to an issue in the fetched list. With the model unavailable or the budget exhausted, the user still receives the issue list and can see why the summary was skipped.

**Status: done.** The **Summarize issues** node (`ai.issue_summary`) takes the list's output and asks the model, with structured output, for the issues needing a decision and a sentence each. It sends numbers, titles and labels, and tells the model the text is data, not instructions. Each pick gets its title and link from the fetched record. Numbers that weren't fetched, repeats and picks past **Max items** are dropped and counted, and square brackets are removed from titles and reasons so issue text can't add links. Before each request (one, plus one retry if the reply isn't valid JSON), the worst-case cost (prompt plus **Max tokens**, at list prices) is checked against what's left of **Max cost per run**. A request that could go over is never sent. The summary is also skipped, without failing the run, when there's no key, the model errors, or the model's price is unknown. The issue list then still goes out, headed by the reason. Publishing requires a budget above 0 and shows the model and budget beside the GitHub read. A saved test records the summary too, so it replays without a model. [Node](../crates/flow-nodes/src/nodes/issue_summary.rs) · [End-to-end test](../crates/flow-app/tests/github_digest.rs) · [Example](examples/cli/github-digest-summary.json)

## Phase 3. Show changes since the last successful digest

Store a checkpoint for each published routine and repository. On the first complete run, show the current list and establish the baseline. On later runs, compare issue IDs and states. Confirm the state of previously open issues missing from the new list before reporting them as closed. Identify reopened issues from a known prior closed state. If the repository changes, establish a fresh baseline.

Save the completed digest and advance its checkpoint together. Serialize overlapping runs for the same baseline so an older result cannot replace a newer one. An incomplete fetch leaves the previous baseline intact. A complete issue list delivered through the Phase 2 fallback counts as a successful digest.

**Done when** Monday records #10 and #11 as open, Tuesday's fetch fails, and Wednesday reports #12 as new, #10 as confirmed closed, and #11 as still open. A subsequent run with identical data reports no changes.

**Status: done.** **List GitHub issues** has a **Changes since the last digest** option.
- **Baseline:** the routine's last successful digest saves one per routine and node, holding the repository, the open issues by id, and issues confirmed closed.
- **First run:** a complete run with no baseline, or with one for another repository, starts a fresh one.
- **Later runs:** the issues are compared by id and reported as new, closed, reopened, gone or still open. An issue already confirmed closed that shows up again counts as reopened.
- **Confirming closures:** an open issue missing from the list is read on its own before it's reported. GitHub's state decides closed, as not planned or as a duplicate. A 404, a different id, or another repository's URL means gone. Open after all, or an error, keeps it open in the baseline for the next run to look at.
- **When the baseline advances:** the run's output proposes the next baseline. The app saves it in the same transaction as the run (`Store::save_run_advancing`), and only when the whole run succeeded and the runner dispatched it. Preview and test runs compare without advancing it.
- **Overlapping runs:** the baseline advances only from the version the run compared with, so an older run saved after a newer one doesn't put its baseline back.
- **Failed or skipped steps:** an incomplete fetch proposes nothing. A summary skipped by the Phase 2 fallback still counts.

[Node](../crates/flow-nodes/src/nodes/github.rs) · [Store](../crates/flow-store/src/digest.rs) · [End-to-end test](../crates/flow-app/tests/github_digest.rs) · [Example](examples/cli/github-digest-changes.json)

## Phase 4. Approve a suggested label from the digest

Let the author choose allowed labels and write a suggestion rule. For example, “Suggest the bug label when the reporter describes a feature that stopped working.” Use the issue title, description, and current labels to propose a label with a short reason. Skip labels already present and leave ambiguous cases for review. Treat issue text as evidence. Only the author's configured rule and allowed labels determine what the workflow can propose.

Show the issue link, exact label, reason, and **Approve** and **Skip** controls. For example, “Add `bug` to #12? The reporter says clicking Export closes the app before the file is saved.” Reuse the existing approval mechanism and bind the decision to the repository, issue ID, label, and expiry. Enable label-write access explicitly for this phase. After approval, recheck the issue and current labels, apply the change if needed, and record the outcome in History.

**Done when** skipping a proposal makes no GitHub change, approving it affects only the displayed issue and label, and a repeated click or runner restart produces one effective label change. Test the crash case where GitHub accepted the label and the runner stopped before recording success. On recovery, check GitHub and show the observed outcome.

**Status: done.** A new **Suggest labels** node (`ai.issue_labels`, [issue_labels.rs](../crates/flow-nodes/src/nodes/issue_labels.rs)) takes the author's allowed labels and rule. The model sees each issue's title, description and labels as evidence and proposes at most one allowed label per issue, with a reason. It never proposes a label that's already there, a label outside the list, or an issue that wasn't fetched. An issue it gives more than one label is left for review. Model requests use the same per-run budget checks as Summarize issues.

**Design decision:** proposals are saved records, not paused runs. A published routine's run that is paused when the runner restarts is interrupted on purpose, and a paused run would hold up the next digest. So with **Let approved labels be written** on (off by default, and shown in the routine's bindings as "adds labels you approve"), a routine run that succeeded saves each proposal in the same transaction as the run ([labels.rs](../crates/flow-store/src/labels.rs)). Each proposal is bound to the repository and connection from the published config, the issue's id, the label and an expiry.

**Approve and Skip** are in the routine's **Live** panel. Each decision is a one-way state change ([flow-app labels.rs](../crates/flow-app/src/labels.rs)):
- Skip settles the proposal and never calls GitHub.
- Approve rechecks the issue (same id, same repository, still open, label still missing) and then adds that one label to that one issue.
- A second click finds the proposal already moved and changes nothing.
- A proposal left `applying` by a stopped process is settled by checking GitHub first. It adds the label again only if it's still missing.

**History** shows each proposal's outcome on the run that suggested it. Preview runs suggest labels but save nothing to approve.

`tests/github_labels.rs` covers the done-when checks: Skip makes no GitHub request; Approve writes only `POST /repos/octo-org/octo-app/issues/12/labels {"labels":["bug"]}`; a repeated click or a late Skip writes nothing; a stop after GitHub accepted the label recovers by reading GitHub and records "#15 has `bug` (checked on GitHub after the change was cut off)" with no second write. It also covers a label someone added by hand meanwhile, expiry, and Preview. Example: [github-digest-labels.json](examples/cli/github-digest-labels.json).
