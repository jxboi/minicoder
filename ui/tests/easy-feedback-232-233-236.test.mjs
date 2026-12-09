// Run with node --test ui/tests/easy-feedback-232-233-236.test.mjs
// Covers easy feedback fixes #232, #233, #236.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { beforeEach, mock, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};

const server = await uiServer();

const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const {
  isNotionDestinationWait,
  isNotionWriteApprovalWait,
  NotionDestinationChoicesView,
  waitOptionLabel,
} = await server.ssrLoadModule("/src/preview/NotionDestinationChoices.tsx");
const { WaitCardView } = await server.ssrLoadModule("/src/preview/Waits.tsx");
const { ApprovalRowView } = await server.ssrLoadModule("/src/components/Inbox.tsx");
const { useWaits } = await server.ssrLoadModule("/src/store/waits.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");
const { EmptyCanvasView } = await server.ssrLoadModule("/src/canvas/Canvas.tsx");
const { OutputsEmptyView } = await server.ssrLoadModule("/src/preview/Outputs.tsx");
const { SAMPLE_TEMPLATE_ID, useBundles } = await server.ssrLoadModule("/src/store/bundles.ts");
const { useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");
const { TryConfirmationView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");

const h = React.createElement;

function openWait(key, message, options = ["Approve", "Reject"]) {
  return {
    workflowId: "wf-1",
    runId: "run-1",
    wait: {
      key,
      node: "notion",
      kind: "approval",
      message,
      options,
      since: Date.now(),
    },
  };
}

beforeEach(() => {
  mock.restoreAll();
  storage.clear();
  useWaits.setState({ list: [], busy: {}, drafts: {} });
  useBundles.setState({ busy: false, report: null, source: null, templateId: null, galleryOpen: false });
  useWorkflows.setState({ list: [], currentId: null, saveState: "saved" });
});

test("#232 labels destination step Choose destination with review-next note and uses specific Notion commit labels", async () => {
  const destWait = openWait(
    "notion/notion-write:destination:abc",
    "Choose where to create the new page in Acme. You'll review the write next.",
    ["Customer Feedback · Database · 2f1e9c4a0b7d4c1e9a553d2b8e6f7a10", "Roadmap · Database · 7c3d1b2a4e5f4a6b8c7d9e0f1a2b3c4d", "Cancel"],
  );
  assert.equal(isNotionDestinationWait(destWait), true);
  assert.equal(isNotionWriteApprovalWait(destWait), false);

  const previewDestHtml = renderToStaticMarkup(
    h(WaitCardView, {
      w: destWait,
      busy: false,
      since: "just now",
      number: 1,
      isShown: true,
      onOpenRun: () => {},
      onAnswer: () => {},
    }),
  );
  assert.ok(previewDestHtml.includes(">Choose destination<"));
  assert.ok(!previewDestHtml.includes("Waiting for a Notion destination"));
  assert.ok(previewDestHtml.includes("You&#x27;ll review the write next."));
  assert.ok(previewDestHtml.includes(">Customer Feedback<"));
  assert.ok(previewDestHtml.includes(">Roadmap<"));

  const inboxDestHtml = renderToStaticMarkup(
    h(ApprovalRowView, {
      w: destWait,
      workflow: "Outlook attention digest",
      busy: false,
      onOpenRun: () => {},
      onAnswer: () => {},
    }),
  );
  assert.ok(inboxDestHtml.includes(">Choose destination<"));
  assert.ok(inboxDestHtml.includes("You&#x27;ll review the write next."));
  assert.ok(inboxDestHtml.includes(">Roadmap<"));

  // Older destination wait without the review sentence still tells the user in the UI without duplicating newer waits.
  const legacyDestWait = openWait(
    "notion/notion-write:destination:legacy",
    "Choose where to create the new page in Acme.",
    ["Roadmap · Database · 7c3d1b2a4e5f4a6b8c7d9e0f1a2b3c4d", "Cancel"],
  );
  const legacyHtml = renderToStaticMarkup(
    h(NotionDestinationChoicesView, { w: legacyDestWait, busy: false, onAnswer: () => {} }),
  );
  assert.ok(legacyHtml.includes("You&#x27;ll review the write next."));
  assert.equal(previewDestHtml.match(/review the write next/g)?.length, 1);

  const createWait = openWait(
    "notion/notion-write:def",
    "Create one Notion page under “Roadmap”\nWorkspace: Acme (ws)\nTarget: 7c3d (data_source)\n\nTitle: Digest",
  );
  assert.equal(isNotionDestinationWait(createWait), false);
  assert.equal(isNotionWriteApprovalWait(createWait), true);
  assert.equal(waitOptionLabel(createWait, "Approve"), "Approve and create page");
  assert.equal(waitOptionLabel(createWait, "Reject"), "Reject");

  const createPreviewHtml = renderToStaticMarkup(
    h(WaitCardView, {
      w: createWait,
      busy: false,
      since: "just now",
      number: 1,
      isShown: true,
      onOpenRun: () => {},
      onAnswer: () => {},
    }),
  );
  assert.ok(createPreviewHtml.includes(">Approve and create page<"));
  assert.ok(createPreviewHtml.includes(">Reject<"));

  const createInboxHtml = renderToStaticMarkup(
    h(ApprovalRowView, {
      w: createWait,
      workflow: "Outlook attention digest",
      busy: false,
      onOpenRun: () => {},
      onAnswer: () => {},
    }),
  );
  assert.ok(createInboxHtml.includes("Approve and create page"));
  assert.ok(createInboxHtml.includes("Reject</button>"));

  const updateWait = openWait(
    "notion/notion-write:ghi",
    "Update Notion page “Export CSV”\nWorkspace: Acme (ws)\nTarget: a111 (page)\n\nProperty: Status",
  );
  assert.equal(waitOptionLabel(updateWait, "Approve"), "Approve and update page");

  const genericWait = openWait("ask", "Publish this note?");
  assert.equal(isNotionWriteApprovalWait(genericWait), false);
  assert.equal(waitOptionLabel(genericWait, "Approve"), "Approve");

  // Destination choice does not block on draft flush; final Approve flushes first.
  const answered = [];
  mock.method(api, "answerWait", async (_runId, _key, reply) => {
    answered.push(reply.choice);
  });
  mock.method(api, "listWaits", async () => []);
  const flush = mock.method(useWorkflows.getState(), "flush", async () => true);

  await useWaits.getState().answer(destWait, "Roadmap · Database · 7c3d1b2a4e5f4a6b8c7d9e0f1a2b3c4d");
  assert.equal(flush.mock.callCount(), 0);
  await useWaits.getState().answer(createWait, "Approve");
  assert.equal(flush.mock.callCount(), 1);
  assert.deepEqual(answered, ["Roadmap · Database · 7c3d1b2a4e5f4a6b8c7d9e0f1a2b3c4d", "Approve"]);
});

test("#233 empty canvas and empty Preview offer Try a sample workflow and Open editor without AI", async () => {
  const emptyCanvasHtml = renderToStaticMarkup(
    h(EmptyCanvasView, {
      busy: false,
      onDescribe: () => {},
      onTrySample: () => {},
      onBrowseTemplates: () => {},
    }),
  );
  assert.ok(emptyCanvasHtml.includes(">Describe a workflow<"));
  assert.ok(emptyCanvasHtml.includes("Try a sample workflow"));
  assert.ok(emptyCanvasHtml.includes("Browse templates"));

  const emptyPreviewHtml = renderToStaticMarkup(
    h(OutputsEmptyView, {
      emptyWorkflow: true,
      busy: false,
      onOpenEditor: () => {},
      onTrySample: () => {},
    }),
  );
  assert.ok(emptyPreviewHtml.includes(">Empty workflow<"));
  assert.ok(emptyPreviewHtml.includes("Try a sample workflow"));
  assert.ok(emptyPreviewHtml.includes("Open editor"));

  const noDisplayHtml = renderToStaticMarkup(
    h(OutputsEmptyView, {
      emptyWorkflow: false,
      busy: false,
      onOpenEditor: () => {},
      onTrySample: () => {},
    }),
  );
  assert.ok(noDisplayHtml.includes(">No results are shown here yet<"));
  assert.ok(noDisplayHtml.includes("Open editor"));
  assert.ok(!noDisplayHtml.includes("Try a sample workflow"));

  // Simulator starter loads Singapore Shift Brief without errors or blocking ImportSummary dialog.
  assert.equal(SAMPLE_TEMPLATE_ID, "shift-brief");
  const diskSample = JSON.parse(await readFile(new URL("../../docs/examples/cli/shift-brief.json", import.meta.url), "utf8"));
  await useBundles.getState().useSampleWorkflow();
  const openedId = useWorkflows.getState().currentId;
  assert.ok(openedId);
  assert.equal(useBundles.getState().report, null);
  const loaded = await api.loadWorkflow(openedId);
  assert.equal(loaded.name, diskSample.name);
  assert.equal(loaded.nodes.length, diskSample.nodes.length);
  assert.equal(loaded.edges.length, diskSample.edges.length);
});

test("#236 Try it confirmation shows persistent Practice submission saved and links to the saved record", () => {
  const viewed = [];
  const html = renderToStaticMarkup(
    h(TryConfirmationView, {
      done: {
        message: "Thanks, we got your message",
        record: {
          id: "rec-1",
          appId: "app-1",
          revision: 1,
          values: { name: "QA Visitor", email: "qa@example.test" },
          source: "practice",
          sourceRun: null,
          confirmation: "CONT-7K3QX",
          eventId: null,
          seats: 0,
          status: null,
          createdAt: Date.now(),
        },
      },
      onViewRecord: (c) => viewed.push(c),
      onAgain: () => {},
    }),
  );

  const bannerIdx = html.indexOf("Practice submission saved");
  const buttonIdx = html.indexOf("View practice record");
  const messageIdx = html.indexOf("Thanks, we got your message");
  assert.ok(bannerIdx >= 0);
  assert.ok(buttonIdx > bannerIdx);
  assert.ok(messageIdx > buttonIdx, "practice banner and link must appear above the guest-facing message");
  assert.ok(html.includes("CONT-7K3QX"));

  useMiniApps.getState().showRecord("CONT-7K3QX");
  assert.equal(useMiniApps.getState().tab, "records");
  assert.equal(useMiniApps.getState().recordSearch, "CONT-7K3QX");
  assert.deepEqual(viewed, []);
});
