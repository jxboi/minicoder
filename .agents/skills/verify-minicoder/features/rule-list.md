# Rule lists

[docs/PEOPLE-AND-LISTS-PLAN.md](../../../../docs/PEOPLE-AND-LISTS-PLAN.md), Phase 6. Start a fresh seeded [Rust-backed browser server](../SKILL.md#browser-with-rust-backend) with an in-memory store. The script makes a *Members* list, an *Annual signup* form (with a *Member?* choice) holding Ann (Yes) and Bo (No), and a *Members only* form gated on *Members*, through `POST /api/<command>`.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_SCREENCAST=1 node ui/tests/rule-list.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

1. **Lists** → *Members* → **Members come from: A rule** → *Annual signup*, *Member?* is *Yes* → **Save rule**. Ann joins (**How: Rule**); **Add people** is gone.
2. *Members only* → **Test form** as Bo: refused with the form's message.
3. *Annual signup* → **Test form** as Bo with *Member? Yes*; then *Members only* as Bo: accepted at once.
4. *Annual signup* as Ann with *Member? No*: she leaves *Members*. **History** shows one *Left · no longer eligible*.
5. Keep the light and dark screenshots and the screencast frames. Follow [cleanup](../SKILL.md#cleanup).

Store-level checks: `lists::tests::a_rule_list_follows_the_forms_answers` and `deleting_the_matching_record_takes_them_off` in `crates/flow-store`; Chat's rule list on a new form is `chat::tests::chat_makes_a_rule_list_on_a_new_form`. The browser simulator doesn't run rules.

Recorded in Chrome 159 on macOS with the Rust backend. [Rule](../../../../docs/media/people-p6-01-rule.jpg) · [Refused](../../../../docs/media/people-p6-02-refused.jpg) · [Accepted](../../../../docs/media/people-p6-03-accepted.jpg) · [History](../../../../docs/media/people-p6-04-history.jpg) · [Dark theme](../../../../docs/media/people-p6-05-dark.jpg) · [Walkthrough](../../../../docs/media/people-p6-walkthrough.mp4)
