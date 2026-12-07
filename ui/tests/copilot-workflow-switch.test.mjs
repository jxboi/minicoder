// Run with node --test ui/tests/copilot-workflow-switch.test.mjs
// A copilot reply belongs to the workflow it was asked about (issue #101).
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
  cacheDir: "../node_modules/.vite-copilot-tests",
  configFile: false,
  // No websocket or dependency scan, so this can run beside the other test files.
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());
const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useGraph } = await server.ssrLoadModule("/src/store/graph.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");
const { useCopilot, SWITCHED_AWAY } = await server.ssrLoadModule("/src/store/copilot.ts");
const workflows = useWorkflows.getState;
const copilot = useCopilot.getState;
const graph = useGraph.getState;
let first, second;

const draft = {
  name: "Greeting",
  template: null,
  nodes: [
    { id: "t", kind: "trigger.manual", position: { x: 0, y: 0 }, config: {} },
    { id: "g", kind: "text.template", position: { x: 0, y: 0 }, config: {} },
  ],
  edges: [{ id: "e", source: "t", sourcePort: "out", target: "g", targetPort: "in" }],
};
const proposal = { summary: "Add a node", items: [{ kind: "add", node: "x", text: "Add x" }], addedNodes: [{ id: "x", kind: "text.template", position: { x: 0, y: 0 }, config: {} }], updatedNodes: [], removedNodes: [], addedEdges: [], removedEdges: [] };

// Holds a copilot reply until the test releases it, like a slow model.
function delayed(method, reply) {
  const started = Promise.withResolvers();
  const gate = Promise.withResolvers();
  mock.method(api, method, async () => {
    started.resolve();
    await gate.promise;
    return reply;
  });
  return { started: started.promise, release: gate.resolve };
}

const names = async () => Object.fromEntries((await api.listWorkflows()).map((w) => [w.id, w.name]));
const nodeIds = async (id) => (await api.loadWorkflow(id)).nodes.map((n) => n.id).sort();

beforeEach(async () => {
  mock.restoreAll();
  storage.clear();
  useWorkflows.setState({ currentId: null, list: [], saveState: "saved" });
  useCopilot.setState({ open: false, busy: null, error: null, review: null, text: "" });
  first = await workflows().create("Untitled workflow");
  second = await workflows().create("Untitled workflow 2");
});

test("a draft that arrives after switching workflows changes neither workflow", async () => {
  const reply = delayed("copilotDescribe", draft);
  copilot().openComposer("describe", "Create a manual workflow that greets Maya.");
  const submitted = copilot().submit();
  await reply.started;
  await workflows().open(first);
  assert.equal(copilot().busy, null);
  assert.equal(copilot().error?.message, SWITCHED_AWAY);
  assert.equal(copilot().text, "Create a manual workflow that greets Maya.");
  reply.release();
  assert.equal(await submitted, null);
  await workflows().flush();
  assert.equal(workflows().currentId, first);
  assert.deepEqual(graph().nodes, []);
  assert.deepEqual(await nodeIds(first), []);
  assert.deepEqual(await nodeIds(second), []);
  const n = await names();
  assert.equal(n[first], "Untitled workflow");
  assert.equal(n[second], "Untitled workflow 2");
});

test("a draft that arrives on the same workflow is applied there", async () => {
  const reply = delayed("copilotDescribe", draft);
  copilot().openComposer("describe", "Greet Maya.");
  const submitted = copilot().submit();
  await reply.started;
  reply.release();
  assert.equal(await submitted, "draft");
  assert.equal(copilot().error, null);
  await workflows().flush();
  assert.equal(workflows().currentId, second);
  assert.deepEqual(await nodeIds(second), ["g", "t"]);
  assert.equal((await names())[second], "Greeting");
});

test("a draft for a non-empty workflow opens its own without being stopped", async () => {
  useCopilot.setState({ appear: {} });
  graph().exec("Add node", { nodes: { keep: [null, { id: "keep", type: "flow", position: { x: 0, y: 0 }, data: { kind: "test", config: {} } }] }, edges: {} });
  const reply = delayed("copilotDescribe", draft);
  copilot().openComposer("describe", "Greet Maya.");
  const submitted = copilot().submit();
  await reply.started;
  reply.release();
  assert.equal(await submitted, "draft");
  assert.equal(copilot().error, null);
  assert.notEqual(workflows().currentId, second);
  await workflows().flush();
  assert.deepEqual(await nodeIds(workflows().currentId), ["g", "t"]);
  assert.deepEqual(await nodeIds(second), ["keep"]);
});

for (const [job, method] of [["edit", "copilotEdit"], ["fix", "copilotFix"]]) {
  test(`a${job === "edit" ? "n" : ""} ${job} proposal that arrives after switching workflows is not offered for review`, async () => {
    const reply = delayed(method, proposal);
    let pending;
    if (job === "edit") {
      copilot().openComposer("edit", "Add a node");
      pending = copilot().submit();
    } else {
      pending = copilot().fix();
    }
    await reply.started;
    await workflows().open(first);
    assert.equal(copilot().error?.message, SWITCHED_AWAY);
    reply.release();
    assert.ok(!(await pending));
    assert.equal(copilot().review, null);
    assert.equal(copilot().busy, null);
  });
}

// Cancel and switching away stop the backend request by its id (#102).
test("cancel stops the backend request it started", async () => {
  const reply = delayed("copilotDescribe", draft);
  const cancels = mock.method(api, "copilotCancel", async () => true);
  copilot().openComposer("describe", "Greet Maya.");
  const submitted = copilot().submit();
  await reply.started;
  const request = api.copilotDescribe.mock.calls[0].arguments[2];
  assert.match(request, /^copilot-/);
  copilot().cancel();
  assert.deepEqual(cancels.mock.calls.map((c) => c.arguments[0]), [request]);
  reply.release();
  assert.equal(await submitted, null);
  copilot().cancel();
  assert.equal(cancels.mock.callCount(), 1, "nothing left to cancel");
});

test("switching workflows stops the backend request too", async () => {
  const reply = delayed("copilotEdit", proposal);
  const cancels = mock.method(api, "copilotCancel", async () => true);
  copilot().openComposer("edit", "Add a node");
  const submitted = copilot().submit();
  await reply.started;
  await workflows().open(first);
  assert.equal(cancels.mock.callCount(), 1);
  assert.equal(cancels.mock.calls[0].arguments[0], api.copilotEdit.mock.calls[0].arguments[3]);
  reply.release();
  await submitted;
});

// Undo of a generated draft restores the name it replaced (#103).
test("undo and redo of a generated draft restore its name", async () => {
  copilot().openComposer("describe", "Greet Maya.");
  mock.method(api, "copilotDescribe", async () => draft);
  assert.equal(await copilot().submit(), "draft");
  const name = () => workflows().list.find((w) => w.id === second)?.name;
  assert.equal(name(), "Greeting");
  graph().undo();
  assert.deepEqual(graph().nodes, []);
  assert.equal(name(), "Untitled workflow 2");
  graph().redo();
  assert.equal(graph().nodes.length, 2);
  assert.equal(name(), "Greeting");
  graph().undo();
  await workflows().flush();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal((await names())[second], "Untitled workflow 2");
});

// Unsent prompt text belongs to the workflow it was written on (#118).
test("a new workflow doesn't inherit the last workflow's unsent prompt", async () => {
  const question = { kind: "question", message: "Who should it greet?" };
  mock.method(api, "copilotDescribe", async () => Promise.reject(question));
  copilot().openComposer("describe", "Record an invoice in Xero.");
  assert.equal(await copilot().submit(), null);
  assert.equal(copilot().error?.kind, "question");
  copilot().close();

  const third = await workflows().create("Untitled workflow 3");
  assert.equal(workflows().currentId, third);
  copilot().openComposer("describe");
  assert.equal(copilot().text, "", "the new canvas starts with a blank prompt");
  assert.equal(copilot().error, null);
  copilot().setText("Greet Maya.");
  copilot().close();

  await workflows().open(second);
  copilot().openComposer("describe");
  assert.equal(copilot().text, "Record an invoice in Xero.", "the old prompt is kept for its own workflow");
  await workflows().open(third);
  assert.equal(copilot().text, "Greet Maya.");
  await workflows().open(first);
  assert.equal(copilot().text, "");
});
