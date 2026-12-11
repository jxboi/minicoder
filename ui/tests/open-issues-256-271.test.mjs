// Run with node --test ui/tests/open-issues-256-271.test.mjs
// Covers feedback fixes #256–#271.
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

const { datePresetOf, datePresetRange, localDay } = await server.ssrLoadModule("/src/lib/local-date-range.ts");
const { DatePresetSelect } = await server.ssrLoadModule("/src/components/DateFilters.tsx");
const { liveStartText, LiveFormLinksView } = await server.ssrLoadModule("/src/components/Routine.tsx");
const { OutputsEmptyView } = await server.ssrLoadModule("/src/preview/Outputs.tsx");
const { actualAsExpected, TestRowView } = await server.ssrLoadModule("/src/preview/Tests.tsx");
const { EditTestView } = await server.ssrLoadModule("/src/preview/SaveTest.tsx");
const { draftStepChange, EditStepView } = await server.ssrLoadModule("/src/preview/Trace.tsx");
const { duplicateEventDraft, useEvents, NEW_EVENT_KEY } = await server.ssrLoadModule("/src/store/events.ts");
const { DuplicateNoteView } = await server.ssrLoadModule("/src/components/Events.tsx");
const { decisionWord, useWaits } = await server.ssrLoadModule("/src/store/waits.ts");
const { DecisionReceiptsView } = await server.ssrLoadModule("/src/components/Inbox.tsx");
const { shareReachability, ShareReachabilityView } = await server.ssrLoadModule("/src/components/MiniAppShare.tsx");
const { useTests } = await server.ssrLoadModule("/src/store/tests.ts");

const h = React.createElement;

test("#264 Today and Last 7 days presets use local calendar days", () => {
  const now = new Date(2026, 11, 9, 15, 30);
  assert.deepEqual(datePresetRange("today", now), { from: "2026-12-09", to: "2026-12-09" });
  assert.deepEqual(datePresetRange("last7", now), { from: "2026-12-03", to: "2026-12-09" });
  // Across a month boundary.
  assert.deepEqual(datePresetRange("last7", new Date(2026, 2, 2)), { from: "2026-02-24", to: "2026-03-02" });
  assert.equal(datePresetOf("", "", now), "any");
  assert.equal(datePresetOf("2026-12-09", "2026-12-09", now), "today");
  assert.equal(datePresetOf("2026-12-03", "2026-12-09", now), "last7");
  assert.equal(datePresetOf("2026-12-01", "2026-12-09", now), "custom");

  const today = localDay(new Date());
  const html = renderToStaticMarkup(h(DatePresetSelect, { from: today, to: today, onRangeChange: () => {} }));
  assert.ok(html.includes('aria-label="Date preset"'));
  assert.ok(html.includes(">Today<") && html.includes(">Last 7 days<") && html.includes(">Custom<"));
  assert.match(html, /<option value="today" selected="">/);
});

test("#267 no-result copy says to click a step or add a Display step", () => {
  const html = renderToStaticMarkup(h(OutputsEmptyView, { emptyWorkflow: false, busy: false, onOpenEditor() {}, onTrySample() {} }));
  assert.ok(html.includes("No results are shown here yet"));
  assert.ok(html.includes("Click a step to see what it produced. To show a result here every time, add a Display step in the editor."));
  assert.ok(!html.includes("No Display nodes"));
});

test("#268 a live workflow with no schedule says what starts it", () => {
  const hook = { url: "http://127.0.0.1:8787/hooks/echo" };
  assert.equal(liveStartText({ webhooks: [hook], forms: [] }), "When this link receives a request");
  assert.equal(liveStartText({ webhooks: [hook, hook], forms: [] }), "When one of these links receives a request");
  assert.equal(liveStartText({ webhooks: [], forms: ["http://127.0.0.1:8787/forms/a"] }), "When a guest submits its form");
  assert.equal(liveStartText({ webhooks: [], forms: [] }), "When its trigger fires");
});

test("#258 Use actual as expected only for plain, fresh mismatches", () => {
  const shown = { kind: "shown", node: "n1", title: "Out", value: "AVERY!" };
  // A Display check's expected and actual are what was shown: { title, value }.
  const failed = {
    expectation: shown, nodeLabel: "Shout", passed: false, nodeDeleted: false,
    expected: { title: "Out", value: "AVERY!" }, actual: { title: "Out", value: "AVERY!!" }, message: "",
  };
  assert.deepEqual(actualAsExpected(failed), { ...shown, value: "AVERY!!" });
  assert.equal(actualAsExpected({ ...failed, passed: true }), null);
  assert.equal(actualAsExpected(failed, "Couldn't run"), null);
  assert.equal(actualAsExpected({ ...failed, actual: null }), null);
  assert.equal(actualAsExpected({ ...failed, nodeDeleted: true }), null);
  assert.equal(actualAsExpected({ ...failed, expected: { title: "Out", value: "[redacted]" } }), null);
  assert.equal(actualAsExpected({ ...failed, actual: { title: "Out", value: { name: "[redacted]" } } }), null);
  assert.equal(actualAsExpected({ ...failed, actual: "not a display" }), null);
  const branch = { kind: "branch", node: "if", port: "true" };
  assert.deepEqual(actualAsExpected({ ...failed, expectation: branch, expected: "true", actual: "false" }), { ...branch, port: "false" });

  const test = {
    id: "t1", workflowId: "w", name: "Shout reply", triggerNode: "start", input: { text: "avery" },
    redacted: [], expectations: [shown], deletedNodes: [], sourceRunId: null,
  };
  const row = renderToStaticMarkup(h(TestRowView, {
    test, result: { testId: "t1", name: "Shout reply", passed: false, error: null, assertions: [failed] },
    running: false, show: true, detailId: "d", label: () => "Shout",
    onToggle() {}, onRun() {}, onEdit() {}, onUseActual() {}, onDelete() {},
  }));
  assert.ok(row.includes("data-use-actual") && row.includes("Use actual as expected"));

  // The edit review is prefilled and shows old → new; other checks stay.
  const other = { kind: "branch", node: "if", port: "true" };
  const html = renderToStaticMarkup(h(EditTestView, {
    test: { ...test, expectations: [shown, other] },
    preset: { ...shown, value: "AVERY!!" },
    running: false, label: (id) => (id === "n1" ? "Shout" : "If"), portsForNode: () => ["true", "false"],
    onClose() {}, onSave: async () => true,
  }));
  assert.ok(html.includes("data-use-actual-note"));
  assert.match(html, /Check “Shout”:.*AVERY!.*→.*AVERY!!/s);
  assert.ok(!html.includes("Check “If”"));
  assert.ok(html.includes("Save &amp; run test"));
});

test("#257 Review failed test focuses the named test with the check's results", async () => {
  useTests.setState({ byWorkflow: { w: [] }, reports: {}, focusTest: null });
  const report = { workflowId: "w", passed: 0, failed: 1, cases: [{ testId: "t1", name: "Echo production reply", passed: false, error: null, assertions: [] }] };
  await useTests.getState().reviewFailed("w", report, "t1");
  assert.equal(useTests.getState().focusTest, "t1");
  assert.equal(useTests.getState().reports.w.failed, 1);
  assert.equal(typeof useTests.getState().reports.w.snapshot, "string");
});

test("#256 Edit this step explains changed and removed steps", () => {
  const ran = { kind: "script", label: "Upper-case", config: { code: "a" } };
  assert.equal(draftStepChange(ran, { ...ran }), null);
  assert.equal(draftStepChange(ran, { ...ran, config: { code: "b" } }), "changed");
  assert.equal(draftStepChange(ran, undefined), "removed");
  const same = renderToStaticMarkup(h(EditStepView, { change: null, onEdit() {} }));
  assert.ok(same.includes("Edit this step") && !same.includes("disabled"));
  const changed = renderToStaticMarkup(h(EditStepView, { change: "changed", onEdit() {} }));
  assert.ok(changed.includes("changed after this run"));
  const removed = renderToStaticMarkup(h(EditStepView, { change: "removed", onEdit() {} }));
  assert.ok(!removed.includes("Edit this step") && removed.includes("removed from the workflow"));
});

test("#261 Duplicate event copies reusable details into an unsaved draft only", () => {
  const source = {
    id: "e1", name: "Volunteer orientation", description: "Bring ID", location: "Room 2",
    starts: "2026-12-16T19:00", ends: "2026-12-16T21:00", timeZone: "Asia/Singapore", allDay: false,
    quota: 24, seatsBy: null, opens: null, closes: null, closed: true, records: 7, seatsUsed: 7, seatsLeft: 17,
  };
  const draft = duplicateEventDraft(source);
  assert.equal(draft.id, null);
  assert.equal(draft.name, "Volunteer orientation (copy)");
  assert.equal(draft.closed, false);
  assert.equal(draft.quota, 24);
  assert.equal(draft.location, "Room 2");
  assert.ok(!("records" in draft) && !("seatsUsed" in draft));

  useEvents.setState({ list: [source], drafts: {}, selectedId: "e1", creatingNew: false, duplicatedFrom: null });
  useEvents.getState().duplicate("e1");
  const s = useEvents.getState();
  assert.equal(s.creatingNew, true);
  assert.equal(s.duplicatedFrom.name, "Volunteer orientation");
  assert.equal(s.drafts[NEW_EVENT_KEY].name, "Volunteer orientation (copy)");
  assert.equal(s.list[0].closed, true, "the source is untouched");
  useEvents.getState().discard();
  assert.equal(useEvents.getState().duplicatedFrom, null);
  assert.ok(renderToStaticMarkup(h(DuplicateNoteView, { source: "Volunteer orientation" })).includes("weren&#x27;t copied"));
});

test("#263 Inbox keeps a decision receipt with a link to the exact run", () => {
  assert.equal(decisionWord("Approve", ["Approve", "Reject"]), "Approved");
  assert.equal(decisionWord("Reject", ["Approve", "Reject"]), "Rejected");
  assert.equal(decisionWord("Later", ["Now", "Later", "Never"]), "Chose “Later”");
  useWaits.setState({ receipts: [] });
  useWaits.getState().addReceipt({ runId: "r1", workflow: "Publish note", decision: "Approved" });
  const [r] = useWaits.getState().receipts;
  const html = renderToStaticMarkup(h(DecisionReceiptsView, { receipts: [r], onViewRun() {}, onDismiss() {} }));
  assert.ok(html.includes("Approved") && html.includes("Publish note"));
  assert.ok(html.includes('data-view-run="r1"') && html.includes("View run"));
  assert.ok(html.includes("The run&#x27;s own outcome shows in the run."));
  useWaits.getState().dismissReceipt(r.id);
  assert.equal(useWaits.getState().receipts.length, 0);
});

test("#259 published form links offer Test link", () => {
  const html = renderToStaticMarkup(h(LiveFormLinksView, {
    forms: ["http://127.0.0.1:8787/forms/w/signup"], paused: false, onTestLink: async () => ({ ok: true, status: 200, message: "ok" }),
  }));
  assert.ok(html.includes("data-test-form-link") && html.includes("Test link"));
  assert.ok(html.includes("This computer only"));
});

test("#260 Share says whether the page is reachable and links to the setting", () => {
  assert.equal(shareReachability({ published: true, publishedWebhooks: false, runnerOnline: true }), "blocked");
  assert.equal(shareReachability({ published: false, publishedWebhooks: false, runnerOnline: true }), "off");
  assert.equal(shareReachability({ published: true, publishedWebhooks: true, runnerOnline: false }), "starting");
  assert.equal(shareReachability({ published: true, publishedWebhooks: true, runnerOnline: true }), "ready");
  const blocked = renderToStaticMarkup(h(ShareReachabilityView, { state: "blocked", onOpenSettings() {} }));
  assert.ok(blocked.includes("Not reachable yet.") && blocked.includes("Open published-page settings"));
  assert.ok(blocked.includes("both published forms and webhooks"));
  const ready = renderToStaticMarkup(h(ShareReachabilityView, { state: "ready", onOpenSettings() {} }));
  assert.ok(ready.includes("Ready to open on this computer"));
  assert.ok(!ready.includes("Open published-page settings"));
});
