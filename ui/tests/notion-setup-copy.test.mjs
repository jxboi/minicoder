// Run with node --test ui/tests/notion-setup-copy.test.mjs
// Connect Notion access copy and subtitle reflect both default read-only and
// opted-in approved Notion writes (#128).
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
  cacheDir: "../node_modules/.vite-notion-setup-tests",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());

const { NotionAccess, NotionCard, NotionConnect } = await server.ssrLoadModule("/src/components/Notion.tsx");
await server.ssrLoadModule("/src/lib/simulate.ts");
const h = React.createElement;
const plain = (html) => html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();

test("NotionAccess keeps scope and describes default read-only vs approved manual writes in both states", () => {
  const unchecked = plain(renderToStaticMarkup(h(NotionAccess, { approvedWrites: false })));
  assert.match(unchecked, /only the pages and databases you share with the integration/i);
  assert.match(unchecked, /read-only by default/i);
  assert.match(unchecked, /with approved writes off, it does not write/i);
  assert.match(unchecked, /opted-in saved manual workflow writes only after you approve the target and proposed change/i);
  assert.doesNotMatch(unchecked, /never writes to Notion/i);

  const checked = plain(renderToStaticMarkup(h(NotionAccess, { approvedWrites: true })));
  assert.match(checked, /only the pages and databases you share with the integration/i);
  assert.match(checked, /read-only by default/i);
  assert.match(checked, /with approved writes enabled, an opted-in saved manual workflow writes only after you approve the target and proposed change/i);
  assert.doesNotMatch(checked, /never writes to Notion/i);
  assert.doesNotMatch(checked, /does not write/i);
});

test("NotionConnect updates subtitle, steps, and access copy when Allow approved Notion writes is toggled", () => {
  const uncheckedHtml = renderToStaticMarkup(h(NotionConnect, { onDone: () => {} }));
  const unchecked = plain(uncheckedHtml);
  assert.match(unchecked, /Read-only by default; approved manual writes are opt-in/i);
  assert.match(unchecked, /leave only Read content enabled/i);
  assert.match(unchecked, /Open the database to read/i);
  assert.match(unchecked, /With approved writes off, it does not write/i);
  assert.doesNotMatch(unchecked, /never writes to Notion/i);
  assert.doesNotMatch(uncheckedHtml, /checked=""/);

  const checkedHtml = renderToStaticMarkup(h(NotionConnect, { onDone: () => {}, initialApprovedWrites: true }));
  const checked = plain(checkedHtml);
  assert.match(checked, /Read shared pages and databases, or write in an opted-in saved manual workflow after you approve the target and proposed change/i);
  assert.match(checked, /turn on Insert content for creation or Update content for updates/i);
  assert.match(checked, /Open each page or database to share/i);
  assert.match(checked, /Enable Insert content for creation or Update content for updates in Notion/i);
  assert.match(checked, /With approved writes enabled, an opted-in saved manual workflow writes only after you approve the target and proposed change/i);
  assert.doesNotMatch(checked, /never writes to Notion/i);
  assert.doesNotMatch(checked, /does not write/i);
  assert.doesNotMatch(checked, /Read a database you share with a Notion integration\./i);
  assert.match(checkedHtml, /checked=""/);
});

test("NotionCard reflects read-only vs write-enabled connections", () => {
  const base = {
    id: "conn-1",
    name: "notion",
    kind: "notion",
    hostAllowlist: ["api.notion.com"],
    hasValue: true,
    account: "Acme · MiniCoder",
  };
  const readOnly = plain(renderToStaticMarkup(h(NotionCard, { status: base })));
  assert.match(readOnly, /Databases shared with the integration/i);
  assert.match(readOnly, /Read only/);

  const writeEnabled = plain(renderToStaticMarkup(h(NotionCard, { status: { ...base, notionWriteWorkspace: "ws-123" } })));
  assert.match(writeEnabled, /Pages and databases shared with the integration/i);
  assert.match(writeEnabled, /opted-in saved manual workflow writes only after you approve the target and proposed change/i);
  assert.match(writeEnabled, /Approved writes enabled · Workspace ID ws-123/);
});
