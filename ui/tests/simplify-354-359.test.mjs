// Run with node --test ui/tests/simplify-354-359.test.mjs
// Duplicate UI removed by the simplification issues #354–#359.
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
const { MiniAppGalleryView } = await server.ssrLoadModule("/src/components/MiniAppGallery.tsx");
const { Chart } = await server.ssrLoadModule("/src/components/MiniAppOverview.tsx");
const { CompareView } = await server.ssrLoadModule("/src/preview/Compare.tsx");
const h = React.createElement;

test("#354 the template preview shows the submit wording as a label, not a button", () => {
  const html = renderToStaticMarkup(
    h(MiniAppGalleryView, {
      yours: [], events: [], picked: "contact", name: null, eventIds: [], eventId: null, eventError: null, busy: false,
      onClose: () => {}, onPick: () => {}, onNameChange: () => {}, onToggleEvent: () => {}, onEventChange: () => {},
      onCreate: () => {}, onRenameTemplate: async () => {}, onDeleteTemplate: async () => {},
    }),
  );
  assert.ok(html.includes("data-gallery-submit-label"));
  assert.ok(!html.includes('class="btn-primary mt-4"'));
  assert.ok(html.includes("Create from Contact"));
});

test("#358 the chart legend lists only sources that have bars", () => {
  const bucket = (over) => ({ start: 0, end: 1, page: 0, practice: 0, workflow: 0, import: 0, ...over });
  const practiceOnly = renderToStaticMarkup(h(Chart, { series: [bucket({ practice: 1 })], unit: "day" }));
  assert.deepEqual([...practiceOnly.matchAll(/data-legend-source="(\w+)"/g)].map((m) => m[1]), ["practice"]);
  const both = renderToStaticMarkup(h(Chart, { series: [bucket({ practice: 1 }), bucket({ page: 2 })], unit: "day" }));
  assert.deepEqual([...both.matchAll(/data-legend-source="(\w+)"/g)].map((m) => m[1]), ["page", "practice"]);
});

test("#357 the Compare header no longer repeats the inputs", () => {
  const run = (id, text) => ({
    id, workflowId: "wf-1",
    workflow: { id: "wf-1", name: "Shout", nodes: [{ id: "n1", kind: "trigger.manual", label: "Manual", position: { x: 0, y: 0 }, config: {} }], edges: [] },
    status: "succeeded", startedAt: 1_700_000_000_000, durationMs: 12, input: { text },
    nodes: { n1: { status: "done", outputs: { text }, retries: 0, logs: [], tokens: "" } },
  });
  const html = renderToStaticMarkup(h(CompareView, { runs: [run("r1", "blue glaze"), run("r2", "green glaze")], catalog: {}, onClose: () => {} }));
  assert.ok(!html.includes("text: blue glaze"));
  assert.ok(!html.includes("text: green glaze"));
  assert.ok(html.includes("Earlier") && html.includes("Later"));
  assert.ok(html.includes("blue glaze") && html.includes("green glaze"), "the field diff still shows both values");
});

test("#355 and #356 drop the duplicate reset and toolbar Export", async () => {
  const fs = await import("node:fs");
  const bundles = fs.readFileSync(new URL("../src/components/Bundles.tsx", import.meta.url), "utf8");
  assert.ok(!bundles.includes("Clear filters"));
  assert.ok(bundles.includes("Reset filters"));
  const topbar = fs.readFileSync(new URL("../src/components/Topbar.tsx", import.meta.url), "utf8");
  assert.ok(!topbar.includes("Export as a .minicoder file"));
  assert.ok(topbar.includes("Export .minicoder…"), "the narrow-width menu keeps Export");
});

