# People and customer IDs

[docs/PEOPLE-AND-LISTS-PLAN.md](../../../../docs/PEOPLE-AND-LISTS-PLAN.md), Phase 1. Start a fresh seeded [Rust-backed browser server](../SKILL.md#browser-with-rust-backend) with an in-memory store. The script sets up its own event, forms, records and workflow through `POST /api/<command>`.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright MINICODER_SCREENCAST=1 node ui/tests/people.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

1. Setup: three guests are imported into *Christmas registration* (Customer ID on), a workflow's **Add to mini app** adds Ann Lee, and *Newsletter* imports Ann again with her email in capitals. Expect four people, `C-0001` to `C-0004` oldest first, Ann on both forms with one ID, her record's values holding `customer_id`, and 8 seats taken.
2. **People**: the list shows each customer ID; Ann's page lists both records. Searching `ravi` leaves one person.
3. **Forget this person** on Ann: the dialog says *This wipes 2 records and 1 run.* Confirming leaves three people. Her record keeps only `guests` with confirmation `forgotten`, the event still has 8 seats taken, and the run is still `succeeded` with its input `[forgotten]` and no trace of her email.
4. *Christmas registration* → **Settings** → **People** shows **Match people by**, the field pickers and **Customer ID**. The thank-you preview fills `{{customer_id}}` with `C-0042`.
5. **Settings** → **People** says the format is locked and the next ID is `C-0005`.
6. Keep the light and dark screenshots and the screencast frames. Follow [cleanup](../SKILL.md#cleanup).

The store-level guarantee (no table's text still mentions a forgotten person, except their kept customer ID in `people_numbers`) is `people::tests::forgetting_a_person_leaves_no_trace_of_their_answers` in `crates/flow-store`.

Recorded in Chrome 159 on macOS with the Rust backend. [Person](../../../../docs/media/people-p1-01-person.jpg) · [Forget](../../../../docs/media/people-p1-02-forget.jpg) · [Forgotten](../../../../docs/media/people-p1-03-forgotten.jpg) · [Form settings](../../../../docs/media/people-p1-04-form-settings.jpg) · [Settings](../../../../docs/media/people-p1-05-settings.jpg) · [Dark theme](../../../../docs/media/people-p1-06-dark.jpg) · [Walkthrough](../../../../docs/media/people-p1-walkthrough.mp4)
