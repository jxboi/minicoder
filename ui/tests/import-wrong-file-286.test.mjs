// Run with node --test ui/tests/import-wrong-file-286.test.mjs
// #286: importing a file that isn't a workflow file says so plainly and gives
// the next step; parse details go to the console, not the toast.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, mock, test } from "node:test";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
const storage = new Map();
globalThis.localStorage = window.localStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v) };

const server = await uiServer();
after(() => server.close());
const { importErrorMessage, WRONG_WORKFLOW_FILE } = await server.ssrLoadModule("/src/lib/errors.ts");
const { useBundles } = await server.ssrLoadModule("/src/store/bundles.ts");
const { useToasts } = await server.ssrLoadModule("/src/store/toast.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");
const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");

// The errors the backends give today, kept in step with their sources.
const rust = readFileSync(new URL("../../crates/flow-app/src/bundle.rs", import.meta.url), "utf8");
const http = readFileSync(new URL("../src/lib/http.ts", import.meta.url), "utf8");
const NOT_JSON = "this isn't a Minicoder bundle (not JSON: expected value at line 1 column 1)";
const NO_MARKER = 'this isn\'t a Minicoder bundle (no `"format": "minicoder-bundle"`)';

test("the sources still raise the errors this maps", () => {
  assert.match(rust, /this isn't a Minicoder bundle \(not JSON: \{e\}\)/);
  assert.match(rust, /this isn't a Minicoder bundle \(no `\\"format\\": \\"minicoder-bundle\\"`\)/);
  assert.match(http, /This isn't a Minicoder bundle \(not JSON\)\./);
});

test("a plain-text file and unrelated JSON both get the plain message, with details kept aside", () => {
  for (const raw of [NOT_JSON, NO_MARKER, "This isn't a Minicoder bundle (not JSON)."]) {
    const { message, detail } = importErrorMessage(raw);
    assert.equal(message, "This isn't a Minicoder workflow file. Choose the .minicoder file exported from Minicoder.");
    assert.doesNotMatch(message, /JSON|format|minicoder-bundle/, "no parse details or marker in the main message");
    assert.equal(detail, raw);
  }
});

test("other failures keep their own message", () => {
  const newer = "this bundle is format version 9, from a newer Minicoder (9.0.0); this one reads up to version 2";
  assert.deepEqual(importErrorMessage(newer), { message: `Couldn't import: ${newer}`, detail: null });
});

test("Import shows the plain message in a toast and logs the details", async () => {
  useWorkflows.setState({ flush: async () => true });
  const original = api.importWorkflow;
  api.importWorkflow = async () => {
    throw NO_MARKER;
  };
  const info = mock.method(console, "info", () => {});
  try {
    await useBundles.getState().importFile();
  } finally {
    api.importWorkflow = original;
    info.mock.restore();
  }
  const toasts = useToasts.getState().toasts.map((t) => t.message);
  assert.deepEqual(toasts, [WRONG_WORKFLOW_FILE]);
  assert.equal(info.mock.calls.length, 1);
  assert.match(info.mock.calls[0].arguments[0], /Import diagnostics: .*minicoder-bundle/);
});
