// Run with node --test ui/tests/record-source-labels-288.test.mjs
// #288: Records, its Source filter and Overview name each source the same
// friendly way; stored values and CSV exports keep `page`, `practice`, ….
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
const { RECORD_SOURCE_LABEL, recordSourceLabel } = await server.ssrLoadModule("/src/lib/record-sources.ts");
const { RecordsFiltersBarView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const { LatestView } = await server.ssrLoadModule("/src/components/MiniAppOverview.tsx");
const { recordsCsv } = await server.ssrLoadModule("/src/lib/csv.ts");

const record = (source, i) => ({
  id: `r${i}`, appId: "a1", revision: 1, confirmation: `VOL-000${i}`, values: { name: `Guest ${i}` },
  source, sourceRun: null, status: null, seats: 0, reason: null, eventId: null, createdAt: Date.UTC(2026, 11, 9, 10, i),
});
const records = ["page", "practice", "workflow", "import"].map(record);

test("every stored source has a friendly label", () => {
  assert.deepEqual({ ...RECORD_SOURCE_LABEL }, {
    page: "Guest submission",
    practice: "Practice submission",
    workflow: "Added by a workflow",
    import: "Imported",
  });
  const binding = readFileSync(new URL("../src/lib/bindings/RecordSource.ts", import.meta.url), "utf8");
  const stored = [...binding.matchAll(/"(\w+)"/g)].map((m) => m[1]);
  assert.deepEqual(stored.sort(), Object.keys(RECORD_SOURCE_LABEL).sort());
  assert.equal(recordSourceLabel("someday"), "someday", "an unknown source shows as stored");
});

test("the Source filter uses the same labels as the table", () => {
  const html = renderToStaticMarkup(
    React.createElement(RecordsFiltersBarView, {
      typed: "", from: "", to: "", source: null, filtered: false, invalidRange: false, hasLoaded: true, total: 4,
      exportDisabled: false, onTypedChange() {}, onFromChange() {}, onToChange() {}, onSourceChange() {}, onClear() {}, onExport() {},
    }),
  );
  for (const [value, label] of Object.entries(RECORD_SOURCE_LABEL)) {
    assert.match(html, new RegExp(`<option value="${value}">${label}</option>`));
  }
  assert.doesNotMatch(html, /Guest page/);
});

test("Overview's latest records show the friendly label, keeping the stored value as data", () => {
  const app = { id: "a1", name: "Volunteer QA", fields: [{ label: "Name", name: "name", type: "text" }], records: 4 };
  const html = renderToStaticMarkup(
    React.createElement(LatestView, { app, records, filtered: false, onClearFilters() {}, onOpenRecord() {}, onOpenRun() {} }),
  );
  for (const r of records) {
    assert.match(html, new RegExp(`data-source="${r.source}">${RECORD_SOURCE_LABEL[r.source]}<`));
  }
});

test("the Records table renders the label, not the stored value", () => {
  const source = readFileSync(new URL("../src/components/MiniApps.tsx", import.meta.url), "utf8");
  assert.match(source, /<span className="mini-app-source" data-source=\{r\.source\}>\{recordSourceLabel\(r\.source\)\}<\/span>/);
  assert.doesNotMatch(source, /<span className="mini-app-source">\{r\.source\}<\/span>/);
});

test("CSV keeps the stored source values", () => {
  const csv = recordsCsv([{ label: "Name", name: "name", type: "text" }], records);
  const sources = csv.trim().split("\n").slice(1).map((line) => line.split(",")[2]);
  assert.deepEqual(sources, ["page", "practice", "workflow", "import"]);
});
