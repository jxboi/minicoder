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
