# Create and revise connected items

Use the [Rust-backed browser launch](../SKILL.md#browser-with-rust-backend) with a fresh in-memory store and the CLI examples. Open the editor in a fresh browser context. Chat opens by default. The sidebar should show Greet and Shout. With no seed, verify there is no placeholder workflow.

Run [the browser regression](../../../../ui/tests/chat.browser.cjs) with an existing evidence directory. This script changes AI settings only in the disposable profile and uses a scripted loopback model. It needs no keys or connected accounts.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_RECORD_VIDEO=1 node ui/tests/chat.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

1. Choose **Plan an event** and send the workshop prompt. Expect a 50-seat event, an unpublished registration form linked by event ID, and a workflow bound to the form slug with triggers off. Verify the Outlook setup message. No email should go out.
2. Rename the chat and reload. Resume **Workshop planning** and request 80 seats, a dietary field and a laptop reminder. **Discard** leaves all three items unchanged. Repeat and **Apply changes**. Check all three saved values through the API.
3. Open the workflow card and choose **Edit in Chat**. A rename updates the same workflow. Return to the first conversation and open the form and event cards. Verify **Edit in Chat** on both. Delete the conversation and check the event remains.
4. Ask for a local display workflow for new registrations. Enable only that listener, submit one practice registration, verify one successful run and one occupied seat, then disable the listener.
5. Keep the light and dark screenshots, accessibility snapshots and recording. Follow [cleanup](../SKILL.md#cleanup).

For first-launch coverage, repeat the in-memory launch on a fresh port without `--seed docs/examples/cli`. Run `node ui/tests/chat-empty.browser.cjs http://127.0.0.1:15318` with that server URL and Playwright available. Verify missing-key recovery preserves the prompt, Stop cancels the model request, ambiguous input gets a clarification, and **New workflow** creates the first workflow only on demand.

Recorded with Chrome 158 on macOS, local Rust backend and scripted model. [Chat home](../../../../docs/media/chat-home.jpg) · [Connected items](../../../../docs/media/chat-created.jpg) · [Review](../../../../docs/media/chat-review.jpg) · [Walkthrough](../../../../docs/media/chat-walkthrough.mp4)

## Create one item inside a module

Start a fresh seeded [Rust-backed browser server](../SKILL.md#browser-with-rust-backend) with no existing forms or events. Use a separate disposable profile from the connected-items recipe. Run the scripted model against that server.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_RECORD_VIDEO=1 node ui/tests/chat.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence --modules
```

1. In **Mini apps**, describe a feedback form. Expect the saved, unpublished form to open on **Fields** with name, rating and comment fields. Use **Create with AI** to add a second form. **New mini app** still opens the template gallery.
2. In **Events**, describe a workshop. Answer the seat question with 50. Verify nothing is created until the answer, then check the saved event opens with the correct local time and quota. **New event** still opens the manual editor.
3. Ask for a meetup and a registration form. Check **Continue in Chat** preserves the description without sending it or creating either item. Test a proposed edit, duplicate name, invalid time range and **Stop**. Retry with a distinct name and verify just one additional event.
4. Retain the screenshots, snapshots and video, then follow [cleanup](../SKILL.md#cleanup).

Recorded in Chrome 158 on macOS with the Rust backend and a scripted model. [Mini app prompt](../../../../docs/media/ai-mini-app.jpg) · [Generated fields](../../../../docs/media/ai-mini-app-created.jpg) · [Event clarification](../../../../docs/media/ai-event-question.jpg) · [Saved event](../../../../docs/media/ai-event-created.jpg) · [Dark theme](../../../../docs/media/ai-event-dark.jpg) · [Chat handoff](../../../../docs/media/ai-connected.jpg) · [Walkthrough](../../../../docs/media/module-ai-walkthrough.mp4)

## Recover a waitlist request

Start a fresh seeded [Rust-backed browser server](../SKILL.md#browser-with-rust-backend) and run the scripted Christmas request from [the people and lists plan](../../../../docs/PEOPLE-AND-LISTS-PLAN.md#phase-0-chat-only-uses-settings-that-exist).

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_RECORD_VIDEO=1 node ui/tests/chat-waitlist.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

1. Check that an unsupported `whenFull: "skip"` produces a readable reply listing the valid options and saves no event or form.
2. In **New chat**, ask for a 30-place event and registration form with a waitlist. The model puts `whenFull: "waitlist"` on the form. Expect cards for an ordered list, the event and the unpublished form. The event links to the list and the form uses `tell`.
3. Submit 31 practice registrations. Check that the first 30 are confirmed. Open the event card and check that **Waitlist (1)** shows Guest 31 in first position with 30 seats taken.
4. Keep the light and dark screenshots, accessibility snapshots and recording. Follow [cleanup](../SKILL.md#cleanup).

Recorded in Chrome 158 on macOS with the Rust backend and a scripted model. [Chat](../../../../docs/media/chat-waitlist.jpg) · [Guest 31](../../../../docs/media/chat-waitlist-guest.jpg) · [Walkthrough](../../../../docs/media/chat-waitlist.mp4)
