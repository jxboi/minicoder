// Run with node --test ui/tests/approval-choice-emphasis-272.test.mjs
// #272: order alone never makes an approval choice primary.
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
const { primaryWaitOption } = await server.ssrLoadModule("/src/preview/NotionDestinationChoices.tsx");
const { WaitCardView } = await server.ssrLoadModule("/src/preview/Waits.tsx");
const { ApprovalRowView } = await server.ssrLoadModule("/src/components/Inbox.tsx");

const h = React.createElement;
const wait = (options) => ({
  workflowId: "wf-1",
  runId: "run-1",
  wait: { key: "ask", node: "ask", kind: "approval", message: "Publish this note?", options, since: Date.now() },
});

/** Each rendered choice button's class list, by choice. */
function buttons(html) {
  const out = {};
  for (const m of html.matchAll(/<button class="([^"]*)"[^>]*data-choice="([^"]*)"[^>]*>(.*?)<\/button>/g)) {
    out[m[2]] = { cls: m[1], check: m[3].includes("<svg") };
  }
  return out;
}
const inbox = (options) =>
  buttons(renderToStaticMarkup(h(ApprovalRowView, { w: wait(options), workflow: "Demo", busy: false, onOpenRun() {}, onAnswer() {} })));
const preview = (options) =>
  buttons(
    renderToStaticMarkup(
      h(WaitCardView, { w: wait(options), busy: false, since: "now", number: 1, isShown: true, onOpenRun() {}, onAnswer() {} }),
    ),
  );

test("primaryWaitOption picks Approve wherever it sits, and nothing else", () => {
  assert.equal(primaryWaitOption(["Approve", "Reject"]), "Approve");
  assert.equal(primaryWaitOption(["Reject", "Approve"]), "Approve");
  assert.equal(primaryWaitOption(["Approve and publish", "Hold"]), "Approve and publish");
  assert.equal(primaryWaitOption(["Reject", "Hold"]), undefined);
  assert.equal(primaryWaitOption(["Ship it", "Hold"]), undefined);
});

for (const options of [["Approve", "Reject"], ["Reject", "Approve"]]) {
  test(`Inbox and Preview emphasise Approve, never Reject: ${options.join(", ")}`, () => {
    const i = inbox(options);
    assert.match(i.Approve.cls, /label-approve/);
    assert.equal(i.Approve.check, true);
    assert.doesNotMatch(i.Reject.cls, /label-approve/);
    assert.equal(i.Reject.check, false);

    const p = preview(options);
    assert.match(p.Approve.cls, /btn-primary/);
    assert.doesNotMatch(p.Reject.cls, /btn-primary/);
  });
}

for (const options of [["Ship it", "Hold"], ["Hold", "Ship it"], ["Now", "Later", "Never"]]) {
  test(`custom choices are neutral and equally prominent: ${options.join(", ")}`, () => {
    const i = inbox(options);
    assert.deepEqual(Object.keys(i).sort(), [...options].sort());
    for (const o of options) {
      assert.match(i[o].cls, /\blabel-choice\b/);
      assert.equal(i[o].check, false);
    }
    const p = preview(options);
    for (const o of options) assert.doesNotMatch(p[o].cls, /btn-primary/);
  });
}

test("Inbox keeps configured order and puts Approve last", () => {
  assert.deepEqual(Object.keys(inbox(["Hold", "Ship it"])), ["Hold", "Ship it"]);
  assert.deepEqual(Object.keys(inbox(["Now", "Later", "Never"])), ["Now", "Later", "Never"]);
  assert.deepEqual(Object.keys(inbox(["Approve", "Reject"])), ["Reject", "Approve"]);
  assert.deepEqual(Object.keys(inbox(["Reject", "Approve"])), ["Reject", "Approve"]);
  assert.deepEqual(Object.keys(inbox(["Approve", "Hold", "Reject"])), ["Hold", "Reject", "Approve"]);
});
