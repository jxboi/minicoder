// Run with node --test ui/tests/medium-feedback-231-246.test.mjs
// Covers medium-difficulty, low-risk feedback fixes #231, #234, #235, #237, #241, #243, #245, #246.
import assert from "node:assert/strict";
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
  notionWriteNodeOutcome,
  notionWriteOutcomeFromNodes,
  notionOutcomeTone,
} = await server.ssrLoadModule("/src/lib/notion-outcome.ts");
const { Recorder, summarize } = await server.ssrLoadModule("/src/lib/trace.ts");
const { RunOutcomeNoticeView } = await server.ssrLoadModule("/src/preview/Outputs.tsx");
const { filterHistoryRuns, HistoryRowView } = await server.ssrLoadModule("/src/preview/History.tsx");
const { TestRowView } = await server.ssrLoadModule("/src/preview/Tests.tsx");
const {
  EditTestView,
  collectInputLeaves,
  updateJsonPointer,
  summarizeTestChanges,
} = await server.ssrLoadModule("/src/preview/SaveTest.tsx");
const { useTests } = await server.ssrLoadModule("/src/store/tests.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");
const {
  LiveWebhookLinksView,
  webhookSampleCurl,
  LiveUnpublishedChangesView,
} = await server.ssrLoadModule("/src/components/Routine.tsx");
const {
  TemplateGalleryView,
  filterTemplates,
} = await server.ssrLoadModule("/src/components/Bundles.tsx");
const {
  EventLinkedFormsView,
  linkedMiniAppsForEvent,
} = await server.ssrLoadModule("/src/components/Events.tsx");
const { MiniAppGalleryView } = await server.ssrLoadModule("/src/components/MiniAppGallery.tsx");
const { OrganizerContactFieldView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const { useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");

const h = React.createElement;

function sampleRunSummary(overrides = {}) {
  return {
    id: "run-1",
    workflowId: "wf-1",
    startedAt: Date.now() - 60_000,
    durationMs: 120,
    status: "succeeded",
    input: { name: "Ada" },
    tokens: 0,
    ...overrides,
  };
}

const springWorkshopEvent = {
  id: "ev-1",
  name: "Spring Workshop",
  startsAt: Date.UTC(2026, 4, 15, 14, 0),
  endsAt: Date.UTC(2026, 4, 15, 16, 0),
  timeZone: "UTC",
  allDay: false,
  location: "Room B",
  description: "",
  quota: 25,
  countMode: "submissions",
  countField: null,
  registration: "open",
  opensAt: null,
  closesAt: null,
  seats: 3,
  createdAt: 1,
  updatedAt: 1,
};

beforeEach(() => {
  mock.restoreAll();
  storage.clear();
  useTests.setState({ byWorkflow: {}, reports: {}, running: {}, draft: null, editing: null, capturing: null });
  useMiniApps.setState({ galleryPreset: null });
});

test("#231 surfaces plain-language Notion approval outcomes separately from run status", () => {
  assert.equal(
    notionWriteNodeOutcome("output.notion_create_page", {
      status: "done",
      outputs: { out: { status: "written" } },
      logs: [],
    }),
    "Approved · Notion page created",
  );
  assert.equal(
    notionWriteNodeOutcome("output.notion_update_page", {
      status: "done",
      outputs: { out: { status: "written" } },
      logs: [],
    }),
    "Approved · Notion page updated",
  );
  assert.equal(
    notionWriteNodeOutcome("output.notion_create_page", {
      status: "done",
      outputs: { out: { status: "rejected" } },
      logs: ["Rejected Notion write."],
    }),
    "Rejected · nothing was written",
  );
  assert.equal(
    notionWriteNodeOutcome("output.notion_create_page", {
      status: "done",
      outputs: { out: { status: "rejected" } },
      logs: ["Destination selection cancelled. Nothing was written to Notion."],
    }),
    "Cancelled · nothing was written",
  );
  assert.equal(
    notionWriteNodeOutcome("output.notion_create_page", {
      status: "failed",
      error: "403 Forbidden",
      logs: ["Approved Notion write."],
    }),
    "Approved · write failed",
  );
  assert.equal(
    notionWriteNodeOutcome("output.notion_create_page", {
      status: "failed",
      error: "Request timed out; delivery is uncertain.",
      logs: ["Approved Notion write."],
    }),
    "Approved · delivery uncertain",
  );
  assert.equal(
    notionWriteNodeOutcome("output.notion_create_page", {
      status: "failed",
      error: "Missing parent",
      logs: [],
    }),
    undefined,
  );

  assert.equal(notionOutcomeTone("Approved · Notion page created"), "ok");
  assert.equal(notionOutcomeTone("Rejected · nothing was written"), "muted");
  assert.equal(notionOutcomeTone("Approved · write failed"), "danger");

  const combined = notionWriteOutcomeFromNodes(
    [
      { id: "n1", kind: "output.notion_create_page", label: "Create summary" },
      { id: "n2", kind: "output.notion_update_page", label: "Update log" },
    ],
    {
      n1: { status: "done", outputs: { out: { status: "written" } }, logs: [] },
      n2: { status: "done", outputs: { out: { status: "rejected" } }, logs: [] },
    },
  );
  assert.equal(combined, "Create summary: Approved · Notion page created; Update log: Rejected · nothing was written");

  const rec = new Recorder(
    {
      id: "wf-notion",
      name: "Notion flow",
      nodes: [{ id: "w1", kind: "output.notion_create_page", label: "Save", position: { x: 0, y: 0 }, config: {} }],
      edges: [],
    },
    null,
    null,
  );
  rec.apply({ type: "runStarted", runId: "run-rejected", nodes: ["w1"] });
  rec.apply({ type: "nodeOutput", node: "w1", outputs: { out: { status: "rejected" } } });
  rec.apply({ type: "nodeFinished", node: "w1", status: "done", durationMs: 12 });
  rec.apply({ type: "runFinished", runId: "run-rejected", status: "succeeded", durationMs: 15 });
  const summary = summarize(rec.finish());
  assert.equal(summary.status, "succeeded");
  assert.equal(summary.outcome, "Rejected · nothing was written");

  const noticeHtml = renderToStaticMarkup(h(RunOutcomeNoticeView, { outcome: "Approved · write failed" }));
  assert.ok(noticeHtml.includes("Approved · write failed"));
  assert.ok(noticeHtml.includes('data-run-outcome="danger"'));

  const rowHtml = renderToStaticMarkup(
    h(HistoryRowView, {
      run: sampleRunSummary({ status: "succeeded", outcome: "Rejected · nothing was written" }),
      number: 4,
      when: "1m ago",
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
  assert.ok(rowHtml.includes("Rejected · nothing was written"));
  assert.ok(rowHtml.includes('data-notion-outcome="muted"'));
});

test("#234 makes New from template searchable with task and No setup needed filters", () => {
  const templates = [
    {
      id: "workshop-signup",
      name: "Workshop sign-up",
      description: "Public RSVP form with confirmation display",
      nodeCount: 2,
      subWorkflows: [],
      requires: { nodeKinds: ["trigger.form", "output.display"], connections: [], mcpServers: [], models: [] },
      outlookMessageText: false,
      gmailMessageText: false,
    },
    {
      id: "echo-hook",
      name: "Echo hook",
      description: "Webhook receiver that replies with parsed JSON",
      nodeCount: 2,
      subWorkflows: [],
      requires: { nodeKinds: ["trigger.webhook", "output.display"], connections: [], mcpServers: [], models: [] },
      outlookMessageText: false,
      gmailMessageText: false,
    },
    {
      id: "outlook-notion",
      name: "Outlook attention digest",
      description: "Summarize mail and draft a Notion page with AI",
      nodeCount: 4,
      subWorkflows: [],
      requires: {
        nodeKinds: ["trigger.schedule", "data.outlook_mail", "output.notion_create_page", "ai.summarize"],
        connections: [{ name: "outlook", kind: "oauth" }, { name: "notion", kind: "bearer" }],
        mcpServers: [],
        models: ["openai/gpt-4.1"],
      },
      outlookMessageText: false,
      gmailMessageText: false,
    },
  ];

  assert.deepEqual(
    filterTemplates(templates, { query: "", category: "all", noSetup: true }).map((t) => t.id),
    ["workshop-signup", "echo-hook"],
  );
  assert.deepEqual(
    filterTemplates(templates, { query: "rsvp", category: "forms", noSetup: true }).map((t) => t.id),
    ["workshop-signup"],
  );
  assert.deepEqual(
    filterTemplates(templates, { query: "", category: "notion", noSetup: false }).map((t) => t.id),
    ["outlook-notion"],
  );
  assert.deepEqual(
    filterTemplates(templates, { query: "", category: "ai", noSetup: false }).map((t) => t.id),
    ["outlook-notion"],
  );

  const html = renderToStaticMarkup(
    h(TemplateGalleryView, {
      templates,
      error: null,
      onClose: () => {},
    }),
  );
  assert.ok(html.includes('data-template-search'));
  assert.ok(html.includes("No setup needed"));
  assert.ok(html.includes(">Forms<"));
  assert.ok(html.includes(">Notion<"));
  assert.ok(html.includes("Needs nothing to set up"));
  assert.ok(html.includes("Uses an AI provider"));
});

test("#235 surfaces linked sign-up forms separately on Events and preselects Event sign-up creation", () => {
  const mkApp = (id, name, slug, event, published = false) => ({
    id,
    name,
    slug,
    fields: [],
    settings: {
      description: "",
      submitLabel: "Submit",
      thanks: "Thanks",
      confirmation: { prefix: "", style: "random" },
      event,
      count: null,
      accessCode: "",
      maxPerMinute: 0,
      respond: "right away",
      contact: null,
    },
    published,
    liveRevision: null,
    draftChanged: false,
    pausedAt: null,
    createdAt: 1,
    updatedAt: 1,
  });

  const apps = [
    mkApp("app-1", "Workshop RSVP", "workshop-rsvp", { mode: "one", eventId: "ev-1" }, true),
    mkApp("app-2", "Multi session", "multi-session", { mode: "guest_picks", eventIds: ["ev-2", "ev-1"] }, false),
    mkApp("app-other", "Other event", "other", { mode: "one", eventId: "ev-99" }, true),
  ];

  assert.deepEqual(
    linkedMiniAppsForEvent(apps, "ev-1").map((a) => a.id),
    ["app-1", "app-2"],
  );

  const emptyHtml = renderToStaticMarkup(
    h(EventLinkedFormsView, {
      appsState: "ready",
      linkedApps: [],
      onCreateForm: () => {},
      onOpenApp: () => {},
    }),
  );
  assert.ok(emptyHtml.includes("No sign-up form is linked to this event yet"));
  assert.ok(emptyHtml.includes("Create sign-up form"));

  const linkedHtml = renderToStaticMarkup(
    h(EventLinkedFormsView, {
      appsState: "ready",
      linkedApps: [apps[0], apps[1]],
      onCreateForm: () => {},
      onOpenApp: () => {},
    }),
  );
  assert.ok(linkedHtml.includes("Linked sign-up forms"));
  assert.ok(linkedHtml.includes("Workshop RSVP"));
  assert.ok(linkedHtml.includes(">Published<"));
  assert.ok(linkedHtml.includes(">Draft<"));

  useMiniApps.getState().openGalleryForEvent("ev-1");
  assert.deepEqual(useMiniApps.getState().galleryPreset, { picked: "event_signup", eventId: "ev-1" });

  const galleryHtml = renderToStaticMarkup(
    h(MiniAppGalleryView, {
      yours: [],
      events: [springWorkshopEvent],
      picked: "event_signup",
      name: null,
      eventIds: ["ev-1"],
      eventId: "ev-1",
      eventError: null,
      busy: false,
      onClose: () => {},
      onPick: () => {},
      onNameChange: () => {},
      onToggleEvent: () => {},
      onEventChange: () => {},
      onCreate: () => {},
      onRenameTemplate: async () => {},
      onDeleteTemplate: async () => {},
    }),
  );
  assert.ok(galleryHtml.includes("Event sign-up"));
  assert.ok(galleryHtml.includes("Spring Workshop"));
  assert.ok(galleryHtml.includes('<option value="ev-1" selected="">'));
});

test("#237 shows published Webhook URLs, sample curl, and local-only guidance without exposing secrets", () => {
  const hook = {
    node: "hook-1",
    label: "Order hook",
    method: "POST",
    url: "http://127.0.0.1:4321/hooks/orders",
    hasSecret: true,
    deliveryIdHeader: "X-Delivery-Id",
    sampleBody: '{"order":"ORD-1","token":"[masked]"}',
  };
  const curl = webhookSampleCurl(hook);
  assert.ok(curl.includes("curl -X POST 'http://127.0.0.1:4321/hooks/orders'"));
  assert.ok(curl.includes("-H 'x-webhook-secret: <your-secret>'"));
  assert.ok(curl.includes("-H 'X-Delivery-Id: <unique-id>'"));
  assert.ok(curl.includes("[masked]"));

  const getCurl = webhookSampleCurl({ ...hook, method: "GET", hasSecret: false, deliveryIdHeader: undefined, sampleBody: undefined });
  assert.ok(getCurl.startsWith("curl -X GET 'http://127.0.0.1:4321/hooks/orders'"));
  assert.ok(!getCurl.includes("content-type"));

  const html = renderToStaticMarkup(
    h(LiveWebhookLinksView, {
      webhooks: [hook],
      paused: false,
      online: true,
    }),
  );
  assert.ok(html.includes(">POST<"));
  assert.ok(html.includes("http://127.0.0.1:4321/hooks/orders"));
  assert.ok(html.includes("This computer only"));
  assert.ok(html.includes("Copy URL"));
  assert.ok(html.includes("Copy sample"));
  assert.ok(html.includes("the secret stays hidden here"));
  // The badge is the one local-only warning; the restatement below is gone (#359).
  assert.ok(!html.includes("endpoints work on this computer only"));
});

test("#241 filters History by status and search query while preserving original run numbers", () => {
  const runs = [
    sampleRunSummary({ id: "r5", status: "succeeded", input: { email: "latest@example.com" } }),
    sampleRunSummary({
      id: "r4",
      status: "waiting",
      trigger: { kind: "trigger.form", node: "f1", detail: "POST /forms/signup" },
      input: { guest: "Bob" },
    }),
    sampleRunSummary({
      id: "r3",
      status: "failed",
      error: "SMTP timed out",
      outcome: "Approved · write failed",
      input: { guest: "Alice" },
    }),
    sampleRunSummary({ id: "r2", status: "succeeded", outcome: "Rejected · nothing was written", input: { guest: "Cara" } }),
    sampleRunSummary({ id: "r1", status: "failed", error: "Bad payload", input: { guest: "Dan" } }),
  ];

  const failedOnly = filterHistoryRuns(runs, "failed", "");
  assert.deepEqual(
    failedOnly.map((item) => [item.run.id, item.number]),
    [
      ["r3", 3],
      ["r1", 1],
    ],
  );

  const waitingOnly = filterHistoryRuns(runs, "waiting", "");
  assert.deepEqual(
    waitingOnly.map((item) => [item.run.id, item.number]),
    [["r4", 4]],
  );

  assert.deepEqual(
    filterHistoryRuns(runs, "all", "#3").map((item) => [item.run.id, item.number]),
    [["r3", 3]],
  );
  assert.deepEqual(
    filterHistoryRuns(runs, "failed", "SMTP").map((item) => [item.run.id, item.number]),
    [["r3", 3]],
  );
  assert.deepEqual(
    filterHistoryRuns(runs, "all", "Rejected · nothing was written").map((item) => item.number),
    [2],
  );
  assert.deepEqual(
    filterHistoryRuns(runs, "waiting", "POST /forms/signup").map((item) => item.number),
    [4],
  );
});

test("#243 supports editing saved tests in place, tracks changes, preserves redactions, and reruns against draft", async () => {
  const baseTest = {
    id: "case-1",
    workflowId: "wf-1",
    name: "Wrong test label",
    triggerNode: "form-1",
    input: { headers: { authorization: "[redacted]" }, body: { email: "ada@example.com", count: 2 } },
    redacted: ["/headers/authorization"],
    expectations: [{ kind: "shown", node: "out-1", title: "Receipt", value: "Hello ada@example.com" }],
    sourceRunId: "run-1",
    createdAt: 100,
    updatedAt: 100,
    deletedNodes: [],
  };

  const leaves = collectInputLeaves(baseTest.input);
  assert.equal(leaves.find((l) => l.path === "/headers/authorization")?.value, "[redacted]");
  const editedInput = updateJsonPointer(baseTest.input, "/body/email", "grace@example.com");
  const diffLines = summarizeTestChanges(
    baseTest,
    "Updated signup check",
    editedInput,
    new Set(["/headers/authorization", "/body/email"]),
    [{ kept: true, exp: { kind: "shown", node: "out-1", title: "Receipt", value: "Hello grace@example.com" } }],
    (id) => (id === "out-1" ? "Display receipt" : id),
  );
  assert.ok(diffLines.some((line) => line.includes("Wrong test label") && line.includes("Updated signup check")));
  assert.ok(diffLines.some((line) => line.includes("Hide input /body/email in saved test")));
  assert.ok(diffLines.some((line) => line.includes("Display receipt")));

  const rowHtml = renderToStaticMarkup(
    h(TestRowView, {
      test: baseTest,
      result: undefined,
      running: false,
      show: false,
      detailId: "detail-1",
      label: (id) => (id === "form-1" ? "Registration" : id),
      onToggle: () => {},
      onRun: () => {},
      onEdit: () => {},
      onDelete: () => {},
    }),
  );
  assert.ok(rowHtml.includes('data-edit-test="case-1"'));

  useTests.setState({ byWorkflow: { "wf-1": [baseTest] } });
  const editHtml = renderToStaticMarkup(
    h(EditTestView, {
      test: baseTest,
      running: false,
      label: (id) => (id === "form-1" ? "Registration" : id === "out-1" ? "Display receipt" : id),
      portsForNode: () => ["true", "false"],
      onClose: () => {},
      onSave: async () => true,
    }),
  );
  assert.ok(editHtml.includes(">Edit test<"));
  assert.ok(editHtml.includes("[redacted]"));
  assert.ok(editHtml.includes("Original redaction is preserved"));
  assert.ok(editHtml.includes("Save &amp; run test"));

  const savedCalls = [];
  const runCalls = [];
  useWorkflows.setState({ currentId: "wf-1" });
  mock.method(useWorkflows.getState(), "flush", async () => true);
  mock.method(api, "saveTest", async (payload) => {
    savedCalls.push(payload);
    return {
      ...baseTest,
      name: payload.name,
      input: payload.input,
      redacted: [...new Set([...baseTest.redacted, ...payload.redact])],
      expectations: payload.expectations,
      updatedAt: 200,
    };
  });
  mock.method(api, "runTests", async (workflowId, testIds) => {
    runCalls.push({ workflowId, testIds });
    return { workflowId, passed: 1, failed: 0, cases: [{ testId: "case-1", name: "Updated signup check", passed: true, assertions: [] }] };
  });
  mock.method(api, "listTests", async () => [
    {
      ...baseTest,
      name: "Updated signup check",
      input: editedInput,
      expectations: [{ kind: "shown", node: "out-1", title: "Receipt", value: "Hello grace@example.com" }],
      updatedAt: 200,
    },
  ]);

  const ok = await useTests.getState().update(baseTest, {
    name: "Updated signup check",
    input: editedInput,
    redact: ["/headers/authorization"],
    expectations: [{ kind: "shown", node: "out-1", title: "Receipt", value: "Hello grace@example.com" }],
  });
  assert.equal(ok, true);
  assert.equal(savedCalls.length, 1);
  assert.equal(savedCalls[0].id, "case-1");
  assert.equal(useTests.getState().editing, null);
  assert.equal(useTests.getState().byWorkflow["wf-1"].length, 1);
  assert.equal(useTests.getState().byWorkflow["wf-1"][0].name, "Updated signup check");
  assert.deepEqual(runCalls, [{ workflowId: "wf-1", testIds: ["case-1"] }]);
});

test("#245 summarizes unpublished revision changes in Live before republishing without leaking secrets", () => {
  const html = renderToStaticMarkup(
    h(LiveUnpublishedChangesView, {
      nextRevision: 2,
      changes: {
        layoutOnly: false,
        items: [
          {
            kind: "trigger",
            change: "changed",
            target: "Incoming hook",
            details: ["Signing secret: updated (masked)", "Path: “orders” → “orders-v2”"],
          },
          {
            kind: "output",
            change: "added",
            target: "Reply",
            details: ["Display"],
          },
        ],
      },
      busy: false,
      canPublish: true,
      onPublish: () => {},
      defaultOpen: true,
    }),
  );
  assert.ok(html.includes("2 changes"));
  assert.ok(html.includes("data-review-changes"));
  assert.ok(html.includes(">Hide changes<"));
  assert.ok(html.includes(">Publish r2<"));
  assert.ok(html.includes("Signing secret: updated (masked)"));
  assert.ok(html.includes(">Trigger<"));
  assert.ok(html.includes(">Output<"));
  assert.ok(html.includes("Incoming hook"));

  const layoutOnlyHtml = renderToStaticMarkup(
    h(LiveUnpublishedChangesView, {
      nextRevision: 2,
      changes: { layoutOnly: true, items: [] },
      busy: false,
      canPublish: true,
      onPublish: () => {},
    }),
  );
  assert.ok(layoutOnlyHtml.includes("Layout moved"));
  assert.ok(layoutOnlyHtml.includes(">Review changes<"));
});

test("#246 exposes optional Organizer contact setting on Mini Apps for failure guidance", () => {
  const html = renderToStaticMarkup(
    h(OrganizerContactFieldView, {
      value: "events@example.org",
      onChange: () => {},
    }),
  );
  assert.ok(html.includes("Organizer contact"));
  assert.ok(html.includes("Shown to guests with their reference if a connected workflow fails"));
  assert.ok(html.includes("events@example.org"));
});
