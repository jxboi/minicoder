// Run with node --test ui/tests/copilot-stale-proposal.test.mjs
// Accepting a proposal applies only what it changes, and a proposal that
// collides with edits made since asking is not applied (issue #112).
import assert from "node:assert/strict";
import { after, beforeEach, mock, test } from "node:test";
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
  cacheDir: "../node_modules/.vite-copilot-stale-tests",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());
const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useGraph } = await server.ssrLoadModule("/src/store/graph.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");
const { useCopilot, staleReview } = await server.ssrLoadModule("/src/store/copilot.ts");
const copilot = useCopilot.getState;
const graph = useGraph.getState;

const display = (config) => ({ id: "show", type: "flow", position: { x: 0, y: 0 }, data: { kind: "output.display", config } });
const config = () => graph().nodes.find((n) => n.id === "show").data.config;

/** Sets Display's settings the way the inspector does: one undo step. */
function setConfig(patch) {
  const old = graph().nodes.find((n) => n.id === "show");
  const next = { ...old, data: { ...old.data, config: { ...old.data.config, ...patch } } };
  graph().exec("Edit", { nodes: { show: [old, next] }, edges: {} });
}

/** A proposal that changes only the given settings of Display, made from
 * the workflow as it was sent. */
function retitle(fields) {
  return (wf) => {
    const show = wf.nodes.find((n) => n.id === "show");
    return {
      summary: "Retitle",
      items: [{ change: "changed", node: "show", edge: null, text: "Update Display", detail: "title" }],
      addedNodes: [],
      updatedNodes: [{ node: { ...show, config: { ...show.config, ...fields } }, fields: Object.keys(fields) }],
      removedNodes: [],
      addedEdges: [],
      removedEdges: [],
      notes: [],
      setup: [],
      attempts: 1,
    };
  };
}

/** Holds the copilot's reply, like a slow model, until released. */
function delayedEdit(make) {
  const started = Promise.withResolvers();
  const gate = Promise.withResolvers();
  mock.method(api, "copilotEdit", async (wf) => {
    started.resolve();
    await gate.promise;
    return make(wf);
  });
  return { started: started.promise, release: gate.resolve };
}

async function ask(make, meanwhile) {
  const reply = delayedEdit(make);
  copilot().openComposer("edit", "Change only the Display title to Welcome.");
  const submitted = copilot().submit();
  await reply.started;
  meanwhile();
  reply.release();
  assert.equal(await submitted, "review");
}

beforeEach(async () => {
  mock.restoreAll();
  storage.clear();
  useWorkflows.setState({ currentId: null, list: [], saveState: "saved" });
  useCopilot.setState({ open: false, busy: null, error: null, review: null, text: "", setupHint: [] });
  await useWorkflows.getState().create("Untitled workflow");
  graph().exec("Add", { nodes: { show: [null, display({ title: "QA Output", format: "text" })] }, edges: {} });
});

test("a title-only change keeps a format set while it was planned", async () => {
  await ask(retitle({ title: "Welcome" }), () => setConfig({ format: "markdown" }));
  assert.deepEqual(staleReview(copilot().review, graph().nodes), []);
  copilot().accept();
  assert.equal(copilot().review, null);
  assert.deepEqual(config(), { title: "Welcome", format: "markdown" });
  // Undo takes back only the accepted change.
  graph().undo();
  assert.deepEqual(config(), { title: "QA Output", format: "markdown" });
});

test("a proposal for a setting changed since asking is out of date and not applied", async () => {
  await ask(retitle({ title: "Welcome" }), () => setConfig({ title: "Hello" }));
  const stale = staleReview(copilot().review, graph().nodes);
  assert.equal(stale.length, 1);
  assert.match(stale[0], /You changed title of/);
  copilot().accept();
  assert.notEqual(copilot().review, null, "the review stays up to ask again");
  assert.deepEqual(config(), { title: "Hello", format: "text" });
});

test("asking again builds on the workflow as it is now", async () => {
  await ask(retitle({ title: "Welcome" }), () => setConfig({ title: "Hello" }));
  mock.restoreAll();
  let sent;
  mock.method(api, "copilotEdit", async (wf) => {
    sent = wf;
    return retitle({ title: "Welcome" })(wf);
  });
  assert.equal(await copilot().regenerate(), true);
  assert.equal(sent.nodes.find((n) => n.id === "show").config.title, "Hello");
  assert.deepEqual(staleReview(copilot().review, graph().nodes), []);
  copilot().accept();
  assert.deepEqual(config(), { title: "Welcome", format: "text" });
});

test("a node deleted since asking makes the proposal out of date", async () => {
  await ask(retitle({ title: "Welcome" }), () => {
    const old = graph().nodes.find((n) => n.id === "show");
    graph().exec("Delete", { nodes: { show: [old, null] }, edges: {} });
  });
  assert.match(staleReview(copilot().review, graph().nodes)[0], /was deleted/);
});

test("accepting shows what a new step still needs", async () => {
  mock.method(api, "copilotEdit", async (wf) => ({
    ...retitle({ title: "Welcome" })(wf),
    setup: ["“Read Notion database”: choose its connection and database in the inspector"],
  }));
  copilot().openComposer("edit", "Add a Notion reader");
  assert.equal(await copilot().submit(), "review");
  copilot().accept();
  assert.deepEqual(copilot().setupHint, ["“Read Notion database”: choose its connection and database in the inspector"]);
});
