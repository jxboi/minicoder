// Run with node --test ui/tests/missing-step-name-290.test.mjs
// #290: after importing, a step whose type this version lacks is named by
// its own label, with the next step; the type id sits under Technical details.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
const storage = new Map();
globalThis.localStorage = window.localStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v) };

const server = await uiServer();
after(() => server.close());
const { ImportSummaryView, unknownSteps } = await server.ssrLoadModule("/src/components/Bundles.tsx");

const report = {
  workflowId: "wf-1",
  name: "Welcome",
  imported: [{ id: "wf-1", name: "Welcome" }],
  missingConnections: [],
  missingMcpServers: [],
  unknownKinds: ["demo.welcome_banner"],
  issues: [{ node: "n2", message: "“Show the welcome message” has unknown kind `demo.welcome_banner`" }],
};
const nodes = [
  { id: "n1", kind: "trigger.manual", label: "Start" },
  { id: "n2", kind: "demo.welcome_banner", label: "Show the welcome message" },
];
const render = (props = {}) =>
  renderToStaticMarkup(React.createElement(ImportSummaryView, { report, source: "file", needsProvider: false, loaded: true, onClose() {}, ...props }));

test("steps are named by their saved label, falling back to the id", () => {
  assert.deepEqual(unknownSteps(nodes, ["demo.welcome_banner"]), [{ name: "Show the welcome message", kind: "demo.welcome_banner" }]);
  assert.deepEqual(unknownSteps([{ id: "n9", kind: "x.y", label: "  " }], ["x.y"]), [{ name: "n9", kind: "x.y" }]);
  assert.deepEqual(unknownSteps([], ["only.in.called"]), [{ name: null, kind: "only.in.called" }]);
});

test("the summary leads with the step's name and the next step", () => {
  const html = render({ unknownSteps: unknownSteps(nodes, report.unknownKinds) });
  assert.match(html, /Steps this version can&#x27;t run/);
  assert.match(html, /This version can&#x27;t run “Show the welcome message\.”/);
  assert.match(html, /Open the workflow to find that step\. Update Minicoder, install the needed add-on if one is available, or replace\s+the step\./);
  const name = html.indexOf("Show the welcome message");
  const id = html.indexOf(">demo.welcome_banner<");
  assert.ok(name > 0 && id > name, "the type id comes after the name");
  assert.match(html, /<details[^>]*data-unknown-step-details[^>]*><summary[^>]*>Technical details<\/summary>/);
  assert.doesNotMatch(html, /Node types this version doesn/);
});

test("the technical unknown-kind warning isn't repeated under Things to review", () => {
  const html = render({ unknownSteps: unknownSteps(nodes, report.unknownKinds) });
  assert.doesNotMatch(html, /has unknown kind/);
  const other = render({ report: { ...report, issues: [...report.issues, { node: null, message: "Something else to check" }] } });
  assert.match(other, /Things to review/);
  assert.match(other, /Something else to check/);
});

test("the canvas keeps the step's own label for a type this version lacks", () => {
  const src = readFileSync(new URL("../src/canvas/FlowNode.tsx", import.meta.url), "utf8");
  assert.doesNotMatch(src, /Unknown node <code>/);
  assert.match(src, /\{data\.label\?\.trim\(\) \|\| id\}/);
  assert.match(src, /This version can't run this step/);
  assert.match(src, /title=\{`Step type: \$\{data\.kind\}`\}/);
});
