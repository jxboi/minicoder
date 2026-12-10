// Run with node --test ui/tests/preview-one-primary-run-277.test.mjs
// #277: Preview has one primary Run (under Inputs); the top bar's Run is quiet there.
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
const { TopRunButtonView } = await server.ssrLoadModule("/src/components/Topbar.tsx");
const h = React.createElement;
const render = (quiet) => renderToStaticMarkup(h(TopRunButtonView, { quiet, disabled: false, onRun() {} }));

test("the top bar's Run is primary in the Editor", () => {
  const html = render(false);
  assert.match(html, /data-top-run="primary"/);
  assert.match(html, /\bbg-accent\b/);
});

test("the top bar's Run is quiet in Preview, with the same label, title and shortcut", () => {
  const html = render(true);
  assert.match(html, /data-top-run="quiet"/);
  assert.doesNotMatch(html, /\bbg-accent\b/);
  assert.match(html, /\bborder-line-strong\b/);
  assert.match(html, /title="Run the workflow \(⌘↵\)"/);
  assert.match(html, />Run</);
  assert.match(html, /⌘↵<\/kbd>/);
});

test("quiet follows Preview mode, and Stop is unchanged", async () => {
  const src = await readFile(new URL("../src/components/Topbar.tsx", import.meta.url), "utf8");
  assert.match(src, /const quiet = useApp\(\(s\) => s\.mode === "preview"\)/);
  assert.match(src, /<TopRunButtonView quiet=\{quiet\} disabled=\{nodeCount === 0\} onRun=\{runFromForm\} \/>/);
  assert.match(src, /title="Stop the run \(⌘\.\)"/);
});
