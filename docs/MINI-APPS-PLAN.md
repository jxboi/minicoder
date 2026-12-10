# Mini apps: build a form, keep its records, use it in workflows

An events team takes RSVPs in MiniCoder. The organiser opens **Mini apps**, picks the **RSVP** template, and drags a **Dietary needs** field under **Event date**. They save it as *Gala RSVP*. Guests sign up at `/apps/gala-rsvp`. Some guests email the RSVP inbox instead. A routine reads that Outlook folder, extracts the details with AI and adds them through **Add to mini app**, so they go through the same checks as the page. Both kinds of sign-up land as rows in one **Records** table. Each new record starts the *Register patron* workflow, which looks for an earlier RSVP from the same email, sends a confirmation, and asks the organiser about anything that's missing.

A mini app is a named, saved form that lives outside any workflow. It has fields, a page and its own records. Workflows use it through four nodes. This plan builds on pieces MiniCoder already has:

- the Form trigger's field format and its two checks that must agree: `validate` in `crates/flow-nodes/src/nodes/form.rs` and `fieldError` / `checkAnswer` in `ui/src/lib/form-fields.ts`, both tested against `crates/flow-nodes/tests/fixtures/form-cases.json`
- the field editor `ui/src/inspector/FormFieldsEditor.tsx` (add, edit, move up/down, duplicate, preview)
- the served form page, prefill, honeypot, `accessCode` and `maxPerMinute` (`crates/flow-trigger/src/form.rs`), and the **Respond: with the result** mode ([FORMS-PLAN.md](FORMS-PLAN.md) Phases 1–4)
- **Wait for answers** (`logic.ask`, `WaitKind::Form`, the signed `/answer/<run>/<key>` link)
- the published-routine runner, its webhook queue and `ALLOWED_KINDS` (`crates/flow-app/src/routines.rs`, [PUBLISHED-ROUTINES-PLAN.md](PUBLISHED-ROUTINES-PLAN.md))
- the store's numbered migrations (`MIGRATIONS` in `crates/flow-store/src/lib.rs`)
- the templates gallery from bundles ([PHASE-7-BUNDLES.md](PHASE-7-BUNDLES.md))

**Where it stands.** Phase 1 is built: the store tables and their migration (`crates/flow-store/src/mini_apps.rs`), the commands on the desktop app and `flow-server` (`crates/flow-app/src/mini_apps.rs`, plus `mini_app_submit` for **Try it** and `mini_app_records_csv_file` for the desktop save dialog), the browser simulator (`ui/src/lib/simulate-mini-apps.ts`) and the **Mini apps** page (`ui/src/components/MiniApps.tsx`). Phase 1b is built: events and the seats records take (`crates/flow-store/src/events.rs`, counted in `add_record`'s `IMMEDIATE` transaction), times in an event's time zone and the `event_*` commands (`crates/flow-app/src/events.rs`), the **Events** section (`ui/src/components/Events.tsx`), a mini app's **Event** setting with the Event field added from Settings, `minicoder.dev.events` in the simulator (`ui/src/lib/simulate-events.ts`), and a Status column in Records and the CSV. Phase 1c is built: `Store::record_summary` counts totals, records per day by source, answers per Choice, Multiple choice, Checkbox and Date field, groups and seats in SQL (`crates/flow-store/src/summary.rs`), `mini_app_summary`, `mini_app_import` (records that arrived earlier, source `import`) and `event_apps` wrap it with labels and days in the organiser's time zone (`crates/flow-app/src/overview.rs`), the **Overview** tab is a mini app's first tab (`ui/src/components/MiniAppOverview.tsx`, with the simulator's count in `ui/src/lib/overview.ts`), a mini app's Settings pick its **Count** field, an event's page in **Events** lists its records per mini app, and **Mini app summary** (`data.mini_app_summary`) gives the numbers to a workflow. Phase 3 is built: **Mini app submitted** (`trigger.mini_app`), **Add to mini app** (`output.mini_app_add`) and **Event availability** (`data.event_availability`) in `crates/flow-nodes/src/nodes/mini_app.rs`, reaching the store through `MiniAppData` (`crates/flow-nodes/src/mini_apps.rs`, implemented by `crates/flow-app/src/mini_apps.rs`); the runs each record owes, written in its insert transaction (`mini_app_starts`) and started on the editor's trigger hub, with the loop guard; Add to mini app's inputs grown from its fields (`inputs_from` on node descriptors); field bindings checked when triggers are turned on; deletion refused while a workflow uses the app; the Inspector's mini app and event pickers (`ui/src/inspector/MiniAppPickers.tsx`); and the RSVP example in `docs/examples/cli` (`mini-apps/gala-rsvp.json`, `register-patron.json`, `rsvp-from-email.json`), tested end to end in `crates/flow-app/tests/mini_apps_nodes.rs`. Phase 2 is built: the Fields tab is a three-column builder (`ui/src/components/MiniAppBuilder.tsx`, its edits and undo history in `ui/src/lib/builder.ts`) with the field types, **Event** among them, on the left, drag or click to add, drag, Alt+Up / Alt+Down or the field's menu to move, Delete, Backspace and ⌘D, ⌘Z / ⇧⌘Z, **Preview as guest**, and **Draft with copilot** (a `trigger.form` draft whose fields are offered as a suggestion); the **Phone** type in both checks, the served page (`type="tel"`) and `form-cases.json`; **New mini app** opens a gallery (`ui/src/components/MiniAppGallery.tsx`) of **Blank**, the built-in templates (`ui/src/lib/mini-app-templates.ts` and `crates/flow-app/src/mini_app_templates.json`, checked to match by `ui/tests/mini-app-templates.test.mjs`) and the user's own under **Yours** (`mini_app_templates` table in `crates/flow-store/src/mini_app_templates.rs`, `mini_app_template_*` commands on the desktop app and `flow-server`, `minicoder.dev.miniAppTemplates` in the simulator), asking which events to link; and **Save as template** in the builder. A field's limits are the fixed ones its type has (shown as **Accepts**), since the field format has no per-field limits yet. Phase 3b is built: **Email the patron** (`output.mini_app_email` in `crates/flow-nodes/src/nodes/mini_app.rs`) with a confirmed and a full template chosen by the record's `status`, filled with the record's fields, `{{confirmation}}` and `{{event.*}}`, its body simple Markdown with every value escaped (`markdown_html` in `crates/flow-nodes/src/nodes/outlook/send.rs`); **Send automatically** by default, or **Approve each email in the Inbox**, where a mini app email can be edited (`email_edit`, a new approval) or skipped; sending only to the record's own Email field (To is checked when triggers go on) through the Phase 5 outbox with **Also send mail**, keyed by app, record, workflow and node so a re-run, a retry or a restart never sends twice, and a crash after Outlook accepts leaves it `uncertain`; and the limits (30 a minute and 500 a day per connection, 3 a day to one address), over which mail waits in the outbox (`Outbox::queue_for_record` and `Limits` in `crates/flow-app/src/outbox.rs`). *Register patron* ends each branch of its **If** with one, tested against the stand-in in `crates/flow-app/tests/mini_apps_confirm.rs`. Not done yet: the email state in Records and Overview and **Resend email**, and setting the limits in Settings. Phase 5 is built: the runner serves `/apps/<slug>` (`handle_app` in `crates/flow-trigger/src/admission.rs`) from the app's current revision with the form page's honeypot, access code and per-minute limit, a **Guest picks** Event field as a choice of the open events, and a 503 "isn't taking answers" page while **Published** is off; the switch is kept outside revisions (`mini_apps.published`, `set_mini_app_published`); a page record writes its starts in the record's transaction, marked `routine` when a published routine's active revision listens, and the runner admits them keyed by record (`Runner::admit_starts`), so a retry or restart never runs twice and a paused routine's runs wait; **Respond: with the result** waits for the run when exactly one published routine listens, and the Share tab says why not otherwise; `trigger.mini_app`, `output.mini_app_add` and `output.mini_app_email` are in `ALLOWED_KINDS` (Email the patron among the recorded kinds, so saved tests don't send), and the runner runs while any mini app is published. **Local network** and **Your own public address** are in Settings → Routines; the network listener serves `/apps/*` only (`AdmissionServer::listen_network`). The **Share** tab (`ui/src/components/MiniAppShare.tsx`) picks the address, shows the QR code made in the page at level M with `uqr` (`ui/src/lib/qr.ts`), **Copy link**, **Download PNG** at 1024 px, **Test link** for the public address, a per-event code for **Guest picks** (`?event=gala-night`, never the access code) and a warning when the network address changed. Tests: `crates/flow-app/tests/routines_mini_apps.rs` and `ui/tests/mini-app-qr.test.mjs` (a `jsqr` round trip). Scanning with a real phone wasn't verified in this environment. Phase 4 is built: **Find records** (`data.mini_app_find` in `crates/flow-nodes/src/nodes/mini_app.rs`) filters by field equals (text ignoring case and surrounding spaces, numbers as numbers, a Multiple choice by any of its choices), contains and is empty, created after and before (a date, a date and time, or milliseconds), each value a template, sorted by created time with a limit (default 20, at most 500), and outputs `records` and `count` (every match, past the limit). The store answers it with `Store::find_records` (`crates/flow-store/src/mini_apps.rs`): the `(app_id, created_at)` index plus a `json_each` filter per field. `data.mini_app_find` is in `ALLOWED_KINDS`. **Ask with mini app** is `logic.ask` with a `miniApp` setting (and a `values` input): it asks the app's current revision as its page does (a **Guest picks** Event field as a choice of the open events, an event named in `values` matched by name), prefilled with each value of `values` that passes its field's check, through the same signed answer link, Inbox row and Waits card, which name the app. The wait keeps the app, revision and prefill (`Wait.mini_app`), so a run restored after a restart asks, and checks the answer against, the revision it asked. With **Save the answer as a record** the answer is added at that revision with source `workflow` (`MiniAppData::add_at`), which starts the app's **Mini app submitted** workflows; `answers` then carries `record` and `status`. Turning triggers on checks Find records' filter fields and Ask's app. *Register patron* now looks for earlier RSVPs from the same email (Find records → **If** `count > 1` → **Display** "Already registered", which sends no email), matching the trigger's email with `{{ nodes.submitted.output.email }}`; *RSVP from email* sends an email with no contact number to Ask with mini app. Tests: `find_filters_by_equals_contains_empty_and_time_with_a_limit` in the store, `ask_with_a_mini_app_keeps_its_revision_across_a_restart` in `crates/flow-trigger/tests/hub.rs` beside `wait_for_answers_links_take_typed_answers_across_a_restart`, and the release check in `crates/flow-app/tests/mini_apps_nodes.rs` (`phase_4_finds_repeat_rsvps_and_asks_for_missing_answers`). The browser simulator doesn't run either node; captures use `pnpm dev:ui -- --memory`.

## Words

- **Mini app**: a saved form with an id, a name, a URL slug, fields, settings and records. It is not a workflow.
- **Revision**: an immutable snapshot of a mini app's fields and settings. Saving a changed mini app makes a new revision. Every record and every node that uses the app names the revision it used.
- **Record**: one accepted submission. It stores its values, the revision it was checked against, where it came from (`page`, `workflow`, `import`), and when it arrived.
- **Event**: something people sign up for, made in the **Events** section: a name, a start and end time, a quota of seats, and when registration opens and closes. Mini apps link to events. An event doesn't belong to one mini app, so a web form and an email intake can fill the same seats.
- **Status**: whether a record that names an event got a seat. `confirmed` took a seat. `full` arrived when there were none left, or after registration closed, and is kept so the workflow can tell the patron.

## Phase order

| Phase | Deliverable | Depends on |
| --- | --- | --- |
| 1 | Mini apps and records in the store, Records tab | — |
| 1b | Events: name, dates, quota; seats taken when a record is added | 1 |
| 1c | Overview: counts, totals and seats left | 1b |
| 2 | Drag-and-drop builder and templates | 1 |
| 3 | **Mini app submitted** trigger and **Add to mini app** | 1 |
| 3b | Emails to the patron through Outlook: confirmed, or event full | 3, and the Outlook send operation from [EMAIL-CONNECTOR-PLAN.md](EMAIL-CONNECTOR-PLAN.md) Phase 5 |
| 4 | **Find records** and **Ask with mini app** | 3 |
| 5 | Published pages at `/apps/<slug>` | 3 |
| 6 | Field changes that don't break workflows | 3 |

Phases 1, 1b, 1c and 3 together are the first useful release, and 3b completes the RSVP example by emailing the patron: a mini app made in a simple editor and linked to an event, records from both a page in Preview and a workflow, quotas that can't be overbooked, an Overview that says how many have signed up, and the RSVP example working end to end. Phase 2 can ship alongside 3 or after it. Phase 5 makes the page reachable with the editor closed.

## Phase 1. Mini apps and records

Add the tables with one migration:

- `mini_apps`: id, name, slug (unique, the same rules as a Form trigger's path), current revision, created and updated times.
- `mini_app_revisions`: app id, revision number, `fields` (the Form trigger's JSON, unchanged), `settings` (submit label, thank-you message, `respond`, `accessCode`, `maxPerMinute`).
- `mini_app_records`: id, app id, revision, `values` (JSON keyed by field key, typed the way `typedValue` types them), `source`, `source_run` (nullable), `confirmation`, `event_id` and `status` (both null when the app links no event, Phase 1b), `created_at`. Index on `(app_id, created_at)`, and unique on `(app_id, confirmation)`.

**Confirmation numbers.** Every record gets one when it's added, from any source. A mini app's Settings set the format: a prefix (default from the name, such as `GALA`) and either **In order** (`GALA-0042`, the next number for that app, in the same transaction as the insert, so two records never share one and numbers have no gaps unless a record is deleted) or **Random** (`GALA-7K3QX`, five characters without look-alikes such as 0/O and 1/I, retried on a clash). Random is the default for published pages, so a guest can't guess how many others signed up or someone else's number. A number is never reused, even after its record is deleted. It shows in Records and Overview, the CSV and **Find records**, and as `{{confirmation}}` on the page's thank-you message.

`Store` gets `create_mini_app`, `save_mini_app` (writes a revision only when fields or settings changed), `mini_app`, `mini_apps`, `delete_mini_app`, and `add_record`, `records` (keyset-paged, newest first, filtered by date range) and `delete_record`. `add_record` checks the values with the Rust `validate` against the stated revision before it writes. Nothing else writes records.

`flow-app` exposes these as commands (`mini_app_list`, `mini_app_get`, `mini_app_save`, `mini_app_delete`, `mini_app_records`, `mini_app_records_csv`, `mini_app_record_delete`), on both the desktop app and `flow-server`, so `POST /api/<command>` works from `pnpm dev:ui`. The browser simulator (`ui/src/lib/ipc.ts`, `simulate*.ts`) stores them under `localStorage` key `minicoder.dev.miniApps`.

The UI adds **Mini apps** to the sidebar: a list, **New mini app**, and a page with **Fields** (the existing `FormFieldsEditor` for now), **Settings** and **Records**. Records shows the confirmation number, one column per field of the current revision, then `source` and time. A search box finds a record by confirmation number or any text answer. Fields that a record's revision didn't have show as empty. **Export CSV** uses field labels as headers and quotes commas, quotes and line breaks. **Try it** opens the form in a panel, using the same rendering as Preview, and a valid submission adds a record with source `page`.

Deleting a mini app asks first, states how many records go with it, and is refused while a workflow uses it (Phase 3 added that check).

**Release check.** Create *Gala RSVP* with name, email and phone (text). Phase 1b links it to an event. Submit three entries through **Try it**, one with a bad email, which is refused with the same message the Form trigger gives. The two good ones show as two rows. Rename **Phone** to **Contact number**, submit again, and see three rows with the old ones keeping their values. The CSV opens in a spreadsheet app with a comma and a line break inside one answer intact. Restart the app and the records are still there. Tests: store tests for paging, the date filter and revision checks. `crates/flow-app/tests/mini_apps.rs` for the commands. `ui/tests` for the CSV quoting.

## Phase 1b. Events and quotas

An organiser creates *Gala Night* once, with its dates and 150 seats, and links it to the RSVP form. Every RSVP, from the page or an email, takes a seat until there are none left. Each one after that is kept with status `full`, so the workflow can tell the patron the event is full.

**The Events section.** **Events** in the sidebar lists events as upcoming, running and past, each with seats taken out of its quota. **New event** asks for:

- **Name** and an optional description and location.
- **Starts** and **Ends**, date and time, in a time zone (default the computer's). Ends must be after Starts. An all-day event is allowed.
- **Quota**: the number of seats, or **No limit**.
- **Counts seats by**: one per record (default), or the value of a number field in the linked form, such as **Guests**, so an RSVP for 3 takes 3 seats.
- **Registration opens** (default now) and **closes** (default when the event starts).
- **Status**: Open, or Closed by hand. A closed event takes no more seats whatever its dates.

Store: an `events` table (id, name, description, location, starts, ends, time zone, quota, seats-by, opens, closes, closed, created and updated times) and a `seats_taken` count on each event, kept in the same transaction as each record insert or delete. Commands `event_list`, `event_get`, `event_save`, `event_delete` on the desktop app and `flow-server`, and `minicoder.dev.events` in the browser simulator. An event with records can't be deleted, only closed. Lowering the quota below seats taken is allowed, and the event then shows as over quota and takes no more.

**Linking a form to events.** A mini app's Settings have **Event**:

- **One event**: every record is for that event. The page shows its name and dates above the fields.
- **Guest picks**: the builder gets an **Event** field (Phase 2 adds it to the field list, and until then it's added from Settings). The guest picks from the events the organiser ticked, and only those still open for registration are listed, each with its date and "N seats left" when the quota is low. An event that fills up stays listed as "Full" so the guest sees why.
- **None** (default): a plain form, with no seats or status.

In a record, the event is stored as `event_id`, and in templates it's `{{event.name}}`, `{{event.starts}}`, `{{event.ends}}`, `{{event.location}}` and `{{event.seats_left}}`, formatted in the event's time zone. **AI extract** and **Add to mini app** match an event by id, or by exact name (ignoring case) among the ticked events. An unknown or ambiguous name is a field error ("No open event called *Gala*"), not a guess.

**Taking a seat.** When a record names an event, `add_record` checks, in one transaction with the insert:

1. Registration is open and the event isn't closed. Otherwise the record is saved with status `full` and the reason `closed`.
2. Seats taken plus this record's seats fit the quota. If they do, the seat count goes up and the status is `confirmed`. If not, the status is `full` with reason `no_seats`, and no seat is taken.

SQLite serializes writes, so two records at once can't both take the last seat. Both the page and **Add to mini app** go through this one function. Deleting a `confirmed` record gives its seats back. It doesn't confirm a `full` record by itself; see Out of scope.

What the page shows is set per mini app: **Full: tell the guest on the page** (default) shows "Sorry, *Gala Night* is full" after submitting, and the record is still saved so the email goes out; **Full: refuse before submitting** shows that message in place of the form, and saves nothing. Either way the thank-you message can use `{{status}}`.

**Release check.** Create *Gala Night* with a quota of 3 counted by Guests, and *Workshop* with no limit. Link *Gala RSVP* with **Guest picks** and both ticked. RSVPs for 2 guests and then 1 fill the Gala, and the next one is saved as `full`. Its page says the event is full, and the Event field now shows "Full". Send two 1-guest RSVPs at the same moment for the last seat after deleting one, and see one `confirmed` and one `full`. Close the Workshop by hand and see the next RSVP saved as `full` with reason `closed`. Set the Gala's registration to close an hour ago and see it no longer offered. An email naming "gala night" matches the event, and one naming "Gala" when two events start with it is refused. Tests: seat counting, the race and the reasons in `crates/flow-store`, the matching rules and commands in `crates/flow-app/tests/events.rs`, and time zones around a daylight-saving change.

## Phase 1c. Overview

The organiser's first question is "how many have RSVP'd?". Add an **Overview** tab and make it the tab a mini app opens on. It reads the same records as the Records tab and only reads them.

- **Totals at the top.** Records in all, new today, new in the last 7 days, and the time of the latest one. With a **Count** field set, also its sum, for example "48 RSVPs, 112 guests".
- **Over time.** A bar chart of records per day for the last 30 days (per week past 90 days), split by source (`page`, `workflow`, `import`) so the organiser sees how many came by email. Hovering over a bar shows the day and its counts.
- **Breakdowns.** For each Choice, Multiple choice, Checkbox and Date field, the counts per value, highest first. A **Group by** picker (default: the first Choice or Date field) switches the totals and the chart to one value, so "Gala, 12 Jan" and "Workshop, 19 Jan" each get their own numbers. Multiple choice counts each ticked option, and the tab says so. Empty answers count as "No answer".
- **Events and seats.** When the app links events, Group by defaults to the event, and each event shows "112 of 150 seats" with a bar, seats left, and how many RSVPs arrived when it was full or closed. Those are the people the workflow told the event was full. An event's own page in **Events** shows the same numbers across every mini app linked to it.
- **Latest records.** The 10 newest, each opening its row in Records and, for source `workflow`, the run that added it.
- **Filters.** The same date range as Records, applied to everything on the tab. **Export CSV** on Overview exports the breakdown table with the filters applied.

The numbers come from SQL aggregates in the store (`Store::record_summary(app, range, group_by)`), not from loading every record into the UI, and are exposed as `mini_app_summary` on both the desktop app and `flow-server`. The tab refreshes when it opens, every 15 s while visible (4 s for a minute after a submission it caused), and on focus, the way Inbox does, so records added by the separate runner show up. Charts follow the app's light and dark themes.

**Mini app summary** (`data.mini_app_summary`) gives the same numbers to a workflow, for example a daily "34 new RSVPs, 112 of 150 seats" message. With an event picked, it reports that event across every linked mini app.

**Release check.** Load 60 sample records over 45 days for two events, 10 of them from a workflow, with a Guests field, linked to two events with a quota of 150 each. Overview shows the right totals, today and 7-day counts, guests summed per event, and the split by source in the chart. Grouping by event changes every number. Fill one event and see it show 150 of 150, with the RSVPs that came after counted as full. Filter to last week and check the numbers match a manual count of the CSV. Capture Overview in light and dark themes. Tests: `record_summary` against hand-counted fixtures (including Multiple choice and empty answers), and the per-day bucketing across a time-zone change.

## Phase 2. The builder

Replace the Fields tab with a three-column builder. It's a single-column form with drag-to-reorder, not a free layout canvas. Free layout is still out of scope, as [FORMS-PLAN.md](FORMS-PLAN.md) says.

- **Left: field types.** Short text, Long text, Email, Phone, Number, Date, Checkbox, Choice, Multiple choice, Rating, Web address, Hidden, and **Event** (Phase 1b). Drag one onto the form, or click it to add it at the end. Phone is new: a text field with a phone-number pattern. Add it to both checks and to `form-cases.json`.
- **Middle: the form.** Fields render as they will on the page. Drag a field to move it. A drop indicator shows where it lands. **Delete**, **Backspace** and **Cmd+D** act on the selected field. The keyboard alternative to dragging is **Alt+Up / Alt+Down**, and the up/down buttons stay in the field's menu. Use the HTML5 drag events `Palette.tsx` already uses, not a new library.
- **Right: the selected field.** Label, key (follows the label until edited, as today), required, placeholder, help text, choices, and limits for its type. **Preview as guest** toggles the middle column to the exact page a guest sees.
- **Undo / Redo** for the builder (Cmd+Z, Shift+Cmd+Z), kept while the page is open.

Templates:

- Built-in: **RSVP** (patron name, email, contact number, Event, guests; the template asks which events to link), **Contact**, **Event sign-up**, **Bug report**, **Feedback**. They live as JSON in `ui/src/lib/mini-app-templates.ts` and in `crates/flow-app` for the CLI. A test checks both lists match.
- **New mini app** opens a gallery: **Blank** plus the templates, with a preview of each.
- **Save as template** stores the current fields and settings as a user template (`mini_app_templates` table, same migration chain). User templates show in the gallery under **Yours**, and can be renamed or deleted.
- The copilot can draft fields: "an RSVP form with dietary needs" returns a field list the builder shows as a suggestion to accept. This reuses the copilot's existing `trigger.form` description.

**Release check.** Start from **RSVP**, drag **Dietary needs** (Multiple choice) between **Event date** and **Guests**, move it with Alt+Up, undo both moves, redo one. Save, reopen and see the same order. Save it as a template and create a second app from it. Do the whole thing with the keyboard only. Capture the builder in light and dark themes. Tests: the reorder and undo logic in `ui/tests`, and the phone cases in `form-cases.json`.

## Phase 3. Use it in a workflow

Two nodes, each with a **Mini app** picker (by id; the Inspector shows the name):

- **Mini app submitted** (`trigger.mini_app`). Starts a run for each new record of that app, from any source. Outputs: one port per field of the bound revision, plus `record` (the whole record), `confirmation`, `source`, `status` (`confirmed` or `full`, empty when no event is linked), `reason` (`no_seats` or `closed`) and `event` (name, starts, ends, location, quota, seats left). Several workflows can listen to one mini app, and each gets the record once.
- **Add to mini app** (`output.mini_app_add`). Inputs: one per field, plus `values` (an object, for the output of **AI extract**). It checks the values against the app's current revision and adds a record with source `workflow` and the run id. Outputs `record` and `status` on success. An event with no seats left isn't a failure: the record is saved as `full` and starts **Mini app submitted** like any other. On a failed check it either fails the step with the field messages (default) or, with **On invalid: continue**, outputs `errors` so the workflow can branch to **Ask with mini app** (Phase 4).

A third node reads an event without changing it:

- **Event availability** (`data.event_availability`). Input: an event (picked, or an id or name from an earlier step). Outputs `open`, `quota`, `seats_taken`, `seats_left` and `full`. It's for messages and branching before a record exists, such as replying "only 4 seats left". It can't reserve a seat. The answer may be out of date a moment later, so whether a patron got a seat is always the record's `status`.

Starting runs from records goes through the existing admission queue, the same as a webhook: the record and the queued run are written in one transaction, so a crash can't keep one without the other. A record added by a run of workflow A that listens to the same app doesn't start A again (loop guard: the record's `source_run` belongs to A). A different workflow still gets it.

Field references (`{{trigger.email}}`) are checked when saving the workflow against the bound revision, like other port references.

Add both kinds to `ALLOWED_KINDS` only in Phase 5. Until then they work in Preview and in workflows run while the app is open.

**Release check.** The RSVP example, committed to `docs/examples/cli`:
1. *Gala RSVP*, the Phase 1 app.
2. *Register patron*: **Mini app submitted** → **If** `status` is `confirmed` → **Display** "Registered {{patron_name}} for {{event.name}} on {{event.starts}}, confirmation {{confirmation}}"; otherwise → **Display** "{{event.name}} is full, {{patron_name}} not registered". Phase 3b replaces both Displays with emails.
3. *RSVP from email*: **Read Outlook folder** (catch up on, against the local Graph stand-in `MINICODER_GRAPH_API`) → **Loop** → **AI extract** (fields from the app) → **Add to mini app**.

One **Try it** submission and two stand-in emails make three records with sources `page`, `workflow`, `workflow`, and three *Register patron* runs in History. With a quota of 2, the third makes a `full` record and takes the second branch. An email naming no event fails its step with "Event is required" and adds no record. Tests: `crates/flow-app/tests/mini_apps_nodes.rs` for exactly-once starts, the loop guard and the shared validation. The AI step uses the AI simulator in tests and in `pnpm dev:ui:sim` captures.

## Phase 3b. Email the patron: confirmed, or full

After *Register patron* runs, the patron gets one of two emails: "You're registered for Gala Night on 12 Jan. Your confirmation number is GALA-7K3QX.", or "Sorry, Gala Night is full, so we couldn't register you." Both come from the same node with different templates, chosen by the record's `status`. Nothing sends email today. The Outlook connection reads mail, and [EMAIL-CONNECTOR-PLAN.md](EMAIL-CONNECTOR-PLAN.md) Phase 5 plans sending only as a reply the user approves one by one. A confirmation is different: it goes to a new recipient, automatically, many times a day. So this phase builds on the same send operation and adds a narrower, automatic mode.

**The Outlook send operation** (shared with the email plan's Phase 5, built once):

- **Connect Outlook** and **Reconnect** get an **Also send mail** box, off by default. On, the sign-in also asks for `Mail.Send`, and the card says MiniCoder can then send as this account. Settings shows which connections may send. HTTP nodes, templates, MCP servers and plugins still can't use the token.
- An **outbox** table: one row per email, with the connection, recipients, subject, body, the key that makes it unique, its state (`queued`, `sending`, `accepted`, `failed`, `uncertain`) and Graph's response. The row is written before the request and updated after it. Graph `sendMail` accepting a message means Outlook took it, not that it arrived, and the UI says "Sent" only in that sense.
- A crash between the request and its answer leaves the row `uncertain`. It's never sent again by itself. The Inbox shows it with **Check Sent Items** and **Send again**.
- Graph throttling (429) is retried after the delay it asks for, up to an hour, then the row fails and the Inbox shows it.

**The Email the patron node** (`output.mini_app_email`):

- Settings: the mini app, the Outlook connection, the **To** field (an Email field of the app, default the first one), a subject and a body. Subject and body are templates that can use the record's fields and `{{confirmation}}`. The body is plain text or simple Markdown, turned into HTML with every value escaped.
- Input: `record`, from **Mini app submitted** or **Add to mini app**. Output: `sent` (the outbox row) or, with **On failure: continue**, `error`.
- **Once per record.** The outbox key is `(mini app, record, node)`, so a re-run, a retry or a restart never sends the same email twice for one record. A workflow with one node for confirmed and one for full sends at most one of each, and only the one its branch reaches. **Resend email** on a record in Records is the only way to send it again, and it asks first.
- **Only to the record's own address.** The recipient comes from the record's Email field and nowhere else. No CC, BCC or extra recipients, and no attachments. This is what makes it safe to send without approving each one.
- **Automatic or approved.** **Send automatically** is the default for this node. **Approve each email in the Inbox** puts each one in the Inbox first, showing recipient, subject and body, and an edit needs a new approval (the email plan's Phase 5 rules).
- **Limits.** At most 30 confirmations a minute and 500 a day per connection by default, set in Settings and below Outlook's own sending limits. At most 3 to the same address a day, so someone typing another person's address into a public page can't flood them. Mail over a limit waits in the outbox, and the Overview says how many are waiting.
- **Publishing** binds the connection, the mini app and the To field, and refuses a To that isn't one of the app's Email fields. Live shows "Outlook *account* · emails *Gala RSVP* patrons" next to the routine. `output.mini_app_email` joins `ALLOWED_KINDS`, which is the first unattended email write a published routine may do, and only in this narrow form. A general **Send email** node stays in the email plan.

Records and Overview show each record's email state (queued, sent, failed, uncertain), and Overview counts confirmations sent and failed. A failure opens an Inbox item with the record and the reason, and **Retry**. `MINICODER_GRAPH_API` points sends at the local stand-in, which records what it was asked to send, for tests and screenshots.

**Release check.** Connect the stand-in Outlook with **Also send mail**. *Register patron* ends with two **Email the patron** nodes, one per branch of its **If** on `status`. With a quota of 2, one page sign-up and one email sign-up each get exactly one confirmation with the right name, event, date and confirmation number, and a third gets exactly one "full" email and no confirmation number in it. Re-run one of those runs from History and see no second email. Stop the runner right after the stand-in accepts a send, restart, and see one `uncertain` row in the Inbox and no resend. Send 4 sign-ups with the same address and see 3 emails and 1 held. Put `<b>` in a patron name and see it escaped in the email. Turn on **Approve each email in the Inbox**, approve one, edit and approve another, and skip a third. Tests: `crates/flow-app/tests/mini_apps_confirm.rs` against the stand-in, covering once-per-record, the crash case, limits and escaping. The shared outbox is tested once, in the email plan's Phase 5 tests.

## Phase 4. Look up records and ask for missing answers

- **Find records** (`data.mini_app_find`). Filters: field equals / contains / is empty, created after / before, with values from templates. Sort by created time and a limit (default 20, max 500). Outputs `records` and `count`. Reads use the `(app_id, created_at)` index plus a JSON filter in SQLite. That's enough for thousands of records, and the plan revisits it if a pilot passes 50,000.
- **Ask with mini app** (`logic.ask` with a `miniApp` setting in place of its own field list). Sends the mini app's form through the existing signed answer link, prefilled with what the run already knows (`values` input). The answer is checked against the app's revision. With **Save the answer as a record** on, it adds a record with source `workflow`. The Inbox and Preview's Waits card show it the way they show any **Wait for answers**.

**Release check.** *Register patron* adds **Find records** (email equals `{{email}}`) → **If** `count > 1` → **Display** "Already registered". The second RSVP from one email says so. *RSVP from email* sends an email with no phone number to **Ask with mini app**, which shows in the Inbox with name and email filled in. Answering it adds the record and starts *Register patron*. Tests: filters and limits in the store, and `logic.ask` with a mini app across a restart (reuse `wait_for_answers_links_take_typed_answers_across_a_restart`).

## Phase 5. Publish the page

- The runner serves `/apps/<slug>` from the mini app's current revision, with the same page code, honeypot, `accessCode` and `maxPerMinute` as `/forms/<path>`. A valid submission adds a record with source `page` and admits the runs of every published workflow listening to the app.
- A mini app has a **Published** switch and shows its link. It follows the **Published webhooks** setting, as forms do. Off, the page says the form isn't taking answers (503) before anyone fills it in. Publishing doesn't need a workflow: records are kept even when no routine listens.
- **Respond: with the result** works when exactly one published workflow listens to the app. With none or several, the page shows the thank-you message, and the mini app's Settings says why.
- Add `trigger.mini_app`, `output.mini_app_add` and `data.mini_app_find` to `ALLOWED_KINDS`. `logic.ask` stays unpublishable until [FORMS-PLAN.md](FORMS-PLAN.md) changes that for every form.
- The runner runs while any mini app is published, not only while a routine is active. This closes the gap the Forms plan records, where a form that is the only published routine is unreachable.

### Share by QR code

The runner listens on `127.0.0.1` only (`crates/flow-trigger/src/webhook.rs`), so today's link opens only on this computer. A phone that scans it opens its own `127.0.0.1` and fails. The mini app's **Share** panel therefore picks an address first, then shows the link and its QR code:

- **This computer**: the `127.0.0.1` link. The panel shows no QR code here and says why.
- **Local network**: for guests on the same Wi-Fi, such as at the venue. It's off by default. Turning it on in **Settings → Published webhooks** makes the runner also listen on the computer's network address, for `/apps/*` routes only. Every other route (`/hooks`, `/forms`, `/answer`, `/wait`) answers 404 there. The setting warns that anyone on the network can open published mini apps and that the traffic isn't encrypted, and it suggests an `accessCode`. The QR code uses the address of the active network interface. When that changes (another Wi-Fi), the panel shows the new code and says the printed one no longer works.
- **Your own public address**: a base URL the user has set up themselves (for example a Cloudflare Tunnel, ngrok or Tailscale Funnel pointing at the runner's port), typed once in Settings. MiniCoder doesn't check or host it, but **Test link** fetches `<base>/apps/<slug>` and says whether the page came back.

The QR code is generated in the UI with no network call, at error-correction level M, with the mini app's name and the link printed under it. **Download PNG** saves it at 1024 px for printing. **Copy link** copies the same URL. The code encodes `/apps/<slug>` with any prefill in the query string (Phase 2 of the Forms plan), so one form with **Guest picks** can have a code per event, such as `?event=gala-night`, which preselects it. It never includes the `accessCode`.

**Release check.** Publish *Gala RSVP* and *Register patron*, quit the editor, submit from another browser on the same machine. Reopen and see the record and the run. Turn **Published** off and see the 503 page. Turn on **Local network**, scan the QR code with a phone on the same Wi-Fi, submit, and see the record with source `page`. Open `/hooks/<path>` on the network address and get 404. Decode the downloaded PNG and get exactly the shown link. Tests: `crates/flow-app/tests/routines_mini_apps.rs`, modelled on `routines_forms.rs`, including the network listener's route filter, and a `ui/tests` round trip through a QR decoder.

## Phase 6. Changing fields without breaking workflows

- Workflows bind to a mini app by id and record the revision they were saved against. A run uses the app's current revision.
- When saving a mini app, compare the new fields with each workflow's bound revision. A removed field, a changed key, or a type that changes the value's JSON type is a breaking change. Before saving, list the workflows and the nodes and templates that use each changed key, with **Save anyway** and **Cancel**. Added fields, new choices, label changes and order changes aren't breaking.
- **Rename key** in the builder offers to update every reference in the listed workflows in the same save.
- A published routine whose bound revision has a breaking change pauses, shows a connection-style item in the Inbox ("*Gala RSVP* changed: `phone` was removed"), and resumes when republished.

**Release check.** Remove **Contact number** from *Gala RSVP*: the save lists *Register patron*'s Display node. Rename `phone` to `contact_number` with **Rename key**: both workflows update, and the next submission's run shows the new value. Tests: the field diff in `flow-app` and the Inbox item.

## Media and verification

Each phase's PR follows CLAUDE.md: screenshots from `pnpm dev:ui -- --memory` with the examples in `docs/examples/cli` loaded through `POST /api/<command>`, and `pnpm dev:ui:sim` for anything that needs an AI node. The Phase 2 and Phase 3 walkthroughs are the main videos: build *Gala RSVP* from the template, then show one page sign-up and one email sign-up arriving in Records.

## Out of scope

- Free-form layout (columns, side-by-side fields, custom styling). The builder orders fields in one column.
- Accounts for people filling in a mini app, a separate admin login or an Overview page shared outside the app (Overview is for the person running MiniCoder), editing a submitted record from the page, payments.
- File upload fields, conditional fields and sections. These follow [FORMS-PLAN.md](FORMS-PLAN.md) Phase 5. When that ships, mini apps get them through the shared field format.
- Hosting pages on the internet. `/apps/<slug>` is served by the local runner, like `/forms/<path>`. A user who wants guests off their network brings their own tunnel and types its address (Phase 5, **Share by QR code**).
- Sending email other than a confirmation to the record's own address, such as reminders or updates to everyone who signed up. These need a general send node with its own rules, and belong in [EMAIL-CONNECTOR-PLAN.md](EMAIL-CONNECTOR-PLAN.md). Sending through Gmail or SMTP. Gmail is read-only and waiting on Google's verification.
- A waiting list: confirming a `full` record when a seat frees up, by itself or with one click. Cancelling a registration from the patron's side. Recurring events. Calendar invites (`.ics`) in the email.
- An instant "new email" trigger. *RSVP from email* runs on a schedule with **Catch up since the last run**.

## Open questions

- Should a `full` record be offered a waiting list place? The record already keeps everything needed, so this can be added later without a migration.

- Should the Form trigger become a mini app with no records, so there is one form concept? This plan keeps both and shares the field format. Revisit after Phase 3, based on whether users mix them up.
- Should records be editable in the Records tab? An edit wouldn't start runs, and History would need to show it. Leave it out until someone asks.
