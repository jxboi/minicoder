# Who can submit

[docs/PEOPLE-AND-LISTS-PLAN.md](../../../../docs/PEOPLE-AND-LISTS-PLAN.md), Phase 3. Start a fresh seeded [Rust-backed browser server](../SKILL.md#browser-with-rust-backend) with an in-memory store. The script makes a *Members* list with two people and a *Members only* form gated on it through `POST /api/<command>`.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_SCREENCAST=1 node ui/tests/gate.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

1. *Members only* → **Settings** → **Who can submit**: **Accept answers from** is *People on Members (2)*, with its **Not on the list** message.
2. **Test form** with `sofia@example.test` → **Save practice submission**: the form's message shows and Records stays empty.
3. **Lists** → *Members* → **Add people** → **Add sofia@example.test**.
4. **Test form** again with the same answers: accepted at once, `MEM-0001`.
5. Keep the light and dark screenshots and the screencast frames. Follow [cleanup](../SKILL.md#cleanup).

Workflow sign-ups (**Add to mini app**, **Ask with mini app**) go through the same check: `lists::a_gated_form_refuses_non_members_everywhere` in `crates/flow-app/tests/mini_apps/lists.rs` and `lists::tests::a_gated_form_accepts_only_the_lists_members` in `crates/flow-store`.

Recorded in Chrome 159 on macOS with the Rust backend. [Settings](../../../../docs/media/people-p3-01-settings.jpg) · [Refused](../../../../docs/media/people-p3-02-refused.jpg) · [Added](../../../../docs/media/people-p3-03-added.jpg) · [Accepted](../../../../docs/media/people-p3-04-accepted.jpg) · [Dark theme](../../../../docs/media/people-p3-05-dark.jpg) · [Walkthrough](../../../../docs/media/people-p3-walkthrough.mp4)
