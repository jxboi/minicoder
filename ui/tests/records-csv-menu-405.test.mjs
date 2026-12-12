// #405: both CSV exports are offered from Records, in one "Download CSV"
// menu, each saying which records it covers.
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
const storage = new Map();
globalThis.localStorage = window.localStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v) };

const server = await uiServer();
after(() => server.close());
const { csvScopes, RecordsCsvMenu, RecordsFiltersBarView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const h = React.createElement;
const decode = (s) => s.replace(/&quot;/g, '"').replace(/&#x27;/g, "'").replace(/&amp;/g, "&");

const bar = (props = {}) =>
  decode(renderToStaticMarkup(h(RecordsFiltersBarView, {
    typed: "", from: "", to: "", source: null, filtered: false, invalidRange: false, hasLoaded: true, total: 3,
    exportDisabled: false, onTypedChange() {}, onFromChange() {}, onToChange() {}, onSourceChange() {}, onClear() {}, onExport() {},
    ...props,
  })));

test("#405 Records has one Download CSV menu in place of the submissions button", () => {
  const html = bar({ onExportSummary() {}, summaryDisabled: false });
  assert.match(html, /Download CSV/);
  assert.doesNotMatch(html, /Download submissions CSV/);
  assert.match(html, /aria-haspopup="menu"/);
  assert.match(html, /aria-expanded="false"/);
});

test("#405 the menu offers Individual answers and Summary counts with their scope", () => {
  const html = decode(renderToStaticMarkup(h(RecordsCsvMenu, {
    scopes: csvScopes({ search: "", from: "", to: "", source: null, eventName: null, total: 3 }),
    answersDisabled: false, summaryDisabled: false, onExportAnswers() {}, onExportSummary() {}, defaultOpen: true,
  })));
  assert.match(html, /role="menu"/);
  assert.match(html, /Individual answers/);
  assert.match(html, /One row per submission: all 3 records\./);
  assert.match(html, /Summary counts/);
  assert.match(html, /Counts per answer for all records\./);
  assert.ok(html.indexOf("Individual answers") < html.indexOf("Summary counts"));
});

test("#405 the answers file follows every filter; the counts name the filters they skip", () => {
  const s = csvScopes({ search: "Taylor", from: "2026-12-01", to: "2026-12-31", source: "page", eventName: "Spring workshop", total: 1 });
  assert.match(s.answers, /^One row per submission: the 1 record matching “Taylor”, from 2026-12-01 to 2026-12-31, .+, Spring workshop\.$/);
  assert.equal(s.summary, "Counts per answer for records from 2026-12-01 to 2026-12-31. The search, source and event filters don't apply.");
  assert.equal(s.summaryFilter, "from 2026-12-01 to 2026-12-31");

  const one = csvScopes({ search: "Taylor", from: "", to: "", source: null, eventName: null, total: 2 });
  assert.equal(one.summary, "Counts per answer for all records. The search filter doesn't apply.");
  assert.equal(one.summaryFilter, "all records");

  const dates = csvScopes({ search: "", from: "2026-12-01", to: "", source: null, eventName: null, total: 2 });
  assert.equal(dates.answers, "One row per submission: the 2 records matching from 2026-12-01.");
  assert.equal(dates.summary, "Counts per answer for records from 2026-12-01.");
});

test("#405 each item is disabled on its own; the button only when both are", () => {
  const open = (a, s) => decode(renderToStaticMarkup(h(RecordsCsvMenu, {
    scopes: { answers: "A", summary: "S" }, answersDisabled: a, summaryDisabled: s, onExportAnswers() {}, onExportSummary() {}, defaultOpen: true,
  })));
  const html = open(true, false);
  assert.match(html, /<button type="button" role="menuitem" disabled="" class="records-csv-item" data-csv-item="answers"/);
  assert.match(html, /<button type="button" role="menuitem" class="records-csv-item" data-csv-item="summary"/);
  assert.doesNotMatch(html.slice(0, html.indexOf('role="menu"')), /disabled=""/);
  assert.match(open(true, true), /<button type="button" class="btn h-7" aria-haspopup="menu" aria-expanded="true" disabled=""/);
  // With no summary handler (older callers), Summary counts stays disabled.
  assert.match(bar(), /Download CSV/);
});

test("#405 Records exports the summary through the same overview CSV and command", () => {
  const src = readFileSync(new URL("../src/components/MiniApps.tsx", import.meta.url), "utf8");
  assert.match(src, /api\.miniAppSummary\(app\.id, \{ \.\.\.localDateRange\(from, to\), groupBy: null, groupValue: null/);
  assert.match(src, /api\.exportMiniAppOverview\(app\.name, overviewCsv\(data, scopes\.summaryFilter\)\)/);
  assert.match(src, /api\.exportMiniAppRecords\(app\.id, app\.name, \{ \.\.\.query, after: null, limit: null \}\)/);
  // Overview keeps its own summary download, with its grouping.
  const overview = readFileSync(new URL("../src/components/MiniAppOverview.tsx", import.meta.url), "utf8");
  assert.match(overview, /Download summary CSV/);
});
