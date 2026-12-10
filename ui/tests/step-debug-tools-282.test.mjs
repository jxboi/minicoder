// Run with node --test ui/tests/step-debug-tools-282.test.mjs
// #282: a step's result comes first; re-run, pin and mock sit folded in "Debug tools",
// while an active pin stays visible with Unpin.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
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
const { StepDebugView } = await server.ssrLoadModule("/src/preview/Trace.tsx");
const h = React.createElement;
const noop = () => {};
const render = (props) =>
  renderToStaticMarkup(
    h(StepDebugView, {
      pinned: null, editing: false, canRerun: true, rerunTitle: "Run this node", showPinTools: true, canPin: true,
      onRerun: noop, onPin: noop, onMock: noop, onEditPin: noop, onUnpin: noop, ...props,
    }),
  );

const debugTools = (html) => html.match(/<details[^>]*data-debug-tools[^>]*>[\s\S]*<\/details>/)?.[0] ?? "";

test("rerun, pin and mock are folded into a closed Debug tools section", () => {
  const html = render({});
  const fold = debugTools(html);
  assert.ok(fold, "has a Debug tools disclosure");
  assert.doesNotMatch(fold.slice(0, fold.indexOf(">") + 1), /\sopen(=|>|\s)/, "closed by default");
  assert.match(fold, /<summary[^>]*>[\s\S]*Debug tools<\/summary>/);
  for (const label of ["Re-run from here", "Pin these outputs", "Mock…"]) {
    assert.ok(fold.includes(label), `${label} is inside the fold`);
    assert.equal(html.split(label).length - 1, 1, `${label} appears once`);
  }
  assert.doesNotMatch(html, /data-pinned-state/);
});

test("an active pin stays visible outside the fold, with Unpin", () => {
  const html = render({ pinned: { out: "cached" } });
  const fold = debugTools(html);
  const outside = html.replace(fold, "");
  assert.match(outside, /data-pinned-state/);
  assert.match(outside, /later runs use this data instead of running this step/);
  assert.match(outside, /<button[^>]*data-unpin[^>]*>[\s\S]*?Unpin<\/button>/);
  assert.match(outside, /Edit pinned data/);
  assert.match(outside, /Pinned data/);
  assert.doesNotMatch(fold, /Pin these outputs|Mock…|Unpin/, "no pin tools in the fold while pinned");
  assert.match(fold, /Re-run from here/);
});

test("editing pinned data shows the editor outside the fold; mocking opens the fold", () => {
  const editor = h("textarea", { "data-editor": true });
  const pinnedEdit = render({ pinned: { out: 1 }, editing: true, editor });
  assert.match(pinnedEdit.replace(debugTools(pinnedEdit), ""), /data-editor/);
  const mock = render({ editing: true, editor });
  const fold = debugTools(mock);
  assert.match(fold.slice(0, fold.indexOf(">") + 1), /\sopen/);
  assert.match(fold, /data-editor/);
  assert.doesNotMatch(fold, /Pin these outputs/);
});

test("disabled rerun keeps its reason, and the step-change note stays outside the fold", () => {
  const html = render({ canRerun: false, rerunTitle: "Run the workflow once first", stepChange: h("p", { "data-step-change": true }, "changed") });
  assert.match(debugTools(html), /<button[^>]*disabled=""[^>]*title="Run the workflow once first"/);
  assert.match(html.replace(debugTools(html), ""), /data-step-change/);
});

test("the trace leads with the result and wires the view in", async () => {
  const src = await readFile(new URL("../src/preview/Trace.tsx", import.meta.url), "utf8");
  const trace = src.slice(src.indexOf("function NodeTrace"), src.indexOf("function Metrics"));
  for (const part of ["<Metrics", "Decision:", "<RunError", "PortsBlock", "Used pinned data instead of running."]) {
    assert.ok(trace.indexOf(part) < trace.indexOf("<Actions"), `${part} comes before the tools`);
  }
  assert.match(src, /<StepDebugView/);
  assert.doesNotMatch(src, /<h4 className="section-title !mb-0">Debug<\/h4>/);
});
