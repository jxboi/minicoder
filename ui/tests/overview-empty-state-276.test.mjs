// Run with node --test ui/tests/overview-empty-state-276.test.mjs
// #276: a never-used form's Overview leads with one next step, not an empty chart.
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
const { isUnusedOverview, OverviewEmptyView, LatestView } = await server.ssrLoadModule("/src/components/MiniAppOverview.tsx");
const h = React.createElement;
const empty = { totals: { records: 0 }, groupValue: null };

test("only a form with no records and no filters counts as unused", () => {
  assert.equal(isUnusedOverview({ records: 0 }, empty, false), true);
  assert.equal(isUnusedOverview({ records: 0 }, empty, true), false, "a date filter keeps the regular overview");
  assert.equal(isUnusedOverview({ records: 0 }, { ...empty, groupValue: "Adults" }, false), false, "a group filter too");
  assert.equal(isUnusedOverview({ records: 3 }, empty, false), false, "records outside this view");
  assert.equal(isUnusedOverview({ records: 0 }, { totals: { records: 2 }, groupValue: null }, false), false);
});

test("the empty state leads with Test form, worded for draft and published forms", () => {
  const draft = renderToStaticMarkup(h(OverviewEmptyView, { published: false, onTestForm() {} }));
  assert.match(draft, /data-overview-empty/);
  assert.match(draft, />No records yet</);
  assert.match(draft, /data-overview-test-form[^>]*>.*Test form/);
  assert.match(draft, /Publish it when it&#x27;s ready to share/);
  const live = renderToStaticMarkup(h(OverviewEmptyView, { published: true, onTestForm() {} }));
  assert.match(live, /Answers from its page show up here/);
  const noAction = renderToStaticMarkup(h(OverviewEmptyView, { published: false }));
  assert.doesNotMatch(noAction, /data-overview-test-form/);
});

test("the empty state replaces the chart and tiles; filtered results point at Clear dates", async () => {
  const src = await readFile(new URL("../src/components/MiniAppOverview.tsx", import.meta.url), "utf8");
  const body = src.slice(src.indexOf("export function MiniAppOverview("));
  const unused = body.indexOf("isUnusedOverview(app, data, filtered)");
  assert.ok(unused > 0 && unused < body.indexOf("<Totals") && unused < body.indexOf("<Chart"));

  const app = { fields: [], records: 0 };
  const html = renderToStaticMarkup(
    h(LatestView, { app, records: [], filtered: true, onClearFilters() {}, onOpenRecord() {}, onOpenRun() {} }),
  );
  assert.match(html, /data-latest-empty="filtered"/);
  // One Clear dates action, beside the dates (#338).
  assert.doesNotMatch(html, /<button/);
  assert.match(html, /Clear dates/);
});
