# Validate a Mini App submission and export records

Use the [Rust-backed browser launch](../SKILL.md#browser-with-rust-backend) in a fresh browser context. A disposable profile from the [Forms recipe](forms.md) also works.

1. **One-off sign-up (#392)**. With no events saved, open **Mini apps → New mini app → Event sign-up**. Expect **When is it, and how many seats?** with Date, Starts and Seats in the dialog, no hand-off to Events, and **Create event and form** enabled. Seats `0` or a past time is refused there and saves nothing. Enter a future date and 12 seats and create: the form opens on **Share**, unpublished and ready for guests. Turn on **Published**, submit the guest link once, and expect **Events** to list the event named after the form with **1 of 12 seats**. With a saved event, the gallery shows the event picker again with **New event** beside it. [The browser regression](../../../../ui/tests/one-off-signup-392.browser.cjs) drives this against a disposable backend and runner.
1. Open **Events** and create a saved event; verify **No sign-up form linked** appears separately from **Registration: Taking sign-ups** and **Create sign-up form** opens **New mini app → Event sign-up** with that event preselected (unpublished). Open the new Mini App's **Settings** tab to verify optional **Organizer contact**, then return to **Events** to verify the linked **Draft** form button opens it cleanly. Open **Mini apps** in the sidebar. Choose **New mini app → Blank**, enter `Workshop RSVP verification`, and choose **Create blank**. In **Fields**, add required **Name** (Short text) and **Email** (Email) fields, then choose **Save**. Open **Records** and confirm it has zero records.
2. Choose **Test form**. Fill **Name** with `Invalid Visitor` and **Email** with `invalid-email`, then choose **Check answers**. Confirm the email error appears and the panel stays open.
3. Enter `QA Visitor` and `qa-visitor@example.test` in the same panel. Use **Check answers** again and confirm Records is empty. With those answers still entered, choose **Save practice submission**. Confirm **Practice submission saved** and **View practice record** appear above **Thanks, your answers were sent**. Click **View practice record** (or close **Test form** and open **Records**) and confirm it shows one row with the valid name, email, confirmation number, and a source of `practice`. Long answers stay clipped to two lines in the row; choose the row's **View** to read the whole submission in the side drawer, and press Escape to close it with focus back on **View**.
4. On **Records**, open **Download CSV** and choose **Individual answers**. Confirm the download has a header and one data row containing `QA Visitor`, `qa-visitor@example.test`, and source `practice`. Keep the CSV, a screenshot of **Records**, and an accessibility snapshot with the run evidence.

**Save practice submission** writes to the Mini App's records, so use a fresh app and disposable store for each run. Close the browser context and follow [verification cleanup](../SKILL.md#cleanup).

## Verify deletion and date-filtered exports

Run [the browser regression](../../../../ui/tests/mini-app-safety.browser.cjs) against a newly launched disposable backend:

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright node ui/tests/mini-app-safety.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

The script creates synthetic mini apps and imports dated answers. It uses Chrome with the browser time zone set to `America/New_York`. The optional evidence directory must already exist outside the disposable store.

- **Deletion**. Open **Records** in one window and submit a signup in another. The first window should refresh and the delete dialog should report the live count. Submit again while that dialog is open, then select its original **Delete with 1 record** button. Expect an updated **Delete with 2 records** button, a warning that records changed, and focus on **Cancel**. Both records must still exist. Confirm again only for this disposable form and verify it is gone.
- **Dates**. In **Records** and **Overview**, set both **From** and **To** to March 8, 2026, then repeat for November 1, 2026. The two rows from each local day, including its 11:30 pm submission, must be counted. A submission on the following day must stay out of both exports.
- **Records → Download CSV (#405)**. With a few records, open **Download CSV** on **Records**. It lists **Individual answers** (one row per submission, following every Records filter) and **Summary counts** (counts per answer, the same file as Overview's **Download summary CSV**, following only the dates). Each item says which records it covers. Type a search and pick a source: **Individual answers** names them, and **Summary counts** says those filters don't apply. Choose both: the answers file has one row per matching record; the counts file is the overview CSV for the dates. An invalid date range disables the button. [The browser regression](../../../../ui/tests/records-csv-menu-405.browser.cjs) drives this.
- **Sign-up form named after its event (#402)**. Open a saved event with no linked form and choose **Create sign-up form**. The gallery's **Name** starts as the event's name and stays editable; **New mini app** from Mini apps still shows the template's name. Renaming the event later leaves the form's name alone. [The browser regression](../../../../ui/tests/event-form-title-402.browser.cjs) drives this.
- **Seats hint (#417)**. With no saved events, open **New mini app → Event sign-up**. **Leave blank for no limit.** sits beside **Seats** (which starts at 50), the box has no placeholder, and the note under the row reads only **Saved under Events as “<name>”.** Blank Seats still saves an event with no limit. [The browser regression](../../../../ui/tests/seats-hint-417.browser.cjs) drives this.
- **Overview export**. Delay the response for a new date filter. Expect **Loading…** and a disabled **Download summary CSV** until the matching response arrives. The download must then report the matching count and the displayed date filter.

Check the exit status and retain the screenshots. Follow [verification cleanup](../SKILL.md#cleanup) once both browser contexts close.


## Verify editing, recovery, and keyboard navigation

Run [the browser regression](../../../../ui/tests/open-issues.browser.cjs) against a fresh in-memory backend with the CLI examples seeded. This run changes the disposable Shout workflow and creates synthetic forms, events, and records. Use a fresh backend for each complete run.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright node ui/tests/open-issues.browser.cjs http://127.0.0.1:15317 /absolute/path/to/evidence
```

- **Pending saves and selection**. Hold the response to an Event save while editing its Location again. Hold a Mini App save while editing its URL slug again. In each editor confirm the second edit remains unsaved after the earlier response, then save it. Delay one Mini App load and select another while it is pending. Expect the latest selection to stay open and edits to the previous form to be saved before switching.
- **Event drafts and layout**. Cancel a new Event and open a fresh new form. Check that edits to a saved Event are retained. At 960 × 600, edit a long event name and confirm **Discard**, **Close registration**, **Save**, and **Delete** fit within the window.
- **Failed requests and incoming signups**. Return a temporary 503 for the Events list, Mini Apps list, or per-app event counts. Confirm the persistent error and retry against the same data. For per-app counts, an unavailable count must read **Unavailable**. With Events open, submit a second-window signup through **Test form** and check the open seat and record summary updates.
- **Field keys and guest preview**. Rename a required question so it collides with another question's key. Confirm both are marked and Save is rejected. Open **Test form** for a form linked to a closed event. **Check answers** still validates the fields. The panel shows the event is closed and disables **Save practice submission**.
- **Keyboard actions**. Tab through a focused workflow row to **Export** and **Delete**. Press Enter to show the delete confirmation and Escape to return focus to the row. In Mini Apps, press Left, Right, Home, and End to select and focus tabs. In the saved Tests panel, use Enter and Space to toggle the expectation details.

Keep the screenshots and results, then follow [verification cleanup](../SKILL.md#cleanup).


## Verify guest links, registration availability, and submission sources

Use the [Rust-backed browser launch](../SKILL.md#browser-with-rust-backend) with a new disposable data directory and `--no-keychain`, so the preview and the published runner share the same fixtures. Keep `MINICODER_LAUNCH_AGENTS=off` and use the same clean environment for both processes. Save a free loopback port in the disposable profile under **Settings → Routines**, then launch the runner in another terminal.

```bash
"$map_cli" --data-dir "$map_dir" --no-keychain serve --published
```

Open the preview and run the browser regression with the preview URL and runner URL. The runner listens on the configured port, shown on startup. The following assumes the preview is on port 15317 and the runner is on 15318. An optional third argument is an existing evidence directory outside the disposable profile.

```bash
PLAYWRIGHT_MODULE=/absolute/path/to/playwright node ui/tests/guest-forms-followups.browser.cjs http://127.0.0.1:15317 http://127.0.0.1:15318
```

- **Share → Preselect event**. Publish a Guest picks form with two similarly named events and verify each link opens with the corresponding event selected.
- **Guest picks availability**. Select one event in Share, close that event from another organizer session, and leave the other event open. After refresh, Share explains that the selection is unavailable and withholds Copy, Open, and QR until you choose an available event or explicitly choose **None: the guest picks**. Close both events. The guest link should explain that no events are available and have no submit form. Share should show that the runner is online and separately explain the lack of events.
- **Share → Test link**. With a loopback **Your own address**, check an open form, a closed event, and an unrelated HTTP 200 response. Each result must report the corresponding condition. Leave Share open with a successful result and close the linked event. The link must stay the same, the earlier result must clear when the closed status appears, and a new test must report unavailable registration. Use the test's temporary loopback placeholder for the unrelated response.
- **Share → Who should open the link? (#396)**. With no public address and LAN sharing off, a new Mini App's **Share** tab has nothing selected under **Who should open the link?**, and shows no link. Choose **People on my Wi-Fi**: the heading says 2 steps are left, step 1 is **Publish the page**, and step 2 is **Let people on your Wi-Fi open it**. Publish: the toast says one step is left, the status says the page isn't open to people on your Wi-Fi yet, and there is still no link to copy. **People elsewhere** shows **Give it an address people elsewhere can reach** until a public address is set, then **Ready for people elsewhere** with the QR code and **Test link**. **Just me** shows the local link with its this-computer-only note. The choice is remembered for the app after a reload. LAN sharing turns on only from the Settings switch. [The browser regression](../../../../ui/tests/share-audience-396.browser.cjs) drives this, and it stops recording before LAN sharing goes on.
- **Duplicate form (#400)**. Open a published form that has a record, an access code and a linked event, and choose **Duplicate form** in its header. The dialog proposes `<name> (copy)` and lists what is copied (questions and guest wording) and what isn't (submissions, the link, publishing, the access code, workflows that run on sign-ups). It asks whether to keep taking sign-ups for the linked event. Untick it and duplicate: the copy opens unpublished with 0 records, its own slug, the same questions and wording, no access code, and Share's **Not ready for guests**. The original is unchanged and **New mini app → Yours** gets no template. [The browser regression](../../../../ui/tests/duplicate-form-400.browser.cjs) drives this.
- **Share → Local network setting**. In a published Mini App's **Share** tab, choose **People on my Wi-Fi** while LAN sharing is off. Confirm the explanation describes what enabling it exposes over unencrypted HTTP and places **Open Local network setting** beside the explanation. Choose **Open Local network setting**; confirm **Settings → Routines** opens directly with focus on the still-off **Local network** switch and its exposure warning. Close Settings to return to the same Mini App, **Share** tab, and **People on my Wi-Fi** selection with focus returned to **Open Local network setting**.
- **Try it → Records → Download CSV → Individual answers**. Submit one practice record and one published guest record. The rows and CSV should show `practice` and `page` respectively. Choose **Practice**, then **Exclude practice** in **Source**. Switch to **Fields** and back to **Records** to verify the search and **Source** filters remain intact for that Mini App without carrying into another Mini App. Check that Records shows the matching submissions and the filtered CSV contains only the guest record. **Clear** restores both rows.
- **Published URL**. In the Mini App's Settings, edit its URL slug. Verify the warning and cancel the first save. The old guest link must still open. Confirm the second save, then check that the new link opens and the old one returns 404.
- **New from template**. In the fresh profile, **New from template** supports search, task filters (**Forms**, **Email**, **Webhooks**, **GitHub**, **Notion**, **AI**), and **No setup needed** while keeping setup badges. Templates that need no follow-up (such as **Workshop sign-up**) skip **Import summary** and land directly on runnable **Preview** (without auto-running or publishing) with a **Created from template** message; the **Editor** tab is the one way to edit it. Templates with companion workflows (such as **Greet**) or setup requirements keep **Import summary**: the Gmail reply template should show the AI provider requirement and explain **Also read message text**, and its Connections shortcut opens **Connect Gmail** with permission unchecked; **Register patron** should explain how to create and link Gala Night and Gala RSVP, then open **Connect Outlook** with **Also send mail** unchecked. New copies require approval for each email. Stop at the sign-in controls, using no accounts or provider keys.

Stop both services during [verification cleanup](../SKILL.md#cleanup).


## Verify Find records and Ask with mini app

Use the [Rust-backed browser launch](../SKILL.md#browser-with-rust-backend) with `--memory` and `--seed docs/examples/cli`, so *Register patron* and *RSVP from email* are there. Load *Gala Night* and *Gala RSVP* from `docs/examples/cli/mini-apps/gala-rsvp.json` through `POST /api/event_save` and `POST /api/mini_app_save` (the event's id in `settings.event.eventIds`). With no Outlook or model in this profile, pin *Register patron*'s two **Email the patron** nodes and *RSVP from email*'s **Read Outlook folder** and **AI extract** (one sample email under `example.test` that names no contact number), save both through `workflow_save`, and turn on *Register patron*'s triggers with `triggers_enable`.

1. Open *Register patron* and select **Find RSVPs from this email**. The inspector shows **Gala RSVP**, one filter (**Email** equals `{{ nodes.submitted.output.email }}`), **Sort** and **Limit** 20. Select *RSVP from email*'s **Ask with Gala RSVP**: **Ask with mini app** is Gala RSVP, **Save the answer as a record** is on, and the field list is replaced by "Asks with “Gala RSVP”'s form".
2. Submit the same RSVP twice through **Mini apps → Gala RSVP → Test form**, the second with the email in other capitals. *Register patron*'s second run shows **Already registered** ("… is already registered: 2 RSVPs from this email") and never reaches the email nodes; the first doesn't.
3. Run *RSVP from email*. The run pauses, and **Inbox** lists **Ask with Gala RSVP** with Patron name, Email, Event and Guests filled in from the email and Contact number empty. **Send answers** with an empty contact number is fine (it's optional), a bad email is refused with the page's message. Answer it: the run finishes, **Records** gains the record with source `workflow`, and *Register patron* runs for it.

Tests: `cargo test -p flow-store find_`, `cargo test -p flow-trigger --test hub ask_with_a_mini_app`, `cargo test -p flow-app --test mini_apps_nodes phase_4`.
