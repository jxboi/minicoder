# Forms that answer back, ask mid-run and stay open

A small team runs its workshop sign-ups through MiniCoder. A visitor opens the link and fills in the form. The page then shows "Seat saved for the afternoon session, 3 places left", which the run worked out. The run continues: if the group is larger than five, it sends the organiser a short form asking which room to use, and waits for the answer. The form keeps taking sign-ups at night, with the app closed, and the organiser looks through the answers as a table the next morning.

The [Form trigger](media/form-walkthrough.gif) (jxboi/minicoder#99) is where this starts. A Form node designs the fields, the webhook server serves them at `/forms/<path>`, and each valid submission starts a run with the typed answers. This plan builds on pieces MiniCoder already has:

- the webhook server's "reply after run" mode (`webhook::after_run`, `AFTER_RUN_TIMEOUT`, `flow_runtime::shown`)
- paused runs and signed approval links (`flow-trigger/src/waits.rs`, `WaitKind`, `Answer.data`)
- the published-routine runner and its webhook queue ([PUBLISHED-ROUTINES-PLAN.md](PUBLISHED-ROUTINES-PLAN.md))
- run History and saved tests

Phases 1 and 2 are small and useful right away. Phase 3 adds the most new capability. Phase 4 lets other people reach a form. Phases 5 and 6 should wait until users ask for them.

**Where it stands.** The Form trigger is built: field editor, Preview form, the served page, the same validation everywhere (`flow-nodes/src/nodes/form.rs` and `ui/src/lib/form-fields.ts`, checked against the shared cases in `crates/flow-nodes/tests/fixtures/form-cases.json`), and saved tests. Phases 1–4 are built too:

- **Phase 1:** the Form node's **Respond** setting (`respond`: `right away` or `with the result`); `flow-trigger/src/form.rs` renders the result page. Tests: `forms_respond_with_the_result` in `crates/flow-trigger/tests/hub.rs`.
- **Phase 2:** prefill from the link, Hidden, Multiple choice, Rating and Web address fields, and `accessCode`, `maxPerMinute` and an always-on honeypot (`_mc_website`; names starting with `_mc_` are reserved for the page). Tests: `forms_prefill_and_protect`, the shared cases, and `ui/tests/form-fields.test.mjs`.
- **Phase 3:** the **Wait for answers** node (`logic.ask`), `WaitKind::Form`, and the signed `/answer/<run>/<key>` link. The Waits card in Preview and the Inbox show the fields. `run_answer` takes `data`. Tests: `wait_for_answers_links_take_typed_answers_across_a_restart` and the node tests in `pause.rs`.
- **Phase 4:** `trigger.form` is in `ALLOWED_KINDS`, and the runner serves `/forms/<path>` from the published revision. Live shows the link. Forms follow the **Published webhooks** setting. A paused form's page says so (503) before anyone fills it in. The runner runs only while some routine is active, so a form that is the only published routine is unreachable while paused. `logic.ask` (like Approve) can't be published yet. Tests: `crates/flow-app/tests/routines_forms.rs`.

Phases 5 and 6 haven't started.

## Phase 1. Answer back on the page

Add a **Respond** setting to the Form node: **right away** (today's behaviour, the thank-you message) or **with the result**. With the result, the page waits up to `AFTER_RUN_TIMEOUT` (30 s) for the run, the same way an "after run" webhook does, and shows what the run's Display nodes produced. Text and Markdown render as text, never as raw HTML. Tables render as an HTML table. Every value is escaped with `html::escape`. A run that fails shows "Something went wrong; your answers were received" and the run id, not the error text, since the error can contain internal details. A run still going at the time limit shows the thank-you message and "We'll follow up", and the run carries on.

With this setting a form becomes a small app: a quote calculator, a status lookup, an AI answer to a question. While the run works, the browser shows its usual loading state. A plain form POST can't show progress, and the page doesn't need a script.

**Release check.** Using `docs/examples/cli/workshop-signup.json` set to **with the result**, a submission shows the Booking text. A Code step that sleeps 40 s shows the follow-up message, and the run still finishes in History. A failing step shows the generic message and no stack trace. A Display value containing `<script>` shows as text.

## Phase 2. Richer fields and links

- **Prefill from the link.** `/forms/<path>?email=a@b.c&plan=pro` fills the matching fields. Prefilled values are only starting values: they are checked like typed ones, and a value that's wrong is dropped, not shown as an error.
- **Hidden fields.** A field type that isn't shown, set from the link or from its test value, for tags like `source=newsletter`.
- **New field types.** Multiple choice (a list of the chosen options), rating (1–5, a number), and URL. Each one needs its rule in both `form.rs` and `form-fields.ts`, plus a unit test on each side that checks the same cases.
- **Basic protection** for links that leave this machine:
  - an optional access code, entered on the page and compared in constant time like the webhook secret
  - a per-form limit on submissions per minute (answered with 429 and an HTML page)
  - a hidden honeypot field; a submission that fills it in gets the thank-you page and starts no run

**Release check.** A prefilled link shows the values, and a bad prefilled email shows an empty field without an error. A hidden field reaches the run's input. The wrong access code starts no run. Twenty quick submissions over the limit get 429 pages and only the allowed number of runs. A filled-in honeypot starts no run.

## Phase 3. Ask for answers in the middle of a run

Add a **Wait for answers** node (`logic.ask`). It pauses the run and asks one person to fill in fields designed with the same editor (the `form_fields` widget). It reuses the Approve node's machinery:

- A new `WaitKind::Form`, whose `Wait` carries the field definitions. The `message` field holds the question, which is a template.
- A signed link, `/answer/<run>/<key>?sig=…`, next to `/approve`. The link renders the fields the way the Form page does and checks them with `form::validate`. Valid answers resume the run through `Runtime::answer` with `Answer.data` set to the typed answers.
- `flow_app::waits::answer`, the `run_answer` command and `api.answerWait` pass `data` through. All three hard-code `Null` today.
- Preview's **Waits** card and the Inbox render the same fields, so the person can answer inside the app as well.
- The node has an `answers` output port and a `timeout` output port, like Approve. With `timeoutMinutes` set to 0 it waits forever.

This makes multi-step processes possible: confirm a shipping address, add a budget code, choose a room. Today a run can only take input when it starts.

**Release check.** A run pauses at the node. The link page shows the fields, rejects a wrong answer while keeping the others, and resumes the run with typed answers. Answering from the Inbox does the same. A link whose signature was changed is refused. Restart the app while the run is paused: the link and the Inbox item still work. A timeout takes the `timeout` port. A second answer to the same wait is refused with "already answered".

## Phase 4. Forms that stay open with the app closed

Let published routines use the Form trigger. The runner already serves published webhooks on its own port (8788 by default), saves each request before answering, refuses repeated deliveries, and answers 429 with `Retry-After` when the queue is full. Add `/forms/<path>` to that server:

- `GET` renders the page from the **published revision's** config, not the draft's.
- A valid `POST` is queued like a webhook delivery and answered with the thank-you page. "Respond with the result" (Phase 1) waits for the queued run only when the queue is empty, and otherwise falls back to the thank-you message.
- Add `trigger.form` to `ALLOWED_KINDS` (`flow-app/src/routines.rs`). Publish checks require the path to be unique among published routines.
- The routine's Live view shows the published form link.

Making the link reachable by people outside this machine still depends on a stable public URL, Open decision #4 ([CAPABILITIES-PLAN.md](CAPABILITIES-PLAN.md#open-decisions), [PHASE-7-SERVER.md](PHASE-7-SERVER.md)). Until that's decided, use a tunnel.

**Sharing a published form through a tunnel.** The runner listens only on 127.0.0.1, on the port in Settings → Routines (8788 by default). To let other people reach the form:

1. On the Form node, set an **Access code** and a **Submissions a minute** limit, then publish. The honeypot is always on.
2. Point a tunnel at the runner's port. For example, `cloudflared tunnel --url http://127.0.0.1:8788` or `ngrok http 8788`.
3. Share `<tunnel URL>/forms/<path>` together with the code. Only `/forms/…` and `/hooks/…` are served there. The editor's port (8787), which serves approval and answer links, stays private unless you tunnel it too.

Anyone with the tunnel URL can reach every published form and webhook on that port, so stop the tunnel when you no longer need it.

**Release check.** Publish the example and quit the editor. Submit through the runner's port: the run appears in the routine's History. Edit the draft's fields without publishing: the page still shows the published fields. Pause the routine: submissions are handled the way published webhook deliveries are while paused, and the page says so. Fill the queue: the next submission gets 429.

## Phase 5. File uploads, conditional fields, sections

- **File upload field.** Accept `multipart/form-data`. Save each file under the data folder's `uploads/<run>/`, and give the run a path, name, size and type that Parse or an AI node's `attachments` can read. Raise `BODY_LIMIT` only for form routes, to a per-form maximum (10 MB by default), and limit file types to a list the form sets. Uploads to published forms count toward the runner's disk quota.
- **Show a field only if…** a rule on one earlier field (equals, is one of, is ticked). A hidden field isn't required and isn't checked. Both `validate` implementations apply the rule, and the page uses a small script to show and hide fields; without the script every field is shown.
- **Sections.** Headings that split a long form, all on one page. Multi-page forms can wait.

**Release check.** Upload a PDF and parse it in the run. A file over the limit, or of a type the form doesn't allow, is refused with a message on the page and starts no run. A field shown only when "Other" is chosen is required only then, both with the script and without it.

## Phase 6. Working with the answers

- **Responses tab** on a workflow with a Form trigger. It shows the runs a form started, as a table with one column per field. The answers are already in History, so this tab only reads them. It can filter by date and export to CSV, using the field labels as headers.
- **Copilot designs the fields.** A request like "a bug report form" returns a Form node with sensible fields. The copilot prompt already describes `trigger.form`; this adds a few examples to its tests.
- **Save as test** from a submission already works (jxboi/minicoder#99). Mention it in the Responses tab.

**Release check.** Ten submissions show as ten rows with the right columns, including fields added after the first submission (empty cells for older rows). The CSV opens correctly in a spreadsheet app, including commas and line breaks inside answers.

## Out of scope

Payments, user accounts for people filling forms, and a drag-and-drop layout canvas. These need hosted infrastructure or a design system that MiniCoder doesn't have.
