# MiniCoder verification map

Start with the control or result the user named.

| What the user sees | Recipe | Entry point |
| --- | --- | --- |
| **Mini apps** or **Events** → **Create with AI**, **Continue in Chat** | [Create one item inside a module](chat.md#create-one-item-inside-a-module) | Browser with Rust backend and loopback model |
| **Chat**, **New chat**, **Edit in Chat**, **Apply changes**, **Discard** | [Create and revise connected items](chat.md) | Browser with Rust backend and loopback model |
| **Chat** → registration form with a waitlist | [Recover a waitlist request](chat.md#recover-a-waitlist-request) | Browser with Rust backend and loopback model |
| **Empty canvas**, **Try a sample workflow**, **Browse templates**, **Open editor** | [Draft and revise a workflow](describe.md) | Browser with Rust backend or simulator |
| **Describe a workflow**, **Preview**, **Edit this one**, **Undo** | [Draft and revise a workflow](describe.md) | Browser simulator |
| **Describe a workflow**, **Check this workflow**, computed guest confirmation | [Verify draft requirements and the published RSVP](describe.md#verify-draft-requirements-and-the-published-rsvp) | Browser with Rust backend, loopback model fixture, and published runner |
| **Inputs**, **Run**, **History** (**Open run #N**, **All / Failed / Waiting** + search), **Save as test**, **Edit test**, **Run tests**, **Results out of date** | [Preview and save a test](greet.md#driving-it-with-the-browser-and-script) | Browser with Rust backend |
| **Workflows → Retry** from Chat, **New from template**, **Preview → History → Retry**, **Draft reply**, **Send…**, **Approve and send** | [Recover editor and Outlook reply requests](editor-recovery.md) | Chrome on macOS with Rust backend and loopback Outlook stand-in |
| **Publish**, **Live** (**Webhook URL**, **Show test request → Copy sample**, **Review changes**), **History**, **Pause**, **Unpublish** | [Publish and stop a routine](published.md) | Browser with Rust backend and foreground CLI runner |
| **Read Notion database → Connect Notion**, **Use Customer Feedback**, **Refresh databases**, **Inbox** | [Connect and recover a read-only Notion workflow](notion.md) | Browser with Rust backend and loopback Notion stand-in |
| **Allow approved Notion writes**, **Create Notion page**, **Choose destination**, **Approve and create page**, **Approve and update page**, **Reject** | [Write to Notion after approval](notion-writes.md) | Browser with Rust backend and loopback Notion and Outlook stand-ins |
| **Workshop sign-up**, **Copy the form link**, **Copy answer link** | [Submit a published form and resume a waiting run](forms.md) | Browser with Rust backend and foreground CLI runner |
| **Mini apps**, **Test form**, **Check answers**, **Save practice submission**, **View practice record**, **Records**, **Download CSV** | [Validate a Mini App submission and export records](mini-apps.md) | Browser with Rust backend |
| Mini Apps **Share**, **Open Local network setting**, **Test link**, guest availability, published URL changes, and **Source** filters for practice and guest submissions | [Verify guest links, registration availability, and submission sources](mini-apps.md#verify-guest-links-registration-availability-and-submission-sources) | Browser with Rust backend and published runner |
| **New from template** search, task chips, **No setup needed**, direct Preview for no-setup templates, and checklist for setup/companion templates | [Verify mail template setup](mini-apps.md#verify-guest-links-registration-availability-and-submission-sources) | Browser with Rust backend, no accounts or AI keys |
| **Find records** filters, **Ask with mini app** in the Inbox with prefilled answers, *Register patron*'s **Already registered** | [Verify Find records and Ask with mini app](mini-apps.md#verify-find-records-and-ask-with-mini-app) | Browser with Rust backend |
| **Events**, **New event**, **No sign-up form linked**, **Create sign-up form**, **Linked sign-up forms**, **Cancel**, **Retry**, **Arrived full or closed** | [Verify Events and Mini Apps editing, recovery, and keyboard navigation](mini-apps.md#verify-editing-recovery-and-keyboard-navigation) | Browser with Rust backend |
| **People**, **Forget this person**, a form's **Match people by** and **Customer ID**, **Settings → People** | [People and customer IDs](people.md) | Browser with Rust backend |
| **Lists**, **New list**, **Add people**, **History**, **Move … up**, **Add to list**, **List changed**, **Email list members** | [Lists](lists.md) | Browser with Rust backend |
| A form's **Who can submit**, **Not on the list** | [Who can submit](gate.md) | Browser with Rust backend |
| An event's **Waitlist**, **When full, add to**, **Strict order**, **Also offer seats on**, **Promote** | [Waitlists](waitlist.md) | Browser with Rust backend |
| An event's **Reserved seats**: **Reserve seats for**, **Seats**, **Until** | [Reserved seats](reserved.md) | Browser with Rust backend |
| A list's **Members come from: A rule**, **Save rule**, **Stop using the rule** | [Rule lists](rule-list.md) | Browser with Rust backend |
| Workflow sidebar **Export** and **Delete** with the keyboard | [Verify editing, recovery, and keyboard navigation](mini-apps.md#verify-editing-recovery-and-keyboard-navigation) | Browser with Rust backend |
| **Duplicate as draft**, **Export with saved tests**, **Review saved tests** | [Copy workflows and export selected saved tests](greet.md#copy-workflows-and-export-selected-saved-tests) | Browser with Rust backend and a separate clean import profile |
| **Schedule**, **Repeats**, **Time**, **Time zone**, **Advanced: cron** | [Set weekdays and time](published.md#set-weekdays-and-time) | Browser with Rust backend and foreground CLI runner |
| `run --with`, `--set`, `--input`, `list` | [Run Greet and Shout](greet.md) | CLI |

Use [Launch and Doctor](../SKILL.md#launch) before driving. In the browser, quoted text names a visible control, field label, or exact tooltip as indicated. For duplicate controls use the named section or tooltip. Record the Git revision, entry point, browser or OS, fixture, and actual outcome. Mark blocked and unrun paths explicitly. A browser run leaves native window, keyboard, Keychain and launchd behavior pending.

## Recorded coverage

| Run | Build and entry point | Result |
| --- | --- | --- |
| Describe → Preview → edit → Undo, plus conflicting instructions | `173dd4d`, Chrome on macOS, browser simulator | Draft rendered, Preview completed, the accepted Summarize step disappeared on Undo, and the conflicting prompt asked for clarification. [Preview evidence](../../../../docs/media/verification-map-describe.jpg) |
| Shout Preview, saved test, and History | `173dd4d`, Chrome on macOS, Rust backend with an in-memory store | `MAYA!`, blank test name disabled saving, one test passed, and the read-only History check still showed one run. Greet displayed `HELLO, MAYA!` and explained its saved-test restriction. [Saved-test evidence](../../../../docs/media/verification-map-shout.jpg) |
| Greet and Shout CLI | `173dd4d`, debug CLI on macOS | Both input forms returned `HELLO, CI!`. A separate command found the saved child workflow. |
| Publish and stop, Notion recovery | Source-checked recipes | Runtime steps pending. Native window, Keychain, and launchd coverage pending. |
| Published form and wait for answers | `cefdf8a`, Chrome on macOS, Rust backend and foreground CLI runner | Workshop sign-up returned a booking for three and recorded one successful revision 1 run. The signed answer link resumed a separate run with `Studio 4`. [Published run](../../../../docs/media/verification-map-form-history.jpg), [resumed run](../../../../docs/media/verification-map-form-answer.jpg) |
| Mini App validation and CSV export | `cefdf8a`, Chrome on macOS, Rust backend with a disposable SQLite profile | The invalid email left Records empty. The valid submission produced one record and one CSV data row. [Records evidence](../../../../docs/media/verification-map-mini-app-records.jpg) |
| Workflow and template startup, History retry, and Outlook reply approval | `942f92c`, Chrome on macOS, Rust backend and local Outlook stand-in | All six regressions passed. The latest draft reached approval once, and the stand-in recorded one send after approval. [Approval evidence](../../../../docs/media/macbook-qa-200.jpg), [walkthrough](../../../../docs/media/macbook-qa-walkthrough.mp4) |
| Medium feedback regression (`medium-feedback-231-246.browser.cjs`): #231, #234, #235, #237, #241, #243, #245, #246 | `fix/medium-feedback-231-246`, Chrome on macOS, Rust backend, foreground CLI runner, and loopback Outlook/Notion stand-ins | All 8 flows passed: template search/filters, Events linked-form creation, guest failure reference + Organizer contact, Webhook Live endpoint + masked **Review changes** diff, **Edit test** in place, preserved `#N` History filters/search, and separate Notion approval outcomes (light + dark theme). [Dark outcome evidence](../../../../docs/media/m231-notion-outcome-dark.jpg), [walkthrough](../../../../docs/media/medium-feedback-walkthrough.mp4) |

## Browser regression for issues #238–#252

Run `node ui/tests/open-issues-238-252.browser.cjs EDITOR_URL PUBLISHED_EDITOR_URL RUNNER_URL CLEAN_IMPORT_URL EVIDENCE_DIR` using loopback URLs. Start the editor with the Notion stand-in, the published editor and runner with a disposable SQLite profile, and a second empty Rust server for the import. Set `PLAYWRIGHT_MODULE` if Playwright is installed outside the checkout. The script saves a JPEG and an accessibility snapshot for each flow.

## Maintenance

When a label, behavior, or fixture changes, update the index and its linked recipe in the same PR. Run the affected steps from disposable state, check both the outcome and cleanup, and replace the evidence with the new revision and entry point. Keep review artifacts outside disposable state. Add user journeys to the map when they need their own preconditions or proof.

The structure follows the runtime-verification segment of [Lauren Tan’s talk](https://ai.engineer/code/2026/talks/lauren-tan) (1:11:00) and pstack’s [verification skill](https://github.com/cursor/plugins/blob/main/pstack/skills/create-verification-skill/SKILL.md) and [feature-map example](https://github.com/cursor/plugins/tree/main/pstack/skills/create-verification-skill/references/feature-map-example).
