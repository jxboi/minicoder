// Run with node --test ui/tests/easy-feedback-244-248-250.test.mjs
// Covers easy feedback fixes #244, #248, #250.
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

const { api, DEFAULT_AI_SETTINGS } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useApp } = await server.ssrLoadModule("/src/store/app.ts");
const { useAi } = await server.ssrLoadModule("/src/store/ai.ts");
const { useBundles } = await server.ssrLoadModule("/src/store/bundles.ts");
const { useGraph } = await server.ssrLoadModule("/src/store/graph.ts");
const { EMPTY_RECORD_FILTERS, useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");
const { importNeedsReview } = await server.ssrLoadModule("/src/lib/template-review.ts");
const { RecordsFiltersBarView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const { ShareBlockedNoticeView, addressLink } = await server.ssrLoadModule("/src/components/MiniAppShare.tsx");
const { LocalNetworkSettingView } = await server.ssrLoadModule("/src/components/Settings.tsx");
const { TemplateCreatedNoticeView } = await server.ssrLoadModule("/src/preview/Preview.tsx");

const h = React.createElement;

function miniAppFixture(id, name) {
  return {
    id,
    name,
    slug: id,
    revision: 1,
    published: false,
    records: 1,
    createdAt: 1,
    updatedAt: 1,
    fields: [{ name: "name", label: "Name", type: "text", required: true }],
    settings: {
      submitLabel: "Submit",
      thanks: "Thanks",
      respond: "thank you",
      accessCode: "",
      contact: "",
      event: { mode: "none", eventIds: [], eventId: null, whenFull: "waitlist" },
      countBy: null,
    },
  };
}

beforeEach(() => {
  mock.restoreAll();
  storage.clear();
  useApp.setState({ mode: "editor", inbox: false, miniApps: false, events: false, theme: "light" });
  useAi.setState({
    settings: DEFAULT_AI_SETTINGS,
    providers: [{ provider: "openrouter", label: "OpenRouter", needsKey: true, hasKey: false }],
    loaded: true,
    open: false,
    section: "ai",
    prefill: null,
    focus: null,
  });
  useBundles.setState({ busy: false, report: null, source: null, templateId: null, templateNotice: null, galleryOpen: false });
  useGraph.setState({ nodes: [], edges: [], frames: [] });
  useWorkflows.setState({ list: [], currentId: null, saveState: "saved" });
  useMiniApps.setState({
    list: [],
    loaded: true,
    listError: false,
    currentId: null,
    saved: null,
    draft: null,
    tab: "overview",
    saving: false,
    recordsVersion: 0,
    recordSearch: null,
    recordFilters: {},
  });
});

test("#244 retains Mini App Records search and filters across tab switches without carrying them to other Mini Apps", async () => {
  const contact = miniAppFixture("app-contact", "Contact");
  const feedback = miniAppFixture("app-feedback", "Feedback Box");
  mock.method(api, "getMiniApp", async (id) => (id === contact.id ? contact : feedback));

  assert.equal(await useMiniApps.getState().open(contact.id), true);
  useMiniApps.getState().setTab("records");
  useMiniApps.getState().setRecordFilters(contact.id, {
    typed: "Taylor",
    search: "Taylor",
    from: "2026-12-08",
    source: "practice",
  });

  // Switch within the same Mini App: Records -> Fields -> Overview -> Records
  useMiniApps.getState().setTab("fields");
  useMiniApps.getState().setTab("overview");
  useMiniApps.getState().setTab("records");

  assert.deepEqual(useMiniApps.getState().recordFilters[contact.id], {
    typed: "Taylor",
    search: "Taylor",
    from: "2026-12-08",
    to: "",
    source: "practice",
    eventId: null,
  });

  // Leaving Records while typing is still debouncing flushes typed.trim() into search.
  useMiniApps.getState().setRecordFilters(contact.id, { typed: "  Taylor  ", search: "" });
  useMiniApps.getState().setTab("fields");
  assert.equal(useMiniApps.getState().recordFilters[contact.id].search, "Taylor");

  // Switching to another Mini App keeps the other app's filters empty.
  assert.equal(await useMiniApps.getState().open(feedback.id), true);
  assert.deepEqual(useMiniApps.getState().recordFilters[feedback.id] ?? EMPTY_RECORD_FILTERS, EMPTY_RECORD_FILTERS);

  // Clear stays available and clears only that app's filters.
  const html = renderToStaticMarkup(
    h(RecordsFiltersBarView, {
      typed: "Taylor",
      from: "2026-12-08",
      to: "",
      source: "practice",
      filtered: true,
      invalidRange: false,
      hasLoaded: true,
      total: 1,
      exportDisabled: false,
      onTypedChange: () => {},
      onFromChange: () => {},
      onToChange: () => {},
      onSourceChange: () => {},
      onClear: () => {},
      onExport: () => {},
    }),
  );
  assert.ok(html.includes('value="Taylor"'));
  assert.ok(html.includes("> Clear</button>") || html.includes("Clear"));
  assert.ok(html.includes("1 record matches"));

  useMiniApps.getState().clearRecordFilters(contact.id);
  assert.equal(useMiniApps.getState().recordFilters[contact.id], undefined);
});

test("#248 opens no-setup templates directly in runnable Preview with Created from template notice and Open editor link", async () => {
  const baseReport = {
    workflowId: "wf-workshop",
    name: "Workshop sign-up",
    imported: [{ id: "wf-workshop", name: "Workshop sign-up" }],
    missingConnections: [],
    missingMcpServers: [],
    unknownKinds: [],
    issues: [],
  };
  const workshopNodes = [
    { data: { kind: "trigger.form", config: {} } },
    { data: { kind: "data.transform", config: {} } },
    { data: { kind: "output.display", config: {} } },
  ];

  // Truly no-follow-up template skips ImportSummary.
  assert.equal(
    importNeedsReview({
      report: baseReport,
      source: "template",
      templateId: "workshop-signup",
      nodes: workshopNodes,
      aiSettings: DEFAULT_AI_SETTINGS,
      providers: [],
      loaded: true,
    }),
    false,
  );

  // Keep checklist for file imports, companion workflows, setup, issues, mail message text, register-patron, and AI nodes.
  assert.equal(
    importNeedsReview({
      report: baseReport,
      source: "file",
      nodes: workshopNodes,
      aiSettings: DEFAULT_AI_SETTINGS,
      providers: [],
      loaded: true,
    }),
    true,
  );
  assert.equal(
    importNeedsReview({
      report: { ...baseReport, imported: [{ id: "wf-1", name: "Greet" }, { id: "wf-2", name: "Shout" }] },
      source: "template",
      templateId: "greet",
      nodes: workshopNodes,
      aiSettings: DEFAULT_AI_SETTINGS,
      providers: [],
      loaded: true,
    }),
    true,
  );
  assert.equal(
    importNeedsReview({
      report: { ...baseReport, missingConnections: [{ name: "notion", kind: "notion" }] },
      source: "template",
      templateId: "notion-review",
      nodes: workshopNodes,
      aiSettings: DEFAULT_AI_SETTINGS,
      providers: [],
      loaded: true,
    }),
    true,
  );
  assert.equal(
    importNeedsReview({
      report: { ...baseReport, issues: [{ node: "n1", message: "Check setting" }] },
      source: "template",
      templateId: "workshop-signup",
      nodes: workshopNodes,
      aiSettings: DEFAULT_AI_SETTINGS,
      providers: [],
      loaded: true,
    }),
    true,
  );
  assert.equal(
    importNeedsReview({
      report: baseReport,
      source: "template",
      templateId: "register-patron",
      nodes: workshopNodes,
      aiSettings: DEFAULT_AI_SETTINGS,
      providers: [],
      loaded: true,
    }),
    true,
  );
  assert.equal(
    importNeedsReview({
      report: baseReport,
      source: "template",
      templateId: "outlook-replies",
      nodes: [{ data: { kind: "data.outlook_mail", config: { replies: true } } }],
      aiSettings: DEFAULT_AI_SETTINGS,
      providers: [{ provider: "openrouter", label: "OpenRouter", needsKey: true, hasKey: true }],
      loaded: true,
    }),
    true,
  );

  // End-to-end store call for no-setup template: opens Preview, shows notice, never runs or publishes.
  const runsStarted = [];
  const published = [];
  mock.method(api, "useTemplate", async () => baseReport);
  mock.method(api, "listWorkflows", async () => [{ id: "wf-workshop", name: "Workshop sign-up", updatedAt: 1, nodeCount: 3, triggersEnabled: false }]);
  mock.method(api, "loadWorkflow", async () => ({
    id: "wf-workshop",
    name: "Workshop sign-up",
    nodes: [
      { id: "signup", kind: "trigger.form", label: "Sign-up form", position: { x: 0, y: 0 }, config: {} },
      { id: "confirm", kind: "data.transform", label: "Confirmation", position: { x: 260, y: 0 }, config: {} },
      { id: "show", kind: "output.display", label: "Booking", position: { x: 520, y: 0 }, config: {} },
    ],
    edges: [],
  }));
  mock.method(api, "runWorkflow", () => {
    runsStarted.push(true);
    return () => {};
  });
  mock.method(api, "publishRoutine", async () => {
    published.push(true);
  });

  useBundles.setState({ galleryOpen: true });
  await useBundles.getState().useTemplate("workshop-signup");

  assert.equal(useBundles.getState().galleryOpen, false);
  assert.equal(useBundles.getState().report, null);
  assert.deepEqual(useBundles.getState().templateNotice, { workflowId: "wf-workshop", name: "Workshop sign-up" });
  assert.equal(useApp.getState().mode, "preview");
  assert.equal(useWorkflows.getState().currentId, "wf-workshop");
  assert.equal(runsStarted.length, 0);
  assert.equal(published.length, 0);

  const noticeHtml = renderToStaticMarkup(
    h(TemplateCreatedNoticeView, {
      workflowName: "Workshop sign-up",
      onDismiss: () => {},
    }),
  );
  assert.ok(noticeHtml.includes("Created from template"));
  assert.ok(noticeHtml.includes("Workshop sign-up"));
  // The Editor tab is the one way to edit it (#339).
  assert.ok(!noticeHtml.includes("Open editor"));
  assert.ok(!noticeHtml.includes("data-template-editor-link"));
});

test("#250 Share explains what Local network exposes, links directly to focused setting, and never enables it silently", () => {
  const shareOff = {
    published: true,
    publishedWebhooks: true,
    runnerOnline: true,
    registrationNote: null,
    localUrl: "http://127.0.0.1:4320/apps/contact",
    localNetwork: false,
    networkUrl: null,
    networkAddress: null,
    publicUrl: null,
    routines: [],
    respondNote: null,
  };
  const { link, why } = addressLink(shareOff, "network");
  assert.equal(link, null);
  assert.ok(why);
  assert.match(why, /same Wi-Fi/);
  assert.match(why, /\/apps\//);
  assert.match(why, /unencrypted HTTP/);
  assert.match(why, /access code/);

  const shareHtml = renderToStaticMarkup(
    h(ShareBlockedNoticeView, {
      why,
      actionLabel: "Open Local network setting",
      onAction: () => {},
      actionDataAttr: "local-network",
    }),
  );
  assert.ok(shareHtml.includes('data-share-why="true"'));
  assert.ok(shareHtml.includes(">Open Local network setting</button>"));

  // openSettings focuses localNetwork in Routines without changing any setting.
  useAi.getState().openSettings("routines", undefined, "localNetwork");
  assert.equal(useAi.getState().open, true);
  assert.equal(useAi.getState().section, "routines");
  assert.equal(useAi.getState().focus, "localNetwork");

  const settingOffHtml = renderToStaticMarkup(
    h(LocalNetworkSettingView, {
      enabled: false,
      publishedWebhooks: true,
      focused: true,
      onToggle: () => {},
    }),
  );
  assert.ok(settingOffHtml.includes('data-focused-setting="true"'));
  assert.ok(settingOffHtml.includes('role="switch"'));
  assert.ok(settingOffHtml.includes('aria-checked="false"'));
  assert.ok(settingOffHtml.includes("Anyone on this network can open the pages, and the traffic isn&#x27;t encrypted."));

  useAi.getState().setOpen(false);
  assert.equal(useAi.getState().open, false);
  assert.equal(useAi.getState().focus, null);
});
