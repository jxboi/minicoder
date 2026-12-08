import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.document = new EventTarget();
globalThis.localStorage = { getItem: () => null, setItem: () => {} };

const server = await uiServer();

const { useInbox } = await server.ssrLoadModule("/src/store/inbox.ts");
const { InboxView } = await server.ssrLoadModule("/src/components/Inbox.tsx");

const h = React.createElement;

/** A conversation that may need a reply (docs/EMAIL-CONNECTOR-PLAN.md, Phase 3b). */
const reply = {
  id: "item-1",
  workflowId: "wf",
  routine: "Customer Support replies",
  nodeId: "mail",
  conversationId: "conv-acme",
  state: "open",
  messageId: "m-acme",
  received: "2026-12-08T08:00:00Z",
  subject: "Will the export fix ship before Friday?",
  fromName: "Priya Shah",
  fromAddress: "priya@acme.example.test",
  question: "Acme asks whether the export fix ships before Friday.",
  quote: "will the export fix ship before Friday?",
  runId: "run-1",
  openedAt: 0,
  reopened: 0,
  draftSavedAt: 1,
  emailState: "proposed",
};

/** Its proposed email (Phase 5). */
const email = (state, extra = {}) => ({
  id: "email-1",
  key: "reply:item-1:m-acme",
  connection: "conn-1",
  account: "sam@support.example.test",
  kind: "reply",
  replyTo: "m-acme",
  recipients: [{ name: "Priya Shah", address: "priya@acme.example.test" }],
  subject: "Re: Will the export fix ship before Friday?",
  body: "Hi Priya,\n\nYes: it ships <b>Thursday</b>.",
  source: "reply_item",
  sourceId: "item-1",
  state,
  approval: "abc",
  expiresAt: Date.now() + 23 * 3_600_000,
  attempts: 0,
  createdAt: 1,
  updatedAt: 2,
  ...extra,
});

const view = (replies, emails) =>
  renderToStaticMarkup(
    h(InboxView, {
      failures: [],
      replies,
      pages: [],
      emails,
      items: [],
      approvals: [],
      inboxTotal: replies.length + emails.length,
      loaded: true,
      error: null,
      retrying: false,
      loadingMore: false,
      onRetry: () => {},
      onLoadMore: () => {},
    }),
  );

beforeEach(() => useInbox.setState({ replies: [], emails: [], drafting: null, deciding: {} }));

test("A proposal shows what's sent together, on its reply, with Approve and send", () => {
  const html = view([reply], [email("proposed")]);
  assert.ok(html.includes("Waiting for approval"));
  assert.ok(html.includes("Waiting for your approval"));
  for (const part of ["sam@support.example.test", "priya@acme.example.test", "Re: Will the export fix ship before Friday?", "approval expires in 23 hours"])
    assert.ok(html.includes(part), part);
  // The text is shown as text, never as markup.
  assert.ok(html.includes("it ships &lt;b&gt;Thursday&lt;/b&gt;."));
  assert.ok(html.includes("Reject</button>") && html.includes("Approve and send"));
  // Shown once, on its item, not again as a row of its own.
  assert.equal(html.split(">Waiting for your approval<").length, 2);
});

test("An uncertain send offers Check Sent Items and Send again, never Approve", () => {
  const html = view(
    [],
    [email("uncertain", { attempts: 1, outcome: "MiniCoder stopped before Outlook answered. Check Sent Items before sending it again." })],
  );
  assert.ok(html.includes("May not have been sent"));
  assert.ok(html.includes("Check Sent Items"));
  assert.ok(html.includes("Open Sent Items"));
  assert.ok(html.includes("Send again"));
  assert.ok(!html.includes("Approve and send"));
  // Its item has left the list, so it has a row of its own.
  assert.ok(html.includes("Reply to Priya Shah"));
});

test("A sent reply leaves the list and its item says so", () => {
  useInbox.setState({ replies: [reply], emails: [email("proposed")] });
  useInbox.getState().putEmail(email("accepted", { attempts: 1, providerStatus: 202 }));
  assert.deepEqual(useInbox.getState().emails, []);
  assert.equal(useInbox.getState().replies[0].emailState, "accepted");
  const html = view(useInbox.getState().replies, []);
  assert.ok(html.includes("Reply sent"));
});
