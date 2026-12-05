import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createServer } from "vite";

const storage = new Map();
globalThis.window = new EventTarget();
globalThis.document = new EventTarget();
globalThis.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};
const server = await createServer({
  root: "ui",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());

const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useAi } = await server.ssrLoadModule("/src/store/ai.ts");
const { useCatalog } = await server.ssrLoadModule("/src/store/catalog.ts");

test("feedback is appended and only the urgent branch alerts", { timeout: 20000 }, async () => {
  await Promise.all([useAi.getState().load(), useCatalog.getState().load()]);
  const draft = await api.copilotDescribe(
    "I keep getting customer feedback and losing track of it. Can you set up something that keeps it all in one place and lets me know when something sounds urgent?",
    () => {},
  );
  const wf = { id: "feedback", name: draft.name, nodes: draft.nodes, edges: draft.edges };
  const routine = "It would be nice if exports included a date.";
  const urgent = "All our saved projects disappeared and nobody can log in.";
  for (const [message, label, expectedAlert] of [
    [routine, "normal", "skipped"],
    [urgent, "urgent", "done"],
  ]) {
    const events = [];
    const finished = Promise.withResolvers();
    await api.runWorkflow(wf, { message }, (event) => {
      events.push(event);
      if (event.type === "runFinished") finished.resolve(event);
    });
    assert.equal((await finished.promise).status, "succeeded");
    assert.equal(events.find(e => e.type === "nodeOutput" && e.node === "triage").outputs.out, label);
    assert.equal(events.find(e => e.type === "nodeFinished" && e.node === "alert").status, expectedAlert);
    assert.equal(events.find(e => e.type === "nodeFinished" && e.node === "save").status, "done");
  }
  assert.equal(storage.get("minicoder.dev.file:~/Minicoder/customer-feedback.txt"), `${routine}\n${urgent}\n`);
});
