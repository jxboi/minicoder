# Validate a Mini App submission and export records

Use the [Rust-backed browser launch](../SKILL.md#browser-with-rust-backend) in a fresh browser context. A disposable profile from the [Forms recipe](forms.md) also works.

1. Open **Mini apps** in the sidebar. Choose **New mini app**, name it `Workshop RSVP verification`, and choose **Save**. Keep the default **Name** and **Email** fields. Open **Records** and confirm it has zero records.
2. Choose **Try it**. Fill **Name** with `Invalid Visitor` and **Email** with `invalid-email`, then choose **Submit**. Confirm the browser rejects the email and the form stays open. Close **Try it** and confirm **Records** is still empty.
3. Reopen **Try it**, enter `QA Visitor` and `qa-visitor@example.test`, and submit. Confirm **Thanks, your answers were sent**. Close **Try it**, open **Records**, and confirm it has exactly one row with the valid name and email.
4. Choose **Export CSV** from **Records**. Confirm the download has a header and one data row containing `QA Visitor` and `qa-visitor@example.test`. Keep the CSV, a screenshot of **Records**, and an accessibility snapshot with the run evidence.

**Try it** writes to the Mini App's records, so use a fresh app and disposable store for each run. Close the browser context and follow [verification cleanup](../SKILL.md#cleanup).
