// #404: when two runs match at every step, Compare folds the steps behind
// the same "Show N matching steps" disclosure as a partly changed pair,
// and keeps differing inputs and run details in view.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
const storage = new Map();
globalThis.localStorage = window.localStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v) };

const server = await uiServer();
after(() => server.close());
const { CompareView } = await server.ssrLoadModule("/src/preview/Compare.tsx");
const h = React.createElement;

const nodes = [
  { id: "n1", kind: "trigger.manual", label: "Manual", position: { x: 0, y: 0 }, config: {} },
  { id: "n2", kind: "action.code", label: "Upper-case", position: { x: 0, y: 120 }, config: {} },
  { id: "n3", kind: "action.log", label: "Print it", position: { x: 0, y: 240 }, config: {} },
];
const run = (id, input, outputs = (i) => ({ v: i })) => ({
  id, workflowId: "wf", workflow: { id: "wf", name: "Shout", nodes, edges: [] },
  status: "succeeded", startedAt: 1_700_000_000_000, durationMs: 12, input,
  nodes: Object.fromEntries(nodes.map((n, i) => [n.id, { status: "done", outputs: outputs(i), retries: 0, logs: [], tokens: "" }])),
});
const render = (a, b) => renderToStaticMarkup(h(CompareView, { runs: [a, b], catalog: {}, onClose() {} }));

test("#404 identical runs fold every step behind Show all N matching steps", () => {
  const html = render(run("a", { text: "hi" }), run("b", { text: "hi" }));
  assert.match(html, /Same outcome everywhere/);
  assert.match(html, /Show all 3 matching steps/);
  assert.match(html, /aria-expanded="false"/);
  for (const name of ["Manual", "Upper-case", "Print it"]) assert.ok(!html.includes(`>${name}<`), `${name} is folded`);
  // Run-level details stay visible.
  assert.match(html, />Earlier</);
  assert.match(html, />Later</);
});

test("#404 differing inputs stay in view when every step matches", () => {
  const html = render(run("a", { text: "hi" }), run("b", { text: "hello" }));
  assert.match(html, /Same outcome everywhere · inputs differ/);
  assert.ok(html.includes("hello"));
  assert.match(html, /Show all 3 matching steps/);
});

test("#404 a partly changed pair still leads with the change and counts the rest", () => {
  const html = render(run("a", { text: "hi" }), run("b", { text: "hi" }, (i) => ({ v: i === 2 ? "new" : i })));
  assert.match(html, /1 node differs/);
  assert.match(html, /Show 2 matching steps/);
  assert.ok(html.includes("Print it"));
});

test("#404 a one-step workflow says step, not steps", () => {
  const one = { ...run("a", {}), workflow: { id: "wf", name: "One", nodes: [nodes[0]], edges: [] } };
  const html = render(one, { ...one, id: "b" });
  assert.match(html, /Show 1 matching step</);
});
