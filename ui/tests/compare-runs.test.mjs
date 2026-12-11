// Run with node --test ui/tests/compare-runs.test.mjs
// Compare runs treats differing failure messages and skip reasons as changed
// outcomes (#174).
import assert from "node:assert/strict";
import { test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
globalThis.localStorage = window.localStorage = { getItem: () => null, setItem: () => {} };

const server = await uiServer();
const { CompareView, nodeOutcomeDiffers } = await server.ssrLoadModule("/src/preview/Compare.tsx");

const h = React.createElement;

function makeRun(id, error, status = "failed") {
  return {
    id,
    workflowId: "wf-1",
    workflow: {
      id: "wf-1",
      name: "Shout",
      nodes: [
        { id: "n1", kind: "trigger.manual", label: "Manual", position: { x: 0, y: 0 }, config: {} },
        { id: "n2", kind: "action.code", label: "Upper-case", position: { x: 0, y: 120 }, config: {} },
      ],
      edges: [],
    },
    status,
    startedAt: 1_700_000_000_000,
    durationMs: 12,
    input: { text: "hello" },
    nodes: {
      n1: { status: "done", outputs: { text: "hello" }, retries: 0, logs: [], tokens: "" },
      n2: { status, error, retries: 0, logs: [], tokens: "" },
    },
  };
}

test("nodeOutcomeDiffers detects differing node failure messages and skip reasons (#174)", () => {
  const errA = { status: "failed", error: "First says please check the name", retries: 0, logs: [], tokens: "" };
  const errB = { status: "failed", error: "Second says please check the date", retries: 0, logs: [], tokens: "" };
  assert.equal(nodeOutcomeDiffers(errA, errB), true);
  assert.equal(nodeOutcomeDiffers(errA, { ...errA }), false);

  const skipA = { status: "skipped", reason: "Condition false", retries: 0, logs: [], tokens: "" };
  const skipB = { status: "skipped", reason: "Upstream failed", retries: 0, logs: [], tokens: "" };
  assert.equal(nodeOutcomeDiffers(skipA, skipB), true);
  assert.equal(nodeOutcomeDiffers(skipA, { ...skipA }), false);
});

test("CompareView does not claim Same outcome everywhere when failed runs have different error messages (#174)", () => {
  const runA = makeRun("r-1", "First says please check the name");
  const runB = makeRun("r-2", "Second says please check the date");
  const html = renderToStaticMarkup(h(CompareView, { runs: [runA, runB], catalog: {}, onClose: () => {} }));

  assert.ok(!html.includes("Same outcome everywhere"));
  assert.ok(html.includes("1 node differs"));
  assert.ok(html.includes('data-changed="true"'));
  assert.ok(html.includes("First says please check the name"));
  assert.ok(html.includes("Second says please check the date"));

  const sameHtml = renderToStaticMarkup(
    h(CompareView, {
      runs: [runA, makeRun("r-3", "First says please check the name")],
      catalog: {},
      onClose: () => {},
    }),
  );
  assert.ok(sameHtml.includes("Same outcome everywhere"));
  assert.ok(!sameHtml.includes('data-changed="true"'));
});

test("CompareView prints a matching input once and a changed input per run (#333)", () => {
  const runA = { ...makeRun("r-1", "same"), input: { message: "hello", city: "Lisbon", count: 3 } };
  const runB = { ...makeRun("r-2", "same"), input: { message: "hi", city: "Lisbon", count: 3 } };
  const html = renderToStaticMarkup(h(CompareView, { runs: [runA, runB], catalog: {}, onClose: () => {} }));

  assert.equal(html.split(">Lisbon<").length - 1, 1);
  assert.equal(html.split(">3<").length - 1, 1);
  assert.equal(html.split('class="compare-shared').length - 1, 2);
  assert.ok(html.includes(">hello<"));
  assert.ok(html.includes(">hi<"));
});
