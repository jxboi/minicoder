import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.document = new EventTarget();
globalThis.localStorage = { getItem: () => null, setItem: () => {} };

const server = await uiServer();

const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useInbox } = await server.ssrLoadModule("/src/store/inbox.ts");
const { InboxView } = await server.ssrLoadModule("/src/components/Inbox.tsx");

const h = React.createElement;

/** A flagged Notion page's review item (docs/NOTION-CONNECTOR-PLAN.md, Phase 3). */
const item = (raisedAt) => ({
  id: "item-1",
  workflowId: "wf",
  routine: "What needs attention in Notion?",
  nodeId: "notion",
  pageId: "a1111111-0000-4000-8000-000000000004",
  state: "open",
  database: "Customer Feedback",
  title: "Export reports to CSV",
  url: "https://www.notion.so/a1111111000040008000000000000004",
  lastEdited: raisedAt,
  raised: [{ rule: "becomes", text: "Status becomes Urgent", property: "Status", old: "Planned", new: "Urgent", at: raisedAt }],
  raisedAt,
  runId: "run-1",
  openedAt: 0,
  reopened: 0,
});

const page = (pages) => ({ failures: [], replies: [], pages, items: [], total: pages.length });

beforeEach(() =>
  useInbox.setState({
    failures: [],
    replies: [],
    pages: [],
    items: [],
    total: 0,
    next: undefined,
    loaded: false,
    error: null,
    retrying: false,
    loadingMore: false,
    deciding: {},
    drafting: null,
  }),
);

test("Reviewed sends the raise shown and the page leaves the list", async (t) => {
  const shown = item("2026-12-05T08:01:00.000Z");
  useInbox.setState({ pages: [shown], total: 1 });
  const review = t.mock.method(api, "reviewPage", async () => ({ outcome: "now", item: { ...shown, state: "reviewed" } }));
  t.mock.method(api, "inbox", async () => page([]));

  await useInbox.getState().reviewPage(shown);

  assert.deepEqual(review.mock.calls[0].arguments, ["item-1", "2026-12-05T08:01:00.000Z"]);
  assert.deepEqual(useInbox.getState().pages, []);
  assert.equal(useInbox.getState().total, 0);
});

test("A page raised again since it was shown stays, with the newer raise", async (t) => {
  const shown = item("2026-12-05T08:01:00.000Z");
  const newer = { ...item("2026-12-05T09:30:00.000Z"), reopened: 1 };
  useInbox.setState({ pages: [shown], total: 1 });
  t.mock.method(api, "reviewPage", async () => ({ outcome: "newer", item: newer }));
  t.mock.method(api, "inbox", async () => page([newer]));

  await useInbox.getState().reviewPage(shown);

  assert.equal(useInbox.getState().pages.length, 1);
  assert.equal(useInbox.getState().pages[0].raisedAt, "2026-12-05T09:30:00.000Z");
  assert.equal(useInbox.getState().total, 1);
});

test("Inbox shows unavailable error with Retry on failure and recovers on next successful poll (#183)", async (t) => {
  let fail = true;
  t.mock.method(api, "inbox", async () => {
    if (fail) throw "503 Service Unavailable";
    return page([]);
  });

  await useInbox.getState().refresh();
  assert.equal(useInbox.getState().loaded, false);
  assert.equal(useInbox.getState().error, "503 Service Unavailable");

  const unavailableHtml = renderToStaticMarkup(
    h(InboxView, {
      failures: [],
      replies: [],
      pages: [],
      items: [],
      approvals: [],
      inboxTotal: 0,
      loaded: useInbox.getState().loaded,
      error: useInbox.getState().error,
      retrying: useInbox.getState().retrying,
      loadingMore: false,
      onRetry: () => {},
      onLoadMore: () => {},
    }),
  );
  assert.ok(unavailableHtml.includes("Inbox is unavailable."));
  assert.ok(unavailableHtml.includes("503 Service Unavailable"));
  assert.ok(unavailableHtml.includes(">Retry<"));
  assert.ok(!unavailableHtml.includes("Loading…"));

  await useInbox.getState().retry();
  assert.equal(useInbox.getState().error, "503 Service Unavailable");
  assert.equal(useInbox.getState().retrying, false);

  fail = false;
  await useInbox.getState().refresh();
  assert.equal(useInbox.getState().loaded, true);
  assert.equal(useInbox.getState().error, null);

  const recoveredHtml = renderToStaticMarkup(
    h(InboxView, {
      failures: [],
      replies: [],
      pages: [],
      items: [],
      approvals: [],
      inboxTotal: 0,
      loaded: useInbox.getState().loaded,
      error: useInbox.getState().error,
      retrying: false,
      loadingMore: false,
      onRetry: () => {},
      onLoadMore: () => {},
    }),
  );
  assert.ok(recoveredHtml.includes("You&#x27;re all caught up."));
});
