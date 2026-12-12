// Run with node --test ui/tests/feedback-327-351.test.mjs
// Feedback fixes #327–#330 and #349–#351.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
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
const { CompareView } = await server.ssrLoadModule("/src/preview/Compare.tsx");
const { eventMatches, eventChoiceLabel } = await server.ssrLoadModule("/src/lib/events.ts");
const { TryConfirmationView, RecordDetailView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const h = React.createElement;

test("#328 Compare leads with the changed step; the unchanged ones wait behind one disclosure", () => {
  const nodes = Array.from({ length: 12 }, (_, i) => ({
    id: `n${i}`, kind: "action.code", label: `Step ${i + 1}`, position: { x: 0, y: i * 100 }, config: {},
  }));
  const run = (id, last) => ({
    id, workflowId: "wf", workflow: { id: "wf", name: "Long", nodes, edges: [] },
    status: "succeeded", startedAt: 1_700_000_000_000, durationMs: 5, input: { text: "same" },
    nodes: Object.fromEntries(nodes.map((n, i) => [n.id, {
      status: "done", outputs: { v: i === 11 ? last : i }, retries: 0, logs: [], tokens: "",
    }])),
  });
  const html = renderToStaticMarkup(h(CompareView, { runs: [run("a", "Old title"), run("b", "New title")], catalog: {}, onClose() {} }));
  assert.match(html, /1 node differs/);
  assert.match(html, /Show 11 matching steps/);
  assert.match(html, /aria-expanded="false"/);
  assert.ok(html.includes("Step 12"));
  for (let i = 1; i <= 11; i++) assert.ok(!html.includes(`>Step ${i}<`), `Step ${i} is folded`);

  // Nothing differs: the steps fold too (#404), behind the same disclosure.
  const same = renderToStaticMarkup(h(CompareView, { runs: [run("a", "x"), run("b", "x")], catalog: {}, onClose() {} }));
  assert.match(same, /Show all 12 matching steps/);
  assert.ok(!same.includes(">Step 1<") && !same.includes(">Step 12<"));
});

test("#330 event search matches names and displayed dates, word by word", () => {
  const events = Array.from({ length: 24 }, (_, i) => {
    const day = i + 1;
    const startsAt = Date.UTC(2027, 1, day, 2, 0);
    return {
      id: `ev-${day}`, name: "Orchard workshop", startsAt, endsAt: startsAt + 7_200_000,
      timeZone: "Asia/Singapore", allDay: false, closed: false, open: true, seatsLeft: 5,
    };
  });
  const hits = events.filter((e) => eventMatches(e, "24 Feb"));
  assert.deepEqual(hits.map((e) => e.id), ["ev-24"]);
  assert.equal(events.filter((e) => eventMatches(e, "orchard")).length, 24);
  assert.match(eventChoiceLabel(events[23]), /Orchard workshop · .*24 Feb 2027.*GMT\+8/);
  assert.match(eventChoiceLabel({ ...events[0], seatsLeft: 0 }), / · Full$/);
  assert.match(eventChoiceLabel({ ...events[0], closed: true }), / · Closed$/);
});

const practice = {
  message: "Thank you for joining the waitlist",
  record: {
    id: "rec-1", appId: "app-1", revision: 1, values: { name: "Maya Sample" }, source: "practice", sourceRun: null,
    confirmation: "WAIT-1", eventId: null, seats: 0, status: null, createdAt: Date.now(),
  },
};

test("#350 the practice result says when a workflow may answer live guests instead", () => {
  const plain = renderToStaticMarkup(h(TryConfirmationView, { done: practice, onViewRecord() {}, onAgain() {} }));
  assert.match(plain, /Below is what guests see:/);

  const waiting = renderToStaticMarkup(
    h(TryConfirmationView, { done: practice, workflowAnswers: true, onViewRecord() {}, onAgain() {}, onOpenShare() {} }),
  );
  assert.doesNotMatch(waiting, /Below is what guests see/);
  assert.match(waiting, /the form&#x27;s confirmation/);
  assert.match(waiting, /may see its result/);
  assert.match(waiting, /data-try-open-share/);
  // The practice-record receipt stays.
  assert.match(waiting, /View practice record/);
});

test("#327 View submission shows every line of a long answer", () => {
  const long = Array.from({ length: 25 }, (_, i) => `Line ${i + 1}`).join("\n");
  const html = renderToStaticMarkup(
    h(RecordDetailView, {
      record: { ...practice.record, source: "page", values: { name: "Avery Test", feedback: long } },
      fields: [{ name: "name", label: "Name" }, { name: "feedback", label: "Feedback" }],
      eventName: () => null,
      onClose() {},
    }),
  );
  assert.match(html, /role="dialog"/);
  assert.match(html, /aria-label="Close submission"/);
  assert.ok(html.includes("Line 1\n") && html.includes("Line 25"));
});

test("#349 the approval example reviews a note and says it posts nothing", () => {
  const wf = JSON.parse(readFileSync(new URL("../../docs/examples/cli/approve.json", import.meta.url), "utf8"));
  assert.equal(wf.name, "Review a note");
  assert.match(wf.description, /doesn't post the note anywhere/);
  const show = wf.nodes.find((n) => n.kind === "output.display");
  assert.equal(show.config.title, "Approved note");
  assert.ok(!JSON.stringify(wf).includes("Published"));
});

test("#351 the Events intro promises no waitlist", () => {
  const src = readFileSync(new URL("../src/components/Events.tsx", import.meta.url), "utf8");
  assert.ok(!src.includes("so you can tell them"));
  assert.ok(src.includes("can stop accepting sign-ups"));
});
