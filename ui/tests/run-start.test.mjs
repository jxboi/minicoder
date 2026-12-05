import assert from "node:assert/strict";
import { after, beforeEach, test } from "node:test";
import { createServer } from "vite";

globalThis.window = new EventTarget();
globalThis.document = new EventTarget();
globalThis.localStorage = { getItem: () => null, setItem: () => {} };

const server = await createServer({
  root: "ui",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());

const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useRun } = await server.ssrLoadModule("/src/store/run.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");

beforeEach(() => useRun.getState().clear());

test("Stop cancels the run once startup completes", async (t) => {
  const launch = Promise.withResolvers();
  t.mock.method(api, "runWorkflow", () => launch.promise);
  const cancel = t.mock.method(api, "cancelRun", async () => true);
  useWorkflows.setState({ currentId: "workflow-a" });
  const started = useRun.getState().start();

  await useRun.getState().cancel();
  assert.equal(cancel.mock.callCount(), 0);
  launch.resolve("run-a");
  await started;

  assert.equal(cancel.mock.callCount(), 1);
  assert.deepEqual(cancel.mock.calls[0].arguments, ["run-a"]);
});

test("Switching workflows stops the old run even if it is still starting", async (t) => {
  const launch = Promise.withResolvers();
  t.mock.method(api, "runWorkflow", () => launch.promise);
  const cancel = t.mock.method(api, "cancelRun", async () => true);
  useWorkflows.setState({ currentId: "workflow-b" });
  const started = useRun.getState().start();

  useWorkflows.setState({ currentId: "workflow-c" });
  launch.resolve("run-b");
  await started;

  assert.deepEqual(cancel.mock.calls.map((call) => call.arguments), [["run-b"]]);
  assert.equal(useRun.getState().runId, null);
  assert.equal(useRun.getState().status, "idle");
});
