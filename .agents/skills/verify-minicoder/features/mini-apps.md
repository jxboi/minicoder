# Validate a Mini App submission and export records

Use the [Rust-backed browser launch](../SKILL.md#browser-with-rust-backend) in a fresh browser context. A disposable profile from the [Forms recipe](forms.md) also works.

1. Open **Mini apps** in the sidebar. Choose **New mini app → Blank**, enter `Workshop RSVP verification`, and choose **Create blank**. In **Fields**, add required **Name** (Short text) and **Email** (Email) fields, then choose **Save**. Open **Records** and confirm it has zero records.
2. Choose **Try it**. Fill **Name** with `Invalid Visitor` and **Email** with `invalid-email`, then choose **Submit**. Confirm the browser rejects the email and the form stays open. Close **Try it** and confirm **Records** is still empty.
3. Reopen **Try it**, enter `QA Visitor` and `qa-visitor@example.test`, and submit. Confirm **Thanks, your answers were sent**. Close **Try it**, open **Records**, and confirm it has exactly one row with the valid name and email.
4. Choose **Export CSV** from **Records**. Confirm the download has a header and one data row containing `QA Visitor` and `qa-visitor@example.test`. Keep the CSV, a screenshot of **Records**, and an accessibility snapshot with the run evidence.

**Try it** writes to the Mini App's records, so use a fresh app and disposable store for each run. Close the browser context and follow [verification cleanup](../SKILL.md#cleanup).

## Verify deletion and date-filtered exports

Run [the browser regression](../../../../ui/tests/mini-app-safety.browser.cjs) against a newly launched disposable backend:

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright node ui/tests/mini-app-safety.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

The script creates synthetic mini apps and imports dated answers. It uses Chrome with the browser time zone set to `America/New_York`. The optional evidence directory must already exist outside the disposable store.

- **Deletion**. Open **Records** in one window and submit a signup in another. The first window should refresh and the delete dialog should report the live count. Submit again while that dialog is open, then select its original **Delete with 1 record** button. Expect an updated **Delete with 2 records** button, a warning that records changed, and focus on **Cancel**. Both records must still exist. Confirm again only for this disposable form and verify it is gone.
- **Dates**. In **Records** and **Overview**, set both **From** and **To** to March 8, 2026, then repeat for November 1, 2026. The two rows from each local day, including its 11:30 pm submission, must be counted. A submission on the following day must stay out of both exports.
- **Overview export**. Delay the response for a new date filter. Expect **Loading…** and a disabled **Export CSV** until the matching response arrives. The download must then report the matching count and the displayed date filter.

Check the exit status and retain the screenshots. Follow [verification cleanup](../SKILL.md#cleanup) once both browser contexts close.


## Verify editing, recovery, and keyboard navigation

Run [the browser regression](../../../../ui/tests/open-issues.browser.cjs) against a fresh in-memory backend with the CLI examples seeded. This run changes the disposable Shout workflow and creates synthetic forms, events, and records. Use a fresh backend for each complete run.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright node ui/tests/open-issues.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

- **Pending saves and selection**. Hold the response to an Event save while editing its Location again. Hold a Mini App save while editing its URL slug again. In each editor confirm the second edit remains unsaved after the earlier response, then save it. Delay one Mini App load and select another while it is pending. Expect the latest selection to stay open and edits to the previous form to be saved before switching.
- **Event drafts and layout**. Cancel a new Event and open a fresh new form. Check that edits to a saved Event are retained. At 960 × 600, edit a long event name and confirm **Discard**, **Close registration**, **Save**, and **Delete** fit within the window.
- **Failed requests and incoming signups**. Return a temporary 503 for the Events list, Mini Apps list, or per-app event counts. Confirm the persistent error and retry against the same data. For per-app counts, an unavailable count must read **Unavailable**. With Events open, submit a second-window signup through **Try it** and check the open seat and record summary updates.
- **Field keys and guest preview**. Rename a required question so it collides with another question's key. Confirm both are marked and Save is rejected. Open **Preview as guest** for a form linked to a closed event. **Check answers** should validate the fields and direct you to **Try it** for availability. **Try it** must refuse the closed event.
- **Keyboard actions**. Tab through a focused workflow row to **Export** and **Delete**. Press Enter to show the delete confirmation and Escape to return focus to the row. In Mini Apps, press Left, Right, Home, and End to select and focus tabs. In the saved Tests panel, use Enter and Space to toggle the expectation details.

Keep the screenshots and results, then follow [verification cleanup](../SKILL.md#cleanup).
