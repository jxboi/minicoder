// Run with node --test ui/tests/simplify-337-346.test.mjs
// Duplicate UI removed by the simplification issues #337–#346.
import assert from "node:assert/strict";
import { test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};

const server = await uiServer();
const { EventSummary, EventLinkedFormsView } = await server.ssrLoadModule("/src/components/Events.tsx");
const { HistoryRowView } = await server.ssrLoadModule("/src/preview/History.tsx");
const { TestRowView } = await server.ssrLoadModule("/src/preview/Tests.tsx");
const h = React.createElement;

function event(over) {
  return {
    id: "ev-1", name: "Clay night", description: "", location: "",
    starts: "2027-01-10T10:00", ends: "2027-01-10T12:00", timeZone: "UTC", allDay: false,
    startsAt: 1799575200000, endsAt: 1799582400000,
    quota: 1, seatsBy: null, opens: null, closes: null, opensAt: null, closesAt: null,
    closed: false, seatsTaken: 1, seatsLeft: 0, open: true, records: 1, createdAt: 0, updatedAt: 0,
    ...over,
  };
}
const app = (id, name, published) => ({ id, name, slug: id, published });
const count = (appId, appName, n) => ({ appId, appName, records: n, confirmed: n, seats: n, noSeats: 0, closed: 0 });

test("#346 a full event says 0 seats left once; others keep the Left tile", () => {
  const render = (e) =>
    renderToStaticMarkup(h(EventSummary, { event: e, appsState: { status: "loading" }, onCreateForm() {}, onOpenApp() {} }));
  const full = render(event());
  assert.match(full, /Full · 0 seats left/);
  assert.doesNotMatch(full, /data-seats-left/);
  const open = render(event({ quota: 3, seatsLeft: 2 }));
  assert.match(open, /data-seats-left[^>]*><span[^>]*>Left<\/span><span[^>]*>2</);
  assert.match(render(event({ quota: null, seatsLeft: null })), /No limit/);
});

test("#337 one row per linked form: open action, state and seat counts together", () => {
  const html = renderToStaticMarkup(
    h(EventLinkedFormsView, {
      appsState: "ready",
      linkedApps: [app("a1", "Clay sign-up", true), app("a2", "Clay waitlist", false)],
      counts: [count("a1", "Clay sign-up", 1), count("gone", "", 2)],
      onCreateForm() {},
      onOpenApp() {},
    }),
  );
  // One table, no separate list of form buttons.
  assert.equal(html.match(/<table/g)?.length, 1);
  assert.match(html, /data-event-form-row="a1".*data-open-linked-form="a1".*Clay sign-up.*Published.*<td>1<\/td>/s);
  // A linked form with no records still has its row, with zero counts.
  assert.match(html, /data-event-form-row="a2".*Clay waitlist.*Draft.*<td>0<\/td>/s);
  // A deleted form keeps its historical count and isn't actionable.
  assert.match(html, /data-event-form-row="gone" data-former-form="true">.*Deleted mini app.*<td>2<\/td>/s);
  assert.doesNotMatch(html, /data-open-linked-form="gone"/);
  // Create and Link stay.
  assert.match(html, /Create sign-up form/);

  // Counts that failed to load aren't shown as zero.
  const failed = renderToStaticMarkup(
    h(EventLinkedFormsView, {
      appsState: "ready",
      linkedApps: [app("a1", "Clay sign-up", true)],
      counts: "error",
      onCreateForm() {},
      onOpenApp() {},
    }),
  );
  assert.doesNotMatch(failed, /<td>0<\/td>/);
  assert.match(failed, /<td class="text-subtle">–<\/td>/);
});

test("#343 the open run has no row Replay; other rows keep it", () => {
  const run = {
    id: "run-1", workflowId: "wf", status: "succeeded", startedAt: Date.now(), durationMs: 5, tokens: 0,
    input: { name: "Avery" }, error: null, fromNode: null, trigger: null,
  };
  const row = (opened) =>
    renderToStaticMarkup(
      h(HistoryRowView, {
        run, number: 1, when: "now", opened, picked: false, confirming: false,
        onOpen() {}, onTogglePick() {}, onReplay() {}, onStartConfirm() {}, onCancelConfirm() {}, onDelete() {},
      }),
    );
  assert.match(row(false), /title="Replay with the same input"/);
  assert.doesNotMatch(row(true), /Replay with the same input/);
  assert.match(row(true), /Delete this run/);
});

test("#342 the only test has no row Run button", () => {
  const t = {
    id: "t1", workflowId: "w", name: "Shout reply", triggerNode: "start", input: {},
    redacted: [], expectations: [], deletedNodes: [], sourceRunId: null,
  };
  const props = { test: t, result: undefined, running: false, show: false, detailId: "d", label: () => "Start", onToggle() {}, onEdit() {}, onDelete() {} };
  assert.match(renderToStaticMarkup(h(TestRowView, { ...props, onRun() {} })), /Run this test/);
  assert.doesNotMatch(renderToStaticMarkup(h(TestRowView, props)), /Run this test/);
});
