# Waitlists

[docs/PEOPLE-AND-LISTS-PLAN.md](../../../../docs/PEOPLE-AND-LISTS-PLAN.md), Phase 4. Start a fresh seeded [Rust-backed browser server](../SKILL.md#browser-with-rust-backend) with an in-memory store. The script makes a 3-seat *Christmas event* whose **When full, add to** is the ordered *Christmas waitlist*, a linked form, *You're in* (**List changed** on `promoted`, triggers on) and five imported sign-ups through `POST /api/<command>`.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_SCREENCAST=1 node ui/tests/waitlist.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

1. **Events** → *Christmas event*: *3 of 3 seats*, the full banner says new sign-ups join the waitlist, and **Waitlist (2)** lists Ann Lee and Bo Chen at 1 and 2. **Waitlist** settings show **When full, add to** *Christmas waitlist* and **Strict order**.
2. The form's **Test form** with Dee Tan: *Christmas event is full, so you're on the waitlist: number 3 in line.* Overview shows **On the waitlist 3**.
3. **Records**: delete Ravi Kumar (confirmed). Ann Lee becomes `confirmed` at once; on the event, Bo is now 1 and Dee 2. *You're in* runs exactly once, with `change: promoted`, Ann's person and the event.
4. **Promote Bo Chen** with no seat free: *Only 0 seats left; they need 1*.
5. Keep the light and dark screenshots and the screencast frames. Follow [cleanup](../SKILL.md#cleanup).

Store-level checks (`crates/flow-store/src/waitlist.rs`): positions 1 and 2 past a 30-seat quota; promotion on delete, owed once across a restart; two simultaneous deletes promote two people; skipping a party that doesn't fit unless **Strict order**; carry-over from *Day 1* to *Day 2*. The email end to end (one "You're in" with *Day 2*'s date, none on a re-run, even when the process stopped after the delete) is `lists::a_promotion_sends_one_youre_in_email_for_the_new_day` in `crates/flow-app/tests/mini_apps/lists.rs`.

Recorded in Chrome 159 on macOS with the Rust backend. [Waitlist](../../../../docs/media/people-p4-01-waitlist.jpg) · [Settings](../../../../docs/media/people-p4-02-settings.jpg) · [Joined](../../../../docs/media/people-p4-03-joined.jpg) · [Records](../../../../docs/media/people-p4-04-records.jpg) · [Promoted](../../../../docs/media/people-p4-05-promoted.jpg) · [Dark theme](../../../../docs/media/people-p4-06-dark.jpg) · [Walkthrough](../../../../docs/media/people-p4-walkthrough.mp4)
