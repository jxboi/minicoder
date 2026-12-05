import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createServer } from "vite";

const server = await createServer({
  root: "ui",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());

const { rankNodes } = await server.ssrLoadModule("/src/lib/node-search.ts");
const catalog = (await server.ssrLoadModule("/src/lib/bindings/catalog.json")).default;
const labels = (query) => rankNodes(catalog, query).map((n) => n.label);

test("an exact node name comes before nodes that only mention it", () => {
  // "Suggest labels" is an AI node whose description says "approve", and
  // AI is listed before Logic.
  assert.equal(labels("approve")[0], "Approve");
  assert.ok(labels("approve").includes("Suggest labels"));
  assert.equal(labels("  Approve ")[0], "Approve");
});

test("a name prefix beats a description match", () => {
  assert.equal(labels("sched")[0], "Schedule");
  assert.equal(labels("manual")[0], "Manual trigger");
});

test("no query keeps every node; nonsense matches none", () => {
  assert.equal(rankNodes(catalog, "").length, catalog.length);
  assert.deepEqual(labels("zzqqxx"), []);
});
