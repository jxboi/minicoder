// Run with node --test ui/tests/command-run-and-history.test.mjs
// Command menu Run uses Preview's visible inputs and validation (#163),
// and Run History requires explicit confirmation before deleting a run (#164).
import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};

const server = await uiServer();

const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useGraph } = await server.ssrLoadModule("/src/store/graph.ts");
const { runFromForm, usePreview } = await server.ssrLoadModule("/src/store/preview.ts");
const { useRun } = await server.ssrLoadModule("/src/store/run.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");
const { HistoryRowView } = await server.ssrLoadModule("/src/preview/History.tsx");

const h = React.createElement;

function setupShoutWorkflow(wfId = "wf-shout") {
  useWorkflows.setState({ currentId: wfId, list: [{ id: wfId, name: "Shout", nodeCount: 2, triggersEnabled: false }] });
  useGraph.setState({
    nodes: [
      {
        id: "t1",
        type: "flow",
        position: { x: 0, y: 0 },
        data: {
          kind: "trigger.form",
          label: "Form",
          config: {
            fields: [{ label: "Text", name: "text", type: "text", required: true, value: "hello" }],
          },
        },
      },
      {
        id: "o1",
        type: "flow",
        position: { x: 200, y: 0 },
        data: { kind: "output.display", label: "Display", config: {} },
      },
    ],
    edges: [],
  });
}

beforeEach(() => {
  mock.restoreAll();
  storage.clear();
  useRun.getState().clear();
  usePreview.setState({ values: {}, opened: null, comparing: null, picked: [], runs: [] });
});

test("runFromForm uses typed Preview inputs instead of trigger defaults (#163)", async () => {
  setupShoutWorkflow("wf-shout-1");
  const started = [];
  mock.method(api, "runWorkflow", async (_wf, input) => {
    started.push(input);
    return "run-1";
  });

  usePreview.getState().setValue("text", "orchid");
  runFromForm();
  await new Promise((r) => setTimeout(r, 0));

  assert.equal(started.length, 1);
  assert.deepEqual({ ...started[0] }, { text: "orchid" });
});

test("runFromForm blocks invalid Preview inputs without starting a run (#163)", async () => {
  setupShoutWorkflow("wf-shout-2");
  const started = [];
  mock.method(api, "runWorkflow", async (_wf, input) => {
    started.push(input);
    return "run-2";
  });

  usePreview.getState().setValue("text", "   ");
  runFromForm();
  await new Promise((r) => setTimeout(r, 0));

  assert.equal(started.length, 0);
  assert.equal(useRun.getState().status, "idle");
});

test("HistoryRowView keeps Replay one-click and gates deletion behind explicit confirmation (#164)", () => {
  const run = {
    id: "run-42",
    workflowId: "wf-1",
    status: "succeeded",
    startedAt: Date.now() - 10_000,
    durationMs: 18,
    tokens: 0,
    input: { text: "orchid" },
    error: null,
    fromNode: null,
    trigger: null,
  };

  const idleHtml = renderToStaticMarkup(
    h(HistoryRowView, {
      run,
      number: 2,
      when: "just now",
      opened: false,
      picked: false,
      confirming: false,
      onOpen: () => {},
      onTogglePick: () => {},
      onReplay: () => {},
      onStartConfirm: () => {},
      onCancelConfirm: () => {},
      onDelete: () => {},
    }),
  );
  assert.ok(idleHtml.includes('title="Replay with the same input"'));
  // The flask only reopened the run, like clicking it; it's gone (#334).
  assert.ok(!idleHtml.includes('title="Review run for a saved test"'));
  assert.ok(idleHtml.includes('title="Delete this run"'));
  assert.ok(!idleHtml.includes("Delete #2"));

  const confirmingHtml = renderToStaticMarkup(
    h(HistoryRowView, {
      run,
      number: 2,
      when: "just now",
      opened: false,
      picked: false,
      confirming: true,
      onOpen: () => {},
      onTogglePick: () => {},
      onReplay: () => {},
      onStartConfirm: () => {},
      onCancelConfirm: () => {},
      onDelete: () => {},
    }),
  );
  assert.ok(confirmingHtml.includes('data-confirming="true"'));
  assert.ok(confirmingHtml.includes('aria-label="Confirm delete run #2"'));
  assert.ok(confirmingHtml.includes(">Delete #2<"));
  assert.ok(confirmingHtml.includes(">Keep<"));
});

test("History reports a failed load, then recovers without reopening Preview", async () => {
  setupShoutWorkflow("failed-history");
  const run = { id: "saved-run", workflowId: "failed-history", status: "succeeded", input: { text: "orchid" } };
  const list = mock.method(api, "listRuns", async () => [run]);
  list.mock.mockImplementationOnce(async () => { throw { error: "Service unavailable" }; });

  await usePreview.getState().refresh();
  assert.equal(usePreview.getState().historyError, "Service unavailable");
  assert.deepEqual(usePreview.getState().runs, []);

  await usePreview.getState().refresh();
  assert.equal(usePreview.getState().historyError, null);
  assert.deepEqual(usePreview.getState().runs, [run]);
});

test("a late History failure cannot hide runs for the selected workflow", async () => {
  setupShoutWorkflow("slow-history");
  const pending = Promise.withResolvers();
  const run = { id: "saved-run", workflowId: "current-history", status: "succeeded", input: { text: "orchid" } };
  const list = mock.method(api, "listRuns", async () => [run]);
  list.mock.mockImplementationOnce(() => pending.promise);

  const previous = usePreview.getState().refresh();
  setupShoutWorkflow("current-history");
  await usePreview.getState().refresh();
  pending.reject({ error: "Service unavailable" });
  await previous;

  assert.equal(usePreview.getState().historyError, null);
  assert.deepEqual(usePreview.getState().runs, [run]);
});
