// Run with node --test ui/tests/copilot-draft-hints.test.mjs
// What a draft lost of the request is shown with its template suggestion,
// not hidden behind it (#116), and a reply that isn't a question isn't
// presented as one (#117, #119).
import assert from "node:assert/strict";
import { after, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};
const server = await createServer({
  root: "ui",
  cacheDir: "../node_modules/.vite-copilot-hint-tests",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());
const { DraftHintView, CopilotErrorView } = await server.ssrLoadModule("/src/components/Copilot.tsx");

const h = React.createElement;
const GREET = { id: "greet", name: "Greet" };
const WARNING = "“Greeting” uses default settings: its settings couldn't be read.";
const dock = (props) => renderToStaticMarkup(h(DraftHintView, { template: undefined, setup: [], warnings: [], prompt: null, ...props }));
const count = (html, attr) => html.split(attr).length - 1;

test("a draft with a template and warnings shows both before anything is dismissed", () => {
  const html = dock({ template: GREET, warnings: [WARNING], prompt: "Greet 小安" });
  assert.equal(count(html, 'data-template-hint="greet"'), 1, "the template is offered once");
  assert.equal(count(html, "data-draft-warnings"), 1, "the warnings are visible");
  assert.ok(html.includes("Check this draft"));
  assert.ok(html.includes("Edit the request"));
  assert.ok(html.indexOf("data-template-hint") < html.indexOf("data-draft-warnings"));
});

test("setup lines show with the template too", () => {
  const html = dock({ template: GREET, setup: ["“Read Notion database”: choose its connection"] });
  assert.equal(count(html, 'data-template-hint="greet"'), 1);
  assert.equal(count(html, "data-setup-lines"), 1);
  assert.ok(html.includes("Before it runs"));
});

test("each part shows on its own, and nothing shows with nothing to say", () => {
  assert.equal(count(dock({ warnings: [WARNING] }), "data-template-hint"), 0);
  assert.equal(count(dock({ warnings: [WARNING] }), "data-draft-warnings"), 1);
  const alone = dock({ template: GREET });
  assert.equal(count(alone, 'data-template-hint="greet"'), 1);
  assert.equal(count(alone, "data-draft-warnings"), 0);
  assert.equal(dock({}), "");
});

test("only a real question asks for an answer", () => {
  const ask = renderToStaticMarkup(h(CopilotErrorView, { error: { kind: "question", message: "Who should it greet?" } }));
  assert.ok(ask.includes("Add your answer"));
  const say = renderToStaticMarkup(
    h(CopilotErrorView, { error: { kind: "question", message: "Minicoder doesn't have a built-in Xero connector." } }),
  );
  assert.ok(!say.includes("Add your answer"));
  assert.ok(say.includes("Change the request"));
});
