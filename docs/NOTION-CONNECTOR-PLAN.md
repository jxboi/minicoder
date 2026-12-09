# What changed in Notion?

A user shares their **Customer Feedback** database with MiniCoder and schedules a morning review. When they open MiniCoder, they see “3 new entries, 2 moved to *Urgent*,” each with its title, the properties that changed and a link to the page in Notion. Later they can approve a status change or a digest page that MiniCoder writes back. MiniCoder writes to Notion only when the user turns that on separately.

This plan reuses the same pieces as the [email connector](EMAIL-CONNECTOR-PLAN.md): the published-routine runner, the connection store, versioned checkpoints (`Store::save_run_advancing`), run History, and the [shared Inbox](ROUTINE-INBOX-PLAN.md). Phase 1 is a usable read-only release. Phases 2 and 3 complete the morning review. Phase 4 adds writes, and each write needs approval. Phase 5, signing in with Notion, can ship any time after Phase 1.

**Where it stands.** Phases 1–3 are built (below). Phases 4 and 5 haven't started, and Phase 6 is optional.

## How MiniCoder signs in

Notion offers three ways in, and only two of them work for a desktop app that holds no server secret:

| Route | Who picks the scope | Secret in the app? | Fit |
| --- | --- | --- | --- |
| **Internal integration token.** The user creates an integration in Notion and shares pages with it. | The user, page by page, in Notion's **Connections** menu | A token the user pastes, stored in the keychain | Phases 1–4 |
| **Public integration (REST OAuth).** | The user, in Notion's page picker | The token exchange needs the **client secret** (HTTP Basic, no PKCE) | Ruled out without a hosted broker |
| **Hosted Notion MCP** (`https://mcp.notion.com/mcp`). | Not documented. Assume the user's whole workspace. | None: PKCE public client, dynamic registration or a Client ID Metadata Document | Phase 5, for agents |

[Notion authorization](https://developers.notion.com/guides/authorization/overview) · [Token refresh](https://developers.notion.com/reference/refresh-a-token) · [Building an MCP client](https://developers.notion.com/guides/mcp/build-mcp-client)

A public client can't keep a client secret, so the REST OAuth flow needs a hosted token-exchange broker. That ties this plan to Open decision #4 in [CAPABILITIES-PLAN.md](CAPABILITIES-PLAN.md#open-decisions). Until that decision is made, routine nodes use an internal integration token. Notion then enforces the scope: the token reaches only the pages the user shared with it. The hosted MCP server is the agent route, covered in Phase 5.

On macOS, a routine published from the desktop runs under the same application identity that saved the connection. The background process disables Keychain prompts before dispatch. Only the Notion query step can look up its bound connection, and its requests use the fixed Notion HTTPS API. If an existing routine still uses the older CLI launch command, open **Live → Repair** in the desktop app to update its launch agent.

## Phase 1. Read one Notion database

**Status: done.** **Settings → Connections → Connect Notion** explains how to create an internal integration and share a database with it, checks the pasted token with `GET /v1/users/me`, and shows the workspace and bot. The token goes to the keychain as a `notion` connection's value, with the workspace and bot Notion named; pasting a token for an integration that already has a connection updates it, and **Replace token** refuses another workspace. HTTP nodes, templates, MCP servers and plugins can't use the value, and it's sent only to Notion's API host. The **Read Notion database** node (`data.notion_query`) takes a connection and a database picked from `POST /v1/search` (data sources only), pins `Notion-Version: 2025-09-03`, and queries the bound data source by `last_edited_time` within the look-back window, following `next_cursor` on the same data source and dropping rows that name another. Rows flatten title, rich text, select, multi-select, status, date, people, checkbox, number, URL, email and phone; an empty title stays a row and shows as “(untitled)”. A failed first page fails the step; a later one keeps the rows with `complete: false`. `401`, or `404` for the bound data source, fails the run and opens a connection item in the Inbox, which closes after the next good run; `429` waits for `Retry-After` (up to a minute, five times a run). Publishing binds the connection, workspace and data source, refuses templated values, and shows “Notion *workspace* · *database*, read only”. `MINICODER_NOTION_API` points MiniCoder at a local stand-in; `scripts/notion-standin.mjs` is one for demos. [Node](../crates/flow-nodes/src/nodes/notion.rs) · [Connect](../crates/flow-app/src/notion.rs) · [End-to-end test](../crates/flow-app/tests/notion.rs) · [Example](examples/cli/notion-feedback-review.json)

Add a `Notion` connection kind. Its value is an internal integration token. Like `Microsoft`, the kind `signs_in()`: only Notion steps may use the value, which goes only to `api.notion.com`, and HTTP nodes, templates, MCP servers and plugins can't use it. **Settings → Connections → Connect Notion** explains in a few lines how to create the integration and share a database with it. It then checks the token with `GET /v1/users/me` and shows the workspace and bot name.

Add a **Read Notion database** node (`data.notion_query`). It takes a connection and a data source chosen from the ones the token can reach (`POST /v1/search` filtered to data sources). Requests pin `Notion-Version: 2025-09-03` and query `POST /v1/data_sources/{id}/query`, sorted by `last_edited_time` descending, within a look-back window. Each row has the page's title, its properties flattened to plain values (title, rich text, select, multi-select, status, date, people, checkbox, number, URL), `last_edited_time` and the page URL. The node follows `next_cursor` only for the same data source, distinguishes an empty result from a failed read, and fails the step when it can't read the first page. Page bodies aren't read yet.

Publishing binds the connection's workspace and the data source ID, refuses templated values, and shows “Notion *workspace* · *database*, read only” beside the routine. If Notion answers `401`, or answers `404` for the bound data source (for example after the user unshares it), the step reports `NodeContext::fault` with `reauthorize`. That puts a connection item in the Inbox, and the item closes after the next good run. A `429` waits for `Retry-After` (up to a minute, five times a run). `MINICODER_NOTION_API` points the node at a local stand-in for demos and tests.

**Release check.** Share one of two databases with the integration, preview it, publish, and quit the editor. Reopen after a scheduled run and verify that only the shared database appears, each link opens the right page, and a page with an empty title still shows. Unshare the database and verify that History reports a connection failure and the Inbox shows one item.

## Phase 2. Catch up after sleep or restart

**Status: done.** **Read Notion database** has a **Catch up since the last run** option. It reads the data source's schema (`GET /v1/data_sources/{id}`) and tracks title, rich text, select, multi-select, status, date, people, checkbox, number, URL, email and phone properties by id. The first sync shows the window's pages. Later runs list pages edited on or after the committed mark minus two minutes, and compare each with its snapshot (`last_edited_time`, an FNV-1a hash and a short preview of each property): new pages show, edited pages show only the changed properties with old and new values, and edits that touch no tracked property are counted as quiet. A full pass, which lists every stored page and reports the missing ones once as gone, runs on the first sync, once a day, after a gap longer than the window, and when a tracked property is renamed or retyped. A rename or retype rebuilds the snapshot by id without showing unchanged pages again, and retyped values aren't compared. A page Notion still returns as archived or in the trash is gone at once. The output proposes `checkpoint: { basedOn, baseline }`, which the app saves with the run only for a routine run that succeeded, through `Store::save_run_advancing`. A read that stops between pages proposes nothing, and a second run waits for the first to be saved (`checkpoints::hold`). The state keeps the window's pages, up to the 5 000 latest edited; pages the cap left out aren't shown as new when they come back. Every request keeps to three a second per integration, across runs. History shows *First sync / Since last run / Full check / Rebuilt* with new, changed and gone counts, and the Display text lists **New**, **Changed** (old value struck through) and **Gone**. `scripts/notion-standin.mjs` keeps its pages between requests and can edit, add, archive, trash and rename properties. [Sync](../crates/flow-nodes/src/nodes/notion/sync.rs) · [End-to-end test](../crates/flow-app/tests/notion_catch_up.rs) · [Example](examples/cli/notion-catch-up.json)

Notion has no delta cursor for data sources, and its webhooks need a public URL that the local runner doesn't have. So catching up works like the GitHub digest's baselines:

- **First sync:** the baseline is the look-back window's pages, and all of them show.
- **Later runs:** query with a `last_edited_time` filter on or after the committed high-water mark, minus a two-minute overlap, because Notion rounds edit times to the minute. Compare each page with the stored snapshot (its ID, `last_edited_time` and a hash of each property). Show pages that are new. For edited pages, show only the properties that changed. Pages whose edits touch no tracked property don't show again.
- **Removed pages:** a page that is archived, moved to the trash or no longer matches the query is listed once as gone. Notion's filter doesn't return archived pages, so once a day, and on any run after a gap longer than the window, run a full pass that compares every stored page ID with a fresh listing.
- **What a run commits:** the run follows every page of results before anything counts. Its output proposes the next state (snapshots and high-water mark), and the app saves that state with the run in one transaction, and only for a routine run that succeeded. A run stopped mid-way commits nothing. A second run of the same routine waits for the first to be saved, the same rule Outlook sync uses.
- **Schema changes:** if a tracked property is renamed or retyped, rebuild the snapshot from a fresh baseline without re-showing unchanged pages. Track properties by property ID, not by name.
- **Limits:** the state keeps the look-back window's pages, up to 5 000. Plan for Notion's request limit of about three requests a second per integration.

**Release check.** Stop the runner between result pages. Edit one page's status, add one page, archive one, and edit only a page's body while the runner is down, then restart. Verify that the new page shows once, the status change shows once with its old and new value, the archived page is listed as gone, the body-only edit stays quiet, and the next run starts from the committed mark. Repeat with an empty change set and with a renamed property.

## Phase 3. Flag what needs attention and review it in the Inbox

Phase 2 says what changed. Phase 3 picks out the few changes worth a look and keeps track of which ones the user has seen. It uses page properties only: no page text and no model. Notion databases already carry urgency in fields such as Status, Priority and Due, so rules on those fields cover most needs cheaply and predictably.

**Flag when… rules.** Add rules to the node, built from tracked properties (by property ID):

- a status or select **becomes** one of these values (for example *Urgent* or *Blocked*)
- the page is **new**
- a date is **due within N days**, for databases that have a due date

Start with these three. Rules such as "a person is assigned" or "a number crosses a threshold" can follow if people ask for them. A page matches if any rule matches, and the output records which rule raised it. With no rules set, the node behaves as in Phase 2.

**Review items.** Keep one open review item per routine and page in the [shared Inbox](ROUTINE-INBOX-PLAN.md), using the same item model as email Phase 3b. The item has the page title and link, the rule that raised it with the old and new values, and **Reviewed**. Reviewed records the page's `last_edited_time`. A later change that matches a rule again reopens the item. A change that matches no rule leaves it closed. A page listed as gone closes its open item. The items are created only when the run's checkpoint is saved, so a stopped or failed run raises nothing.

**Release check.** With the Phase 2 fixture, a rule on *Status = Urgent* raises one item for the page that moved to *Urgent*, and none for the body-only edit. Review it, rerun, and verify that it stays closed until the page changes again and still matches. Add a page, verify that a *page is new* rule raises it once, and archive a flagged page to verify that its item closes. Confirm that text written in a page can't change the bound database, a rule or an item.

**Status: done.** With **Catch up** on, **Read Notion database** has a **Flag when…** editor. It loads the data source's status, select and date properties with their options (`GET /v1/data_sources/{id}`) and builds rules by property ID: a status or select **becomes** one of the picked values, the page **is new**, or a date **is due within N days** (today through N days ahead, both included; a range counts from its start). Rules need Catch up, take no templates, and at most ten fit on a step. The first sync is the baseline, so neither *new* nor *becomes* raises its pages, while a page already due is raised. Later, *becomes* raises a change to a picked value or a new page that arrives with one. *Due* raises a page when it enters the span: when it's first seen there, when its date moves into it, or on the first run after the days bring it in. A rule whose property was deleted or retyped is skipped and named in the output. The output adds `flagged`: each page once, latest edit first, with every rule that raised it, the property, its old and new values, and when (`at`: the page's edit, or the run's time when days passed). The Display text starts with **Flagged** (old value struck through). With no rules, the output is Phase 2's. A routine run that succeeds saves its flags as Inbox items in the transaction that saves the run, and only for a step whose checkpoint moved, so a failed, stopped or overtaken run raises nothing. There is one item per routine and page, with the routine, database, page title linked to Notion, each rule with old → new, **Open run** and **Reviewed**. **Reviewed** records the page's `last_edited_time` and the raise the person saw. If a later change raised the item in the meantime, nothing changes and Inbox shows the newer raise. A reviewed item stays closed through reruns, body-only edits and changes no rule matches, and reopens as **Changed again** on a later raise. A page listed as gone closes its open item. Unpublishing retires open items and deleting the routine deletes them. Rules live in the published config and flags carry only property values, so a page's text can't change the bound database, a rule or an item. `scripts/notion-standin.mjs` adds a Due date and status and select options. [Rules](../crates/flow-nodes/src/nodes/notion/rules.rs) · [Items](../crates/flow-store/src/page_items.rs) · [Inbox](../ui/src/components/Inbox.tsx) · [End-to-end test](../crates/flow-app/tests/notion_review.rs) · [Example](examples/cli/notion-review.json)

## Phase 4. Write back after approval

**Manual workflow support.** **Settings → Connections → Connect Notion** uses read-only access by default. Turn on **Allow approved Notion writes** while saving a token, and grant Insert content for creates or Update content for updates in Notion. The connection card reports the MiniCoder opt-in and workspace ID. Notion checks its own integration permissions when the request runs.

**Create Notion page** creates a child of a page or an entry in a database's data source. With no saved target it searches the selected connection's workspace for destinations shared with the integration. It proposes a single result directly and asks the user to choose if several are available. **Update Notion page** takes a fixed target and appends literal text or changes an existing title, rich-text or status property, one change per action. Review the target and exact changes in the durable approval wait in Preview or Inbox. Rejection sends no mutation. An edited workflow, changed credential or changed Notion target requires a fresh run and approval. The final GET checks Notion's edit timestamp before the update. Notion's API offers no conditional update, so an edit that lands between that check and the request can still race it.

Before sending, MiniCoder records the action in SQLite. Replaying a create for the same workspace, parent and title returns its existing result even if the content changed. Replaying an identical update returns its existing result. If the result is unknown, a create can be reconciled by finding the visible MiniCoder tracking block under the selected parent. The search is bounded to the first ten candidates. When it cannot resolve the result, MiniCoder reports uncertain delivery and holds the identical action. It never automatically resends an uncertain write. For a deliberate repeat create, use a distinct title, such as one that includes the digest date.

Published runs, saved tests, child workflows, loops, and from-node runs cannot write. A normal saved manual workflow with a durable local profile is required. The [verification recipe](../.agents/skills/verify-minicoder/features/notion-writes.md) runs the Outlook attention digest with synthetic messages, displays the Markdown before asking for approval, and checks both writes and refusals against the loopback Notion stand-in.

## Phase 5. Sign in with Notion for agents (hosted MCP)

`flow-mcp` already connects to streamable-HTTP servers, but its HTTP auth is a static connection secret. To support Notion's hosted server:

1. Add an `oauth` connection kind for MCP servers. Discover the server's authorization metadata, register through a Client ID Metadata Document where supported and dynamic registration otherwise, and keep the registration per issuer. Re-registering orphans earlier grants. Sign in with PKCE (S256) on the loopback port **Connect Outlook** uses, and confirm early that Notion accepts a loopback redirect.
2. Store the refresh token in the keychain. Access tokens last about eight hours and refresh tokens at most 180 days. Every refresh rotates the token. Serialize refreshes per grant, as `mail.rs` does, and save the new token before using it, because replaying a rotated-out token can revoke the whole connection.
3. Add a **Notion** preset in Settings → MCP servers, so `ai.mcp_tools` and `data.mcp_call` can use it. Assume the grant reaches the user's whole workspace. Say so at sign-in, keep write tools behind the agent's `ask_before` list by default, and don't let published routines use this connection until Notion documents a way to narrow the scope.

This is also the route to the REST OAuth flow, if Open decision #4 produces a hosted broker.

**Release check.** Sign in, let an agent search and fetch a page, wait for the access token to expire, and run again without signing in. Revoke access in Notion and verify that the run asks the user to connect Notion again.

## Phase 6 (optional). Ask a model about page text

Build this only if Phase 3's numbers show that rules miss changes people care about, for example when urgency is written in the page body while the fields stay unchanged.

Add an opt-in **Read page text** option. It reads the blocks of pages the rules flagged, up to the 30 latest and only their text, and asks a model **Does this need me?** The model gets its own cost cap, and its picks must quote the page text, using the same checked-pick rules as the Outlook reply check: a quote of at most 200 characters that is really in the page, one pick per page, and page text treated as data. History keeps marks and quotes but never page text. If the check can't run, the digest still goes out and starts with the reason the check was skipped. A pick adds its quote to the page's review item.

**Release check.** With a fixture page whose body says it's urgent while its status is unchanged, the check picks it with a real quote. A pick with a quote that isn't in the page is dropped. A page that tells the model to approve or change anything has no effect. With no key, or over the cap, the digest still goes out with the reason.

## Order and size

| Phase | Size | Needs | Notes |
| --- | --- | --- | --- |
| 1 Read a database | M | — | New connection kind, node, Settings card, test stand-in |
| 2 Catch up | M | 1 | Reuses checkpoints. The daily full pass is the new part. |
| 3 Rules and review items | S–M | 2 | Properties only, no model. Same item model as email Phase 3b. |
| 4 Approved writes | M–L | 3 | First write-back connector. Sets the pattern for Outlook sending. |
| 5 Hosted MCP sign-in | M | — | Generic MCP OAuth, usable beyond Notion |
| 6 Page-text check (optional) | M | 3 | Only if rules miss too much. Reuses the Outlook checked-pick code. |

Phase 5 touches `flow-mcp` and Settings → MCP servers, and Phases 1–3 touch `flow-nodes` and Settings → Connections, so the two can run in parallel.

## How to judge the first releases

For Phase 1, measure the time from creating the integration to opening the first page from a scheduled result. Pasting a token is the riskiest step for adoption, so count how many people drop off at the Connect card. From Phase 3, count useful flags, false alarms and missed changes: they decide whether writes or the agent route comes next, and whether the Phase 6 page-text check is worth building.

## Open questions

1. **Hosted broker.** A broker would allow the one-click REST OAuth page picker instead of a pasted token. It is the same choice as Open decision #4.
2. **Multiple databases per routine.** Phase 1 binds one data source. Linked databases and databases with several data sources may call for one node per source or a list.
3. **Webhooks.** Notion integration webhooks would replace polling, but only once routines can receive public requests.
