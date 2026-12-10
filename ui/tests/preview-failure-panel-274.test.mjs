// Run with node --test ui/tests/preview-failure-panel-274.test.mjs
// #274: a failed run says which step failed, in full, ahead of the empty state.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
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
const { RunFailureView, failedStepOf, runFailureOf } = await server.ssrLoadModule("/src/preview/Outputs.tsx");
const h = React.createElement;

const long =
  "HTTP request failed: GET https://api.example.test/v1/orders?status=open returned 503 Service Unavailable after 3 retries";
const graph = {
  nodes: [
    { id: "start", kind: "trigger.manual", label: "Start", config: {} },
    { id: "fetch", kind: "http.request", label: "Fetch orders", config: {} },
  ],
  edges: [],
};

test("failedStepOf picks the first failed step and its error", () => {
  const step = failedStepOf(graph, {
    start: { status: "done", startedMs: 0 },
    fetch: { status: "failed", error: long, startedMs: 5 },
  });
  assert.deepEqual(step, { id: "fetch", name: "Fetch orders", error: long, exists: true });
  assert.equal(failedStepOf(graph, { start: { status: "done" } }), null);
});

test("RunFailureView leads with the step and shows the whole message", () => {
  const html = renderToStaticMarkup(
    h(RunFailureView, { step: "Fetch orders", message: long, onShowStep() {}, onEditStep() {} }),
  );
  assert.match(html, /role="alert"/);
  assert.match(html, /data-run-failure-step="true">.*?<span[^>]*>“Fetch orders” failed<\/span>/);
  assert.ok(html.includes(long.replace(/&/g, "&amp;")), "full message, not truncated");
  assert.doesNotMatch(html, /\btruncate\b/);
  assert.match(html, /Show step details/);
  assert.match(html, /Edit this step/);
  const generic = renderToStaticMarkup(h(RunFailureView, { step: null, message: "boom" }));
  assert.match(generic, /The run failed/);
  assert.doesNotMatch(generic, /Show step details/);
});

test("runFailureOf names the failed step, prefers its error, and only for failed runs", () => {
  const nodeRuns = { start: { status: "done", startedMs: 0 }, fetch: { status: "failed", error: long, startedMs: 5 } };
  const f = runFailureOf({ status: "failed", error: `Fetch orders: ${long}` }, graph, nodeRuns, ["start", "fetch"]);
  assert.equal(f.step.name, "Fetch orders");
  assert.equal(f.message, long);
  assert.equal(f.inDraft, true);
  assert.equal(runFailureOf({ status: "failed", error: "x" }, graph, nodeRuns, ["start"]).inDraft, false);
  const noStep = runFailureOf({ status: "failed", error: "Workflow timed out" }, graph, {}, []);
  assert.equal(noStep.step, null);
  assert.equal(noStep.message, "Workflow timed out");
  assert.equal(runFailureOf({ status: "succeeded", error: null }, graph, nodeRuns, []), null);
  assert.equal(runFailureOf({ status: "running", error: null }, graph, nodeRuns, []), null);
});

test("Outputs renders the failure panel before the empty state and the result cards", async () => {
  const src = await readFile(new URL("../src/preview/Outputs.tsx", import.meta.url), "utf8");
  const body = src.slice(src.indexOf("export function Outputs()"));
  assert.ok(body.indexOf("<RunFailure") < body.indexOf("<OutputsEmptyView"));
  assert.ok(body.lastIndexOf("<RunFailure") < body.indexOf("displays.map("));
});
