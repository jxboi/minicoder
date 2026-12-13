# Lists

[docs/PEOPLE-AND-LISTS-PLAN.md](../../../../docs/PEOPLE-AND-LISTS-PLAN.md), Phase 2. Start a fresh seeded [Rust-backed browser server](../SKILL.md#browser-with-rust-backend) with an in-memory store. The script builds its own form, lists and workflows through `POST /api/<command>`.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_SCREENCAST=1 node ui/tests/lists.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

1. Setup: *Join newsletter* (**Mini app submitted** → **If** confirmed → **Add to list** *Newsletter* by record) and *Goodbye note* (**List changed** on *Newsletter*, `left`) have their triggers on. *Add guest* adds three sign-ups. Expect three *Newsletter* members, each **How: Workflow**.
2. **Lists** → *Newsletter*: type `dee@example.test` in **Add people** and choose **Add dee@example.test**. A new person joins **By hand**.
3. **Remove Ravi Kumar**: *Goodbye note* runs exactly once, its input's `change` is `left`. **History** shows Ravi's *Left · removed by hand* above each *Joined*.
4. *Waitlist* (ordered): **Move … up** on the last member makes them position 2; positions stay 1, 2, 3.
5. *Join newsletter* in the editor: **Add to list** shows **List** *Newsletter* (a picker of list names), **Find the person by** `record` and **Who**.
6. Keep the light and dark screenshots and the screencast frames. Follow [cleanup](../SKILL.md#cleanup).

Sending to members with **Email list members** (once per member, no repeats after a restart, within the sending limits) is covered against the stand-in Outlook by `lists::a_newsletter_list_fills_from_sign_ups_and_mails_each_member_once` in `crates/flow-app/tests/mini_apps/lists.rs`.

Recorded in Chrome 159 on macOS with the Rust backend. [Newsletter](../../../../docs/media/people-p2-01-newsletter.jpg) · [Add](../../../../docs/media/people-p2-02-add.jpg) · [History](../../../../docs/media/people-p2-03-history.jpg) · [Waitlist](../../../../docs/media/people-p2-04-waitlist.jpg) · [Node](../../../../docs/media/people-p2-05-node.jpg) · [Dark theme](../../../../docs/media/people-p2-06-dark.jpg) · [Walkthrough](../../../../docs/media/people-p2-walkthrough.mp4)
