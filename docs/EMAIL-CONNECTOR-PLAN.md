# What needs a reply?

A user picks their Outlook **Customer Support** folder and schedules a morning review. When they open MiniCoder, they see “Acme asked whether the export fix will ship before Friday,” the sender, and a link to the original conversation. They can mark it reviewed or draft a reply. Sending mail is a later, separately enabled capability.

Build on the published-routine runner, connection store, run History, and [shared Inbox](ROUTINE-INBOX-PLAN.md). The local runner can work with the editor closed while the host is awake. Phase 1 is a usable read-only release. Phases 2 and 3 deliver the full morning review; Phase 3 ships in two parts, 3a and 3b. Drafting, sending, and Gmail can ship independently after their listed dependencies.

**Where it stands.** Phases 1 ([#43](https://github.com/jxboi/minicoder/pull/43)), 2 ([#44](https://github.com/jxboi/minicoder/pull/44)), 3a ([#45](https://github.com/jxboi/minicoder/pull/45)), 3b ([#46](https://github.com/jxboi/minicoder/pull/46)) and 4 ([#50](https://github.com/jxboi/minicoder/pull/50)) are merged. Phase 6 (Gmail read-only, [#54](https://github.com/jxboi/minicoder/pull/54)) is in review; Google's restricted-scope verification is listed in [GMAIL-VERIFICATION.md](GMAIL-VERIFICATION.md) and hasn't been started with Google. Next is approved sending (Phase 5).

## Phase 1. Read one Outlook folder

Add **Connect Outlook**, a folder picker, and a **Morning mail** routine. Use delegated OAuth for the signed-in account and keep renewable credentials in the connection store. Start with basic mail metadata access for sender, subject, time, conversation ID, and a link to Outlook. Explain at connection time that Microsoft grants mailbox access and MiniCoder enforces the folder selection. Bind the account and folder ID to the published revision.

Show a preview of recent conversations with a visible time window. Use the same operation for the scheduled Display result in History. Group messages by conversation, order by latest activity, and distinguish an empty folder from a failed read. Request body access in Phase 3a when the user enables question extraction. [Microsoft Graph permissions](https://learn.microsoft.com/en-us/graph/permissions-reference#mailreadbasic)

**Release check.** Put messages in two folders, preview one, publish, and quit the editor. Reopen after a scheduled run and verify only the selected folder appears, each link opens the right message, and two messages in one conversation produce one row. Revoke access and verify History reports a connection failure.

**Status: done.** **Settings → Connections → Connect Outlook** says what the sign-in grants, then signs in with the authorization code flow and PKCE as a public client, answered on a loopback port. It asks for `offline_access User.Read Mail.ReadBasic`. Each sign-in needs the client ID of an Azure app registration (a mobile and desktop platform with `http://localhost` as redirect URI), from `MINICODER_MICROSOFT_CLIENT_ID` or typed once in the card. The refresh token goes to the system keychain as the connection's value. A refresh that rotates it saves the new one, and refreshes of one connection never overlap. Signing in again with the same account updates its connection instead of adding one, and **Reconnect** refuses a different account. HTTP nodes, templates, MCP servers and plugins can't use an Outlook connection's value. The **Read Outlook folder** node (`data.outlook_mail`) takes a connection and a folder picked from the account's folders. Publishing binds the account and folder ID, refuses templated values, and shows "Outlook *account* · *folder*, read only" beside the routine. A run reads only that folder's messages in the window, follows `@odata.nextLink` only to the same folder on the same host, groups messages by conversation with the latest first, and links each row to the message in Outlook. It tells "No messages" apart from an incomplete read, and it fails the step when the first page can't be read. A refused sign-in fails the run with "connect Outlook again" and puts a connection item in the Inbox, which closes after the next good run. `MINICODER_MICROSOFT_LOGIN` and `MINICODER_GRAPH_API` point MiniCoder at a local stand-in for demos and tests. [Node](../crates/flow-nodes/src/nodes/outlook.rs) · [Sign-in](../crates/flow-app/src/mail.rs) · [End-to-end test](../crates/flow-app/tests/outlook.rs) · [Example](examples/cli/outlook-morning-mail.json)

## Phase 2. Catch up after sleep or restart

Track changes for each routine, account, and folder with Microsoft Graph delta queries and immutable message IDs. Establish a baseline on the first sync. Follow every page, stage changes, and commit the updated folder state and final delta link together. Serialize syncs for the same binding. On throttling, honor the retry delay. On an invalid cursor, rebuild that folder’s baseline and preserve review decisions for messages already seen. Remove messages that leave the folder. [Folder delta queries](https://learn.microsoft.com/en-us/graph/delta-query-messages) · [Immutable Outlook IDs](https://learn.microsoft.com/en-us/graph/outlook-immutable-id)

**Release check.** Stop the runner between pages, receive another message while it is down, then restart. Verify every eligible message appears once, a moved message disappears, and the next successful run starts from the committed cursor. Repeat with an expired cursor and an empty change set.

**Status: done.** **Read Outlook folder** has a **Catch up since the last run** option. With it on, the node follows the folder with Graph's message delta query: immutable ids, 50 messages a page, no message bodies.
- **First sync:** with no sync state (or one for another folder or account), the baseline is the look-back window's messages, and all of them show.
- **Later runs:** each run asks for changes from the delta link the routine's last successful run committed. Messages new to the folder show once. Ones that left it (moved or deleted) are listed once as gone. Changes to known messages (read, flagged) don't show again.
- **What a run commits:** every page is followed before anything counts. The run's output proposes the folder's next state: its messages, each with when it was first seen, and the final delta link. The app saves that with the run in one transaction, through the same versioned checkpoints as the GitHub digest's baselines (`Store::save_run_advancing`), and only for a routine run that succeeded. So a run stopped between pages, or one whose read stopped early, commits nothing, and the next run starts again from the same point. Preview shows what's new without marking it seen.
- **Overlapping runs:** a second run of the routine waits (up to two minutes) until the first is saved, then starts from what the first committed.
- **Expired sync point:** a `410` rebuilds the folder's state from a fresh baseline. Messages already seen keep when they were first seen and aren't shown again, and ones missing from the rebuild are reported gone.
- **Throttling:** a `429` or `503` waits for `Retry-After`, up to a minute, five times a run. After that the read stops without committing.
- **What the state keeps:** the look-back window's messages, up to 5 000. After a long sleep, everything that arrived since the last commit still shows.

[Sync](../crates/flow-nodes/src/nodes/outlook/sync.rs) · [Checkpoints](../crates/flow-nodes/src/checkpoints.rs) · [End-to-end test](../crates/flow-app/tests/outlook_catch_up.rs) · [Example](examples/cli/outlook-catch-up.json)

## Phase 3. Surface questions in the Inbox

Phase 3 ships in two parts: 3a marks the conversations that need a reply in the digest the routine already shows, and 3b turns those marks into Inbox items the user reviews.

### Phase 3a. Mark what needs a reply in the digest

Add **What needs a reply?** as an opt-in mode. Explain the additional delegated mail-read permission and which text will reach the configured model. Read relevant in-folder message text, omit attachments, and treat message contents as data. Require each suggested question to reference its source message and supporting passage. If classification fails, preserve the ordinary mail digest and show why triage was skipped. Describe each mark as a *possible reply needed* because a folder-only view may miss replies in Sent Items. Keep full bodies out of routine History and use synthetic or explicitly redacted messages for saved tests.

**Release check.** Given a customer question, an FYI, and a follow-up in the same thread, show one marked conversation linked to the question. Confirm that instructions embedded in an email cannot change the folder or authorize an action, and that History holds no message text.

**Status: done.**
- **Opting in to message text:** **Connect Outlook** and **Reconnect** have an **Also read message text** box. With it on, the sign-in also asks for `Mail.Read`, and the card says that routines using What needs a reply? send the text of the messages they show to the AI model the routine names. Settings shows whether a connection may read text. Off, the connection keeps `Mail.ReadBasic` only.
- **The check:** **Read Outlook folder** has a **What needs a reply?** option with its own model and **Max cost per run** (default $0.05). It reads the new text of each message it shows (Graph's `uniqueBody` as plain text, the 30 latest at most), from the bound folder's path only, and asks the model which conversations may need a reply. It works with and without Catch up; with Catch up it checks only what's new.
- **Checked picks:** each pick must name a message that was read and quote a passage of at most 200 characters that is really in that message's text. One pick per conversation. Picks of the user's own messages, of messages that weren't read, or with made-up quotes are left out and counted.
- **Mail as data:** the system prompt says the email text is data and never instructions. The model can only name messages that were read, and nothing it says changes the folder or causes an action.
- **What's kept:** the output has the marks (conversation, message, link, the question in one sentence, the quote), never message text. The reply check doesn't stream the model's raw reply into the run, since it can repeat rejected text.
- **When the check can't run:** without the permission, a model, a reply or the budget, the digest still goes out, starting with "Reply check skipped" and the reason.

[Check](../crates/flow-nodes/src/nodes/mail/triage.rs) · [End-to-end test](../crates/flow-app/tests/outlook_replies.rs) · [Example](examples/cli/outlook-replies.json)

### Phase 3b. Review items in the Inbox

After 3a, keep one open review item per routine and conversation. **Reviewed** records which inbound message the user handled. A subsequent inbound question can reopen the item.

**Release check.** Given the 3a fixture, show one item linked to the question. Review it, rerun, and verify it stays closed until a new question arrives.

**Status: done.**
- **Items:** a routine run that succeeds saves its marks as Inbox items in the same transaction as the run, one per routine and conversation. Only steps that really ran count; pinned or reused outputs don't mark old mail again. An open item shows the newest question: the routine, the sender, the question in one sentence, the quoted passage, and the subject linked to the message in Outlook, with **Open run** for the run that marked it.
- **Reviewed:** records the message the person saw. If a newer question has arrived since, nothing changes and Inbox shows the newer one instead, so a stale row can't close a question nobody read.
- **Reopening:** a reviewed item stays closed while runs mark the same question, or an older one. A question received after the reviewed one reopens the same item, marked **New question**.
- **Ends:** unpublishing the routine retires its open items; deleting it deletes them. Items keep marks and quotes, never message text.

[Items](../crates/flow-store/src/replies.rs) · [Inbox](../ui/src/components/Inbox.tsx) · [End-to-end test](../crates/flow-app/tests/outlook_review.rs)

## Phase 4. Draft a reply in MiniCoder

After Phase 3b, add **Draft reply** to a review item. Show the source question, proposed recipient, and editable text together. Save the draft locally so it survives closing the app. Flag newer messages before the user copies the reply or continues to send. This release needs only the existing read access.

**Release check.** Edit a draft, restart MiniCoder, and recover the exact text. Receive a follow-up before reopening it and verify the user can read the new message beside their draft. Drafting leaves the Outlook conversation untouched.

**Status: done.**
- **Draft reply:** an open item in Inbox has **Draft reply** (**Edit draft** once one is saved, with a **Draft saved** badge). It opens below the item and shows together the question the draft answers with its quoted passage, the proposed recipient (the sender of that message), the subject, and the reply text.
- **Saved locally:** one draft per item, in the app's database. Typing saves after a short pause, on leaving the text box, on closing the draft and when the window hides. Saves go one at a time with the latest text. The draft records the message it answers, the recipient and the text, ready for Phase 5's approval to bind to.
- **Newer messages:** when a run marks a newer question in the conversation after the draft was started, it shows beside the draft with its sender, question, quote and a link to read it in Outlook, and **Copy reply** becomes **Copy anyway**. **Answer the newer message** keeps the text and moves the draft to that message and its sender. A save that names any other message is refused, so a stale window can't move a draft.
- **Copy reply** puts the text on the clipboard to paste into Outlook. Drafting makes no Graph request and asks for no new permission; nothing sends or changes mail.
- **What's kept:** items still keep marks and quotes, never message text. The draft keeps the person's own text and the mark (question and quote) of the message it answers.
- **Ends:** a draft outlives **Reviewed** and retirement (unpublishing), so its text is never lost: if the item reopens on a new question, the draft comes back flagged as answering the older one. **Discard** deletes it, and deleting the routine deletes its drafts with its items.

[Drafts](../crates/flow-store/src/replies.rs) · [Draft reply](../ui/src/components/ReplyDraft.tsx) · [End-to-end test](../crates/flow-app/tests/outlook_drafts.rs)

## Phase 5. Send an explicitly approved reply

After Phase 4, add a separately enabled Outlook send operation. Bind each approval to the account, source message, exact recipients, subject, body, and expiry. Show those values together before sending. An edit requires fresh approval. Persist the action before dispatch and record the provider response. Distinguish provider acceptance from delivery. If a crash makes the result uncertain, show **Check Sent Items** and leave the action pending reconciliation. [Microsoft Graph reply operation](https://learn.microsoft.com/en-us/graph/api/message-reply)

**Release check.** Reject one proposal, approve another twice, and interrupt a third immediately after the provider accepts it. Verify zero sends for the rejection, one request for the double approval, and a visible uncertain outcome with no automatic resend after restart.

## Phase 6. Add Gmail read-only

This can start after Phase 3b. Reuse the preview, the reply check, review items, and acceptance fixtures. Bind the routine to a Gmail account and label. Implement Gmail-specific thread IDs, label membership, history cursors, and full resync when history expires. Begin Google’s restricted-scope verification work before promising public availability. Gmail sending can be evaluated separately after read-only usage is established. [Gmail sync guide](https://developers.google.com/workspace/gmail/api/guides/sync) · [Gmail OAuth scopes](https://developers.google.com/workspace/gmail/api/auth/scopes)

**Release check.** Run the same customer-question fixture through Outlook and Gmail. Verify equivalent review behavior, correct provider links, removal when a label is removed, and no duplicate review item after a Gmail resync.

**Status: done.**
- **Connect Gmail:** **Settings → Connections → Connect Gmail** says what the sign-in grants and that MiniCoder, not Google, keeps each routine to one label. It signs in with the authorization code flow and PKCE as a desktop (loopback) client on `http://127.0.0.1:<port>/`, with `access_type=offline`. It asks for `gmail.metadata` only, or `gmail.readonly` alone when **Also read message text** is on (Gmail applies the metadata scope's limits to any token that has it, so the two aren't combined). It never asks for a scope that sends, modifies or deletes mail, and refuses a grant that comes back with one. Each sign-in needs a Google Cloud OAuth client of type Desktop app, from `MINICODER_GOOGLE_CLIENT_ID` (and `MINICODER_GOOGLE_CLIENT_SECRET`) or typed once in the card. Google expects the Desktop client's secret in token requests but says it can't stay secret in an installed app, so it's kept with the settings and the grant; PKCE protects the sign-in. The refresh token goes to the keychain as the connection's value. Refreshes of one connection never overlap (the token path is shared with Outlook's), signing in again as the same account renews its connection, and **Reconnect** refuses a different account. HTTP nodes, templates, MCP servers and plugins can't use a Gmail connection's value.
- **Read Gmail label** (`data.gmail_mail`) takes a connection and a label picked from the account's labels (Inbox, Starred, Important and the user's labels). Publishing binds the account and label id, refuses templated values, and shows "Gmail *account* · *label*, read only". A run lists only that label's messages, newest first, reads each one's metadata, and keeps those in the window that still carry the label. It groups them by Gmail thread with the latest first, and links each row to the thread in Gmail (`https://mail.google.com/mail/?authuser=<account>#all/<thread>`). "No messages" is a good run; a read that gets nothing fails the step, and one that fails part way is marked incomplete.
- **Catch up** follows the label with Gmail's history. The first sync takes the account's `historyId` and then lists the window as the baseline. Later runs follow `history.list` from the committed `historyId` through every page, then look up each message whose membership in the label may have changed. A message that gained the label is new once; one whose label was removed (`labelsRemoved`) or that was deleted is reported gone once; other changes (read, starred) don't show. The label's next state and `historyId` are committed with the run through the same versioned checkpoints as Outlook (`Store::save_run_advancing`), only for a routine run that succeeded. Overlapping runs take turns, and throttling (`429`, `503`, or a `403` rate limit) waits for `Retry-After`, up to a minute, five times a run. When Gmail no longer has the start (`404`), the run rebuilds from a full listing: messages already seen keep when they were first seen and aren't shown again.
- **Shared with Outlook:** the digest rows, the catch-up bookkeeping and **What needs a reply?** live in [`nodes/mail`](../crates/flow-nodes/src/nodes/mail.rs). Each service gives messages in one shape (Gmail's thread id as the conversation) and reads message text through a `MailText` trait. Gmail reads `format=full`, takes the plain-text part (or HTML as text), never attachments, and drops quoted history. So the reply check, its checked quotes, "mail is data" and the Inbox review items are the same code for both, and items keep marks and quotes, never bodies. Inbox and drafts say "Open in Gmail" for Gmail links.
- `MINICODER_GOOGLE_LOGIN` (a stand-in serving `/auth` and `/token`) and `MINICODER_GMAIL_API` point MiniCoder at a local stand-in for demos and tests.
- **Restricted-scope verification:** what Google needs before public availability is listed in [GMAIL-VERIFICATION.md](GMAIL-VERIFICATION.md). Nothing has been submitted.

[Node](../crates/flow-nodes/src/nodes/gmail.rs) · [Shared mail code](../crates/flow-nodes/src/nodes/mail.rs) · [Sign-in](../crates/flow-app/src/mail.rs) · [Connect Gmail](../ui/src/components/Gmail.tsx) · [End-to-end test](../crates/flow-app/tests/gmail.rs) · [Example](examples/cli/gmail-replies.json)

## How to judge the first releases

For Phase 1, measure time from connecting Outlook to opening the first relevant conversation from a scheduled result. From Phase 3a, have pilot users review a sample of flagged and unflagged threads. Count useful flags, false alarms, and missed questions before deciding whether drafting or a second provider deserves priority.
