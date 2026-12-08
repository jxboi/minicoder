// Run with node --test ui/tests/workflow-autosave.test.mjs
import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.document = new EventTarget();
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};
const server = await uiServer();
const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useGraph } = await server.ssrLoadModule("/src/store/graph.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");
const { useTriggers } = await server.ssrLoadModule("/src/store/triggers.ts");
const workflows = useWorkflows.getState;
const graph = useGraph.getState;
let a, b, c;

beforeEach(async () => {
  mock.restoreAll();
  storage.clear();
  useWorkflows.setState({ currentId: null, list: [], saveState: "saved" });
  a = await workflows().create("A");
  b = await workflows().create("B");
  c = await workflows().create("C");
  await workflows().open(a);
});

function edit(id) {
  const node = { id, type: "flow", position: { x: 0, y: 0 }, data: { kind: "test", config: {} } };
  graph().exec("Add node", { nodes: { [id]: [null, node] }, edges: {} });
}

function fail(method) {
  return mock.method(api, method, async () => { throw Error("Storage unavailable"); });
}

// Hold the first call until the test releases it. Subsequent calls run normally.
function delay(method) {
  const started = Promise.withResolvers();
  const gate = Promise.withResolvers();
  const original = api[method];
  const spy = mock.method(api, method);
  spy.mock.mockImplementationOnce(async (...args) => {
    started.resolve();
    await gate.promise;
    return original(...args);
  });
  return { started: started.promise, release: gate.resolve };
}

test("failed switch and creation retain the graph and undo history until retry", async () => {
  edit("first");
  const history = graph().past;
  const failure = fail("saveWorkflow");
  await workflows().open(b);
  assert.equal(workflows().saveState, "error");
  assert.equal(await workflows().create(), null);
  assert.equal((await api.listWorkflows()).length, 3);
  assert.equal(workflows().currentId, a);
  assert.equal(graph().past, history);
  failure.mock.restore();
  assert.equal(await workflows().flush(), true);
  assert.equal(workflows().saveState, "saved");
  await workflows().open(b);
  assert.equal(workflows().currentId, b);
  assert.deepEqual((await api.loadWorkflow(a)).nodes.map(n => n.id), ["first"]);
});

test("switch includes edits made during both the save and the destination load", async () => {
  edit("before");
  const write = delay("saveWorkflow");
  const load = delay("loadWorkflow");
  const switchToB = workflows().open(b);
  await write.started;
  edit("during-save");
  write.release();
  await load.started;
  edit("during-load");
  load.release();
  await switchToB;
  assert.equal(workflows().currentId, b);
  assert.deepEqual((await api.loadWorkflow(a)).nodes.map(n => n.id), ["before", "during-save", "during-load"]);
});

test("a late load cannot supersede the latest selection", async () => {
  const load = delay("loadWorkflow");
  const first = workflows().open(b);
  await load.started;
  await workflows().open(c);
  load.release();
  await first;
  assert.equal(workflows().currentId, c);
});

test("creation cleans up its empty destination if a later edit cannot save", async () => {
  const create = delay("createWorkflow");
  const opening = workflows().create("D");
  await create.started;
  edit("late");
  fail("saveWorkflow");
  create.release();
  assert.equal(await opening, null);
  assert.equal(workflows().currentId, a);
  assert.equal(workflows().saveState, "error");
  assert.equal((await api.listWorkflows()).length, 3);
});

test("trigger enable requires a save and disable still works during a save failure", async () => {
  edit("trigger");
  const write = fail("saveWorkflow");
  const enable = mock.method(api, "enableTriggers");
  await useTriggers.getState().toggle(a);
  assert.equal(enable.mock.callCount(), 0);
  useTriggers.setState({ byWorkflow: { [a]: { workflowId: a, enabled: true, triggers: [] } } });
  const disable = mock.method(api, "disableTriggers");
  await useTriggers.getState().toggle(a);
  assert.equal(disable.mock.callCount(), 1);
  assert.equal(write.mock.callCount(), 1);
});

test("confirmed deletion discards edits only after storage deletes the workflow", async () => {
  edit("unwritten");
  const history = graph().past;
  const write = fail("saveWorkflow");
  await workflows().flush();
  const deletion = fail("deleteWorkflow");
  await workflows().remove(a);
  assert.equal(workflows().currentId, a);
  assert.equal(graph().past, history);
  assert.equal(workflows().saveState, "error");
  deletion.mock.restore();
  await workflows().remove(a);
  assert.equal(write.mock.callCount(), 1);
  assert.notEqual(workflows().currentId, a);
  assert.equal(workflows().saveState, "saved");
  assert.ok(!(await api.listWorkflows()).some(w => w.id === a));
});

test("a failed startup leaves the saved workflow intact and one retry restores its selection", async () => {
  const list = await api.listWorkflows();
  const expectedId = workflows().currentId;
  useWorkflows.setState({ currentId: null, list: [] });
  const failed = Promise.withResolvers();
  const request = mock.method(api, "listWorkflows", () => failed.promise);
  const first = workflows().init();
  const second = workflows().init();
  assert.equal(request.mock.callCount(), 1);
  failed.reject({ error: "Service unavailable" });
  await Promise.all([first, second]);
  assert.deepEqual(workflows().startup, { status: "failed", message: "Service unavailable" });
  assert.equal(workflows().currentId, null);
  request.mock.restore();

  await workflows().retryStartup();
  assert.equal(workflows().startup.status, "loaded");
  assert.equal(workflows().currentId, expectedId);
  assert.deepEqual(workflows().list, list);
});
