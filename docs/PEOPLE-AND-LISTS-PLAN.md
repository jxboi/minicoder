# People and lists: one model for waitlists, VIP lists, distribution lists and eligibility

An organiser types into Chat: *"Build a registration form with name, phone, email and address. Auto generate a customer id. It's for a Christmas event from 15 to 30 December. Only 30 places; add the rest to a waitlist."* Today this fails with `unknown variant 'waitlist', expected 'tell' or 'refuse'`. The AI made up a setting the app doesn't have, and the raw parser message reached the screen.

Adding a `waitlist` value alone would fix this one request. The next organiser will ask for a VIP list, a distribution list or an eligibility list. This plan adds two general pieces instead, **People** and **Lists**, and puts each list's behaviour in the place that *uses* it. After this plan:

- the Christmas form gives each guest a customer ID like `C-0042`
- the 31st sign-up lands on the event's **Waitlist** in position 1
- when a confirmed guest is removed, the first person in line takes the seat, and a workflow emails them
- the same people can sit on a **VIP** list that reserves 5 of the 30 seats, on a **Newsletter** list a workflow sends to, and on a **Members only** list that a second form checks before it accepts anyone

This plan builds on:

- forms (mini apps), their revisions and records: `crates/flow-store/src/mini_apps.rs`, [MINI-APPS-PLAN.md](MINI-APPS-PLAN.md)
- events, quotas, record `status` (`confirmed`, `full`) and seats counted in `add_record`'s `IMMEDIATE` transaction: `crates/flow-store/src/events.rs`
- confirmation numbers that are never reused (`mini_app_numbers`), the model for customer IDs
- the runs a record owes, written in the record's transaction (`mini_app_starts`), the model for list triggers
- **Find records**' filter shape (`data.mini_app_find`), the model for list rules
- the outbox and its limits (`crates/flow-app/src/outbox.rs`), for sending to a list
- Chat's plan prompt and schema (`crates/flow-app/src/chat.rs`)
- the store's numbered migrations (`MIGRATIONS` in `crates/flow-store/src/lib.rs`) and the browser simulators (`ui/src/lib/simulate*.ts`)

## Words

- **Person**: someone who has signed up or been added, across all forms. Holds a customer ID, a name, an email and a phone. A person is not a record. A record is one submission; a person can have many.
- **Customer ID**: a person's number, such as `C-0042`, given once and never reused.
- **List**: a named group of people. It doesn't know what it's for. It has a few settings: **ordered** or not, and whether members are added **by hand** (including by workflows) or by a **rule**.
- **Member**: one person on one list, with a state, a position (for ordered lists), how they were added, when, and an optional expiry. A member may also point to the record that put them there.
- **Use**: a place that reads a list and gives it behaviour. Four uses are planned:
  - **Gate** on a form: only members may submit.
  - **Overflow** on an event: sign-ups past the quota join the list in order, and move up when a seat frees.
  - **Priority** on an event: members get reserved seats.
  - **Recipients** in a workflow: a send step goes to every member.

A waitlist is an ordered list used as an event's overflow. A VIP list is a hand-picked list used as an event's priority. An eligibility list is a list used as a form's gate. A distribution list is a list used as recipients. A new kind of list is a new combination and needs no code. Only a new *use* needs code.

## Design decisions

**Behaviour lives in the use, not the list.** A list has no `type` field like `waitlist` or `vip`. The same list can be a VIP list for one event and recipients for a workflow. This keeps the store small and stops the set of list kinds from growing forever.

**Members are people, not records.** VIP, distribution and eligibility lists outlive any one form. A waitlist member also keeps the `record_id` of the sign-up that put them in line, so promotion confirms that record.

**People are matched, never guessed, and each form chooses how.** A form's **Match people by** setting is one of:
- **Email** (default): the Email field, trimmed and lower-cased; if there's no email, the Phone field with spaces and punctuation removed.
- **Name and email**: both must match. For families who share one email.
- **Phone**.
- **Don't match**: every sign-up makes a new person.

Otherwise a new person is made. A record with none of the fields the setting needs is not linked. Two people are merged only by hand.

**One customer ID sequence for the whole workspace.** A person keeps the same ID on every form.

**Forgetting a person removes them everywhere the plan stores them.** Their records are blanked, not just unlinked (Phase 1).

**Overflow and priority sit on the event, not the form.** Seats belong to the event, and several forms can fill the same event. Today's `whenFull` (`tell` or `refuse`) stays on the form's event link, for events with no overflow list.

**Every list change is one transaction.** Joining, leaving and promotion change the member, the record's status, the event's `seats_taken` and the starts owed to listening workflows together, the way `add_record` does now. A retry or restart never promotes twice or runs a workflow twice.

**Membership has a history.** Each change is kept as a row in `list_member_changes` (joined, left, promoted, expired), so the UI can show who moved and why, and triggers have something exact to fire on.

**Rule lists are saved, not worked out on every read.** A rule list's members are recomputed when a record or person changes. That makes "became eligible" a real change a workflow can react to, and keeps a gate check fast.

## Phase order

| Phase | Deliverable | Depends on | Risk |
| --- | --- | --- | --- |
| 0 | Chat only uses settings that exist, and says plainly when the AI picks one that doesn't | — | medium |
| 1 | People and customer IDs; records linked to people | — | high |
| 2 | Lists with members added by hand; the Lists page; list nodes in workflows | 1 | high |
| 3 | Gate: a form that accepts only a list's members | 2 | medium |
| 4 | Overflow: waitlists with promotion and a trigger | 2 | high |
| 5 | Priority: reserved seats for a list's members | 4 | high |
| 6 | Rule lists | 2 | high |
| 7 | Later: offers that expire, CSV import and export, merging people | 4 | — |

Phase 0 ships on its own and fixes today's error. Phases 3, 4 and 6 depend only on 2 and can go in any order.

## Phase 0. Chat only uses settings that exist

Chat's instructions at `crates/flow-app/src/chat.rs` describe form and event settings in hand-written prose. That prose names `event` but not the values inside it, so the AI invents them. The JSON schema handed to the model types `patch` as a string, so the model has no structure to follow.

- Build the allowed values in the prompt from the Rust types themselves: every enum the patch can carry (`EventMode`, `WhenFull`, and later the list uses), listed from the type so a new variant shows up automatically. A unit test fails if a settings enum is missing from the prompt.
- When a patch still doesn't parse, show which item and setting failed and what the choices are, such as *"The form's 'When full' can be Tell them or Refuse; the AI asked for 'waitlist'."*, instead of the serde text. Keep the chat so the user can rephrase.
- Until Phase 4, the prompt says there is no waitlist yet: choose `tell`, and say in the reply that people past the quota are saved as Full.

**Done when** the Christmas request above builds a form and an event with `whenFull: tell` and a reply that mentions the missing waitlist, and a patch with an unknown value shows the readable message. Test both against a recorded model reply, without the network.

## Phase 1. People and customer IDs

Schema:

```sql
CREATE TABLE people (
    id          TEXT PRIMARY KEY,
    customer_id TEXT NOT NULL UNIQUE,   -- C-0042
    name        TEXT NOT NULL DEFAULT '',
    email       TEXT,                   -- trimmed, lower-cased
    phone       TEXT,                   -- digits and a leading +
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE INDEX people_by_email ON people (email);
CREATE INDEX people_by_phone ON people (phone);
CREATE TABLE people_numbers (customer_id TEXT PRIMARY KEY);   -- never reused
ALTER TABLE mini_app_records ADD COLUMN person_id TEXT;
CREATE TABLE run_people (           -- runs that touched a person, for forgetting
    run_id     TEXT NOT NULL,
    person_id  TEXT NOT NULL,
    PRIMARY KEY (run_id, person_id)
);
CREATE INDEX run_people_by_person ON run_people (person_id);
```

- `add_record` matches or makes the person in its own transaction and sets `person_id`, by the form's **Match people by** setting. The form's Settings say which field is the Email, Phone and Name (the first field of each type by default). Because one email can now belong to several people, `people_by_email` is a plain index, not a unique one.
- The customer ID is one sequence for the whole workspace. Its prefix and width are set once in Settings (default `C-` and 4 digits). The next number comes from a counter kept with `people_numbers`, as `next_number` does for confirmations.
- The record's values get `customer_id`, so templates, the thanks page and **Email the patron** can use `{{customer_id}}`.
- Existing records are linked by a one-time backfill in the migration, oldest first, so the earliest sign-up gets the lowest number.
- A **People** page lists people with their customer ID, contact details, and their records across forms.
- **Forget this person**, on the People page and as a command, in one transaction:
  - blanks every answer in each of their records, keeping only what the counts need: the form, revision, event, status, seats, source and time. The confirmation number becomes `forgotten`.
  - removes their list memberships and membership history, closing up waitlist positions
  - drops mail queued to them in the outbox, and blanks the recipients, subject and body of mail already sent to them. The row's state and key stay, so the sending limits and the never-send-twice check still work.
  - wipes them from run history, saved tests, chats and Inbox items (below)
  - deletes the person row. The customer ID stays in `people_numbers`, so it's never given to anyone else.

  Seat counts and Overview totals don't change. The People page asks for confirmation first, since it can't be undone, and lists what will be wiped: *3 records, 2 lists, 14 runs, 1 saved test*.
- **Wiping run history.** A run's `record` column holds its input and every step's input and output, so a forgotten guest's answers live there too. Runs are found two ways:
  - **Linked runs**, from `run_people`. A row is written, in the same transaction as the run is saved, whenever a run starts from a person's record (`mini_app_starts`), adds a record (`source_run`), or a step outputs a person's record or membership (Find records, Ask with mini app, the list nodes). For these runs the input and every step's input and output are replaced with `[forgotten]`. The run keeps its workflow, time, duration, status and each step's status, so History, failure groups and run counts still add up. Error messages are scanned as below.
  - **Other runs**, found by searching every run's `record`, `input` and `error` for the person's email, phone, customer ID and name (name only when it's at least two words, so *Ann* doesn't wipe every *Annual*). Each match is replaced with `[forgotten]` and the rest of the run is left as it was.
- **Saved tests** whose input or recorded outside reads mention the person are deleted, not blanked, since a blanked test can't replay. The confirmation names them.
- **Chats and Inbox items** (`chats`, `reply_items`, `reply_drafts`, `page_items`) get the same search-and-replace as other runs.
- It all happens in one transaction, so a crash leaves the person either fully there or fully forgotten. On a large store it may take a few seconds; the page shows progress.
- Emails already delivered sit in the guest's and the sender's mailboxes, out of the app's reach. The confirmation says so.
- Chat offers **Match people by** and can never forget a person; that is done by hand only.
- Chat can turn on **Customer ID** for a form.

**Done when** two forms that share a guest's email show one person with one customer ID, two children signing up with a parent's email on a **Name and email** form get two IDs, the 100th person gets `C-0100` even after person 50 is deleted, the backfill gives a store with existing records the same IDs on every run, and forgetting a person leaves no trace of their answers in the store while the event's seat count stays the same. The last is checked by a test that signs a guest up, runs *Register patron* for them, saves that run as a test, then forgets them and searches every table's text for their email, phone, customer ID and name, expecting no matches, with History still showing the run as succeeded.

## Phase 2. Lists with members added by hand

Schema:

```sql
CREATE TABLE lists (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    ordered     INTEGER NOT NULL DEFAULT 0,
    membership  TEXT NOT NULL DEFAULT 'manual',   -- manual | rule
    rule        TEXT,                              -- Phase 6
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE TABLE list_members (
    list_id     TEXT NOT NULL,
    person_id   TEXT NOT NULL,
    record_id   TEXT,
    state       TEXT NOT NULL,    -- active | left | promoted | expired
    position    INTEGER,          -- ordered lists only
    source      TEXT NOT NULL,    -- hand | workflow | form | rule | overflow
    added_at    INTEGER NOT NULL,
    expires_at  INTEGER,
    PRIMARY KEY (list_id, person_id)
);
CREATE TABLE list_member_changes (
    id         TEXT PRIMARY KEY,
    list_id    TEXT NOT NULL,
    person_id  TEXT NOT NULL,
    change     TEXT NOT NULL,     -- joined | left | promoted | expired
    reason     TEXT NOT NULL DEFAULT '',
    run_id     TEXT,
    at         INTEGER NOT NULL
);
```

- A person is on a list at most once. Adding someone already active does nothing and says so.
- An ordered list gives a new member the next position. Positions close up when someone leaves, so the UI always shows 1, 2, 3.
- A **Lists** page: make, rename and delete lists; add people by search; remove them; reorder an ordered list by dragging; see each member's history.
- Workflow nodes:
  - **Add to list** and **Remove from list** (by person, customer ID, email or record)
  - **Is on list** (true or false, with position)
  - **List members** (with a limit, for **For each** and send steps)
  - **List changed** trigger: joined, left, promoted or expired, with the person and list. Its starts are written in the change's transaction, as `mini_app_starts` are.
- **Email the patron** and the outbox can send to **List members**, under the existing per-minute, per-day and per-address limits.
- All of these join `ALLOWED_KINDS` for published routines, the CLI and `POST /api/<command>`, and the simulator gets `minicoder.dev.lists`.
- Chat can make a list and add a form's sign-ups to it.

**Done when** a workflow adds every confirmed Christmas guest to a *Newsletter* list, a second workflow sends them one email each with no repeats after a restart, and removing a member fires **List changed** once.

## Phase 3. Gate: a form that accepts only a list's members

- A form's Settings get **Who can submit**: anyone, or members of a list. The form's Email or Phone field is checked against the list when the answer arrives, in the same place the access code is checked.
- A refused answer saves nothing and shows the form's **Not on the list** message. Records added by a workflow are checked too, and refused with a clear error.
- **Ask with mini app** honours the gate.

**Done when** a *Members only* form refuses an email that isn't on the list, accepts one that is, and accepts it again within a second of the person being added.

## Phase 4. Overflow: waitlists with promotion

- An event's Settings get **When full, add to**: no list, or an ordered list. Choosing one replaces the linked forms' **When full** for that event; Settings says so.
- A sign-up that doesn't fit the seats left is saved with the new status `waitlisted`, takes no seats, and joins the list with its record. `reason` stays `no_seats`. An event that's closed or not yet open still gives `full`: there's nothing to wait for.
- **Promotion** runs in the same transaction as anything that frees seats: deleting or cancelling a confirmed record, raising the quota, or removing a reserved seat (Phase 5). It walks the list in order and confirms the first member whose seats fit what's left, then repeats until nothing more fits. Their record becomes `confirmed`, takes its seats, and the member's state becomes `promoted`.
- **Strict order** is a setting on the event: with it on, promotion stops at the first member who doesn't fit instead of skipping ahead. Off by default.
- **Carry over.** An event's Settings get **Also offer seats on**: other events, in order (for example *Christmas Day 2*, then *Day 3*). When a seat frees on one of those events and its own waitlist has no one who fits, promotion looks at the waitlists of events that carry over to it, in their order.
  - A carried-over guest's record **moves** to the event with the seat: its `event_id` changes, it becomes `confirmed`, and it keeps its confirmation number. The membership history records `promoted` with the event it left and the one it joined.
  - For a **Guest picks** form, a record is carried over only to events the form offers.
  - A form setting, **Carry over without asking**, is on by default. With it off, carried-over guests wait for Phase 7's offers instead.
- The event page shows **Waitlist (12)** next to the seat count, with each person's position and a **Promote** button. Promoting by hand ignores order but still checks seats.
- **List changed** fires `promoted` with the record and the event it's now for, so *Register patron* can send "You're in". **Email the patron** gains a third template, **waitlisted**, chosen by the record's status like the confirmed and full ones.
- Overview, Records and the CSV show `waitlisted`, and the summary counts them apart from `full`.
- Chat's prompt lists the overflow setting. Phase 0's "no waitlist yet" note is removed.

**Done when**:
- With 30 seats, the 31st and 32nd sign-ups are positions 1 and 2.
- Deleting one confirmed record confirms position 1, makes position 2 into position 1, and sends one "You're in" email, even when the process stops right after the delete.
- Two deletes at the same moment promote two different people. Test this alongside the existing concurrent sign-up test in `events.rs`.
- A party of 3 at position 1 with one seat free is skipped for position 2's party of 1, and isn't skipped with **Strict order** on.
- With *Day 1* carrying over to *Day 2*, a freed seat on *Day 2* with an empty *Day 2* waitlist goes to *Day 1*'s position 1. Their record now names *Day 2*, and their "You're in" email gives *Day 2*'s date.

## Phase 5. Priority: reserved seats for a list's members

- An event's Settings get **Reserve seats for**: a list and a number of seats. Those seats are held for members until a time the organiser sets (for example 48 hours before the event), then released to everyone.
- A member's sign-up takes a reserved seat first. Anyone else's sign-up sees only the unreserved seats. The event shows *30 seats · 5 reserved for VIP · 3 used*.
- Releasing reserved seats at the set time frees them, which runs Phase 4's promotion. The release is done by the runner, keyed by event so it happens once.
- Members of a priority list who end up on the waitlist go ahead of everyone else, in their own order.

**Done when** a VIP gets a seat when the unreserved seats are gone, a non-member is waitlisted at the same moment, and at release time the unused reserved seats go to the waitlist in order.

## Phase 6. Rule lists

- A list with **Membership: rule** has a rule in the same shape as **Find records**' filters: a form, and fields that equal, contain or are empty, plus created before or after. "Everyone who answered *Yes* to *Member?* on *Annual signup* this year" is one rule.
- Members are recomputed when a record is added, changed or deleted on the rule's form, in the same transaction, and once when the rule is saved. Joining and leaving are recorded with `source: rule`, so **List changed** fires *became eligible* and *no longer eligible*.
- People can't be added to or removed from a rule list by hand. Workflows that try get a clear error.
- A gate on a rule list works as it does on a hand list.

**Done when** a new *Annual signup* record with *Member? = Yes* makes that person able to submit the *Members only* form in the same request, and changing the answer to *No* removes them and fires one change.

## Phase 7. Later

- **Offers that expire.** Promotion offers the seat for a set time instead of confirming it; the guest accepts by link, or the offer passes to the next in line. Needs a new member state, `offered`, and a runner timer.
- **CSV import and export** of people and lists.
- **Merging two people**, moving their records and memberships to one customer ID.
- **Lists of records instead of people**, if a use turns up that needs them.

## Decided

1. **Forgetting a person** blanks their records' answers as well as unlinking them, and removes their memberships and queued mail (Phase 1).
2. **Matching by email** is a per-form choice: email, name and email, phone, or don't match (Phase 1).
3. **Customer IDs** are one sequence for the whole workspace (Phase 1).
4. **Waitlists carry over** to other events an organiser names, in order (Phase 4).
5. **Forgetting wipes run history too**: linked runs lose their inputs and outputs, other runs lose every mention of the person, and saved tests that mention them are deleted (Phase 1).
