# A shared Inbox for MiniCoder routines

Open **Inbox** to see which background routines need a decision or a repair. For example, a maintainer with two GitHub digests can review both label suggestions from one screen. Each decision still belongs to the run that proposed it.

Ship the phases in order. Phase 1 is a complete first release. Phases 2 and 3 add failure handling and optional desktop notifications.

## Phase 1. Review pending approvals across routines

Add **Inbox** to the sidebar with a count of pending approvals. Show the repository, issue link, proposed label, reason, and originating routine on each row. Let users **Approve**, **Skip**, or open the original run. When the last item is settled, show “You're all caught up.”

Read the existing SQLite label proposals across workflows in one paginated query. Use a stable order and compute the badge count across all pages. Apply expiry before counting and listing. Reuse the proposal ID and the existing decision service for every action. This keeps GitHub writes, permission checks, expiry, and crash recovery consistent across Inbox and Live. Refresh when the view opens, after decisions, and while it is visible so it picks up changes from the separate runner process. [Proposal store](../crates/flow-store/src/labels.rs) · [Decision service](../crates/flow-app/src/labels.rs)

**Release check.** Run two digests for different repositories while the desktop is closed. Reopen it, approve one proposal, and skip the other. Verify both outcomes in History, one GitHub label write, and an empty Inbox. Repeat with the same proposal open in Live and Inbox. A decision or expiry in one view must prevent a stale action in the other. [Existing label integration tests](../crates/flow-app/tests/github_labels.rs)

**Status: shipped.** `Store::pending_labels` reads every routine's pending suggestions in one keyset-paged query (soonest to expire first, then by id) whose count covers all pages; proposals past their expiry are neither listed nor counted, and a deleted workflow's are left out (deleting a workflow now also deletes its suggestions). `Labels::inbox` / `Routines::inbox` expire every routine's pending suggestions and settle any a stopped process left unsettled first, then return a page and the cursor to the next. The desktop app and `flow-server` expose it as `inbox`; Approve and Skip are `label_decide`, the decision service Live uses. The sidebar's **Inbox** shows the count (polled every 15 s, every 4 s while open, and on focus); each row has the routine, repository, issue link, label, reason, expiry, **Open run**, **Skip** and **Approve**. A click on a row another view already settled changes nothing and says "Already decided". Test: `crates/flow-app/tests/inbox.rs` (two digests for different repositories run with the app closed; one approval, one skip, one GitHub write; a Live skip then a stale Inbox approval; expiry; History).

## Phase 2. Group failures that need intervention

Start with one failure a user can fix directly: a GitHub connection that requires reauthorization. Carry a structured failure reason and connection ID from the failed operation to the runner. Use that reason to open an Inbox item with the routine name, first and latest failure times, occurrence count, and a link to the affected connection settings. Keep the individual failed runs available in History.

Group occurrences by routine, failure reason, and connection ID. Count each run once, including after restart. Keep the item open until a later run successfully uses that connection or the routine is retired. A settings visit alone cannot confirm recovery. If the problem returns after recovery, open a new item. Include open failures in the sidebar count.

**Release check.** Simulate three scheduled runs failing on one expired connection. Expect one item showing three occurrences. Restart the runner and desktop, repair the connection, and complete a successful read. Verify that the item closes, all three failed runs remain in History, and a failure in another routine stays open.

## Phase 3. Notify users when new items need attention

Add separate opt-in desktop settings for new approvals and new failure groups. Send one notification when an item first opens. Repeated failures in an open group, successful runs, and settled items stay quiet. Opening a notification should take the user to its Inbox item or, if already resolved, to the originating run.

The existing desktop notifier uses a Tauri app handle. Start with delivery while the desktop process is running. On launch, load items accumulated while it was closed into Inbox without sending a burst of old alerts. Track delivery per item across restarts. If OS permission is denied, keep the item available in Inbox and show the notification setting's status. [Desktop notifier](../src-tauri/src/notify.rs)

**Release check.** With notifications off, create a proposal and verify it appears only in Inbox. Enable failure alerts, trigger the same failure twice, and expect one notification. Open it, resolve the issue, restart MiniCoder, and verify it stays resolved without another alert.
