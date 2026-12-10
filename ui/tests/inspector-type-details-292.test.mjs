// Run with node --test ui/tests/inspector-type-details-292.test.mjs
// #292: the inspector header shows what a step is and does; its internal
// type and id sit in a folded Technical details area.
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
const { TechnicalDetailsView } = await server.ssrLoadModule("/src/inspector/Inspector.tsx");
const src = readFileSync(new URL("../src/inspector/Inspector.tsx", import.meta.url), "utf8");

test("the header no longer shows the type identifier", () => {
  const header = src.slice(src.indexOf("function NodeInspector"), src.indexOf("{missingKey && ("));
  assert.doesNotMatch(header, /\{d\.kind\}/);
  assert.match(header, /\{d\.description\}/, "the step's purpose stays in the header");
  assert.match(header, /CATEGORY_LABELS\[d\.category\]/);
});

test("a renamed step still says what kind of step it is", () => {
  assert.match(src, /data\.label\?\.trim\(\) && data\.label\.trim\(\) !== d\.label && <span data-step-type-label>\{d\.label\} step<\/span>/);
});

test("Technical details is folded and holds the type and id", () => {
  const html = renderToStaticMarkup(React.createElement(TechnicalDetailsView, { id: "show", kind: "output.display" }));
  assert.match(html, /^<details[^>]*data-technical-details[^>]*><summary[^>]*>Technical details<\/summary>/);
  assert.doesNotMatch(html, /<details[^>]*\sopen/);
  assert.match(html, /<dt>Step type<\/dt><dd[^>]*><code[^>]*>output\.display<\/code>/);
  assert.match(html, /<dt>Step id<\/dt><dd[^>]*><code[^>]*>show<\/code>/);
  assert.match(src, /<TechnicalDetailsView id=\{id\} kind=\{d\.kind\} \/>/);
});
