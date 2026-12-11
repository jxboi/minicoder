// Run with node --test ui/tests/open-issues-210-219.test.mjs
// Covers easy, low-risk fixes for #210, #211, #214, #215, #217, #218, #219.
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

const { api, DEFAULT_AI_SETTINGS } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { ShareAddressRadioGroupView, nextShareAddressIndex } = await server.ssrLoadModule("/src/components/MiniAppShare.tsx");
const { MiniAppGalleryView } = await server.ssrLoadModule("/src/components/MiniAppGallery.tsx");
const { MissingKeyCalloutView } = await server.ssrLoadModule("/src/components/Copilot.tsx");
const { AiSectionView } = await server.ssrLoadModule("/src/components/Settings.tsx");
const { LiveFormLinksView, isLoopbackUrl } = await server.ssrLoadModule("/src/components/Routine.tsx");
const { DateRangeInputs, DateRangeStatus } = await server.ssrLoadModule("/src/components/DateFilters.tsx");
const { RecordsEmptyView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const { RunInputsNoticeView } = await server.ssrLoadModule("/src/preview/Outputs.tsx");
const { applyRunInputToForm, replay, snapshotFormInput, usePreview } = await server.ssrLoadModule("/src/store/preview.ts");
const { useRun } = await server.ssrLoadModule("/src/store/run.ts");
const { useGraph } = await server.ssrLoadModule("/src/store/graph.ts");
const { useWorkflows } = await server.ssrLoadModule("/src/store/workflows.ts");

const h = React.createElement;

beforeEach(() => {
  mock.restoreAll();
  storage.clear();
  useRun.getState().clear();
  usePreview.setState({ values: {}, opened: null, comparing: null, picked: [], runs: [] });
});

test("ShareAddressRadioGroupView implements roving tabIndex and arrow-key wrapping (#210)", () => {
  assert.equal(nextShareAddressIndex(0, 3, "ArrowRight"), 1);
  assert.equal(nextShareAddressIndex(2, 3, "ArrowRight"), 0);
  assert.equal(nextShareAddressIndex(0, 3, "ArrowLeft"), 2);
  assert.equal(nextShareAddressIndex(1, 3, "ArrowUp"), 0);
  assert.equal(nextShareAddressIndex(1, 3, "ArrowDown"), 2);
  assert.equal(nextShareAddressIndex(2, 3, "Home"), 0);
  assert.equal(nextShareAddressIndex(0, 3, "End"), 2);
  assert.equal(nextShareAddressIndex(0, 3, "Tab"), null);

  const html = renderToStaticMarkup(
    h(ShareAddressRadioGroupView, {
      address: "network",
      onSelect: () => {},
    }),
  );
  assert.ok(html.includes('role="radiogroup"'));
  assert.match(html, /role="radio"[^>]*aria-checked="false"[^>]*tabindex="-1"[^>]*>.*This computer/);
  assert.match(html, /role="radio"[^>]*aria-checked="true"[^>]*tabindex="0"[^>]*>.*Local network/);
  assert.match(html, /role="radio"[^>]*aria-checked="false"[^>]*tabindex="-1"[^>]*>.*Your own address/);
});

test("Event sign-up template without events disables Create and offers a direct Create an event button (#211)", () => {
  const html = renderToStaticMarkup(
    h(MiniAppGalleryView, {
      yours: [],
      events: [],
      picked: "event_signup",
      name: null,
      eventIds: [],
      eventId: null,
      busy: false,
      onClose: () => {},
      onPick: () => {},
      onNameChange: () => {},
      onToggleEvent: () => {},
      onEventChange: () => {},
      onCreateEvent: () => {},
      onCreate: () => {},
      onRenameTemplate: async () => {},
      onDeleteTemplate: async () => {},
    }),
  );
  assert.ok(!html.includes("No events yet: pick one later in Settings"));
  assert.ok(html.includes("No events yet. Create an event first, then come back to create this form."));
  assert.ok(html.includes('data-gallery-create-event="true"'));
  assert.match(html, /<button[^>]*disabled=""[^>]*data-gallery-create="true"/);
});

test("MissingKeyCalloutView and AiSectionView explain optional AI, key purpose, setup links, and no-key shortcut (#214)", () => {
  const calloutHtml = renderToStaticMarkup(
    h(MissingKeyCalloutView, {
      provider: "OpenRouter",
      onAddKey: () => {},
      onTryExample: () => {},
    }),
  );
  assert.ok(calloutHtml.includes("AI drafting is optional."));
  assert.ok(calloutHtml.includes("OpenRouter"));
  assert.ok(calloutHtml.includes(">Add key<"));
  assert.ok(calloutHtml.includes(">Try an example without AI<"));

  const settingsHtml = renderToStaticMarkup(
    h(AiSectionView, {
      settings: DEFAULT_AI_SETTINGS,
      providers: [
        { provider: "openrouter", label: "OpenRouter", needsKey: true, hasKey: false },
        { provider: "anthropic", label: "Anthropic", needsKey: true, hasKey: false },
        { provider: "openai", label: "OpenAI", needsKey: true, hasKey: false },
        { provider: "ollama", label: "Ollama", needsKey: false, hasKey: true },
      ],
      update: () => {},
      onTryExample: () => {},
    }),
  );
  assert.ok(settingsHtml.includes("AI providers are optional."));
  assert.ok(settingsHtml.includes(">Try an example without AI<"));
  assert.ok(settingsHtml.includes("https://openrouter.ai/keys"));
  assert.ok(settingsHtml.includes("openrouter.ai/keys"));
  assert.ok(settingsHtml.includes("https://ollama.com"));
});

test("replay preserves Preview Inputs while RunInputsNoticeView surfaces replayed inputs and lets the user apply them (#215)", async () => {
  const wfId = "wf-greet";
  useWorkflows.setState({ currentId: wfId, list: [{ id: wfId, name: "Greet", nodeCount: 2, triggersEnabled: false }] });
  useGraph.setState({
    nodes: [
      {
        id: "t1",
        type: "flow",
        position: { x: 0, y: 0 },
        data: {
          kind: "trigger.form",
          label: "Form",
          config: { fields: [{ label: "Name", name: "name", type: "text", required: true, value: "World" }] },
        },
      },
    ],
    edges: [],
  });
  usePreview.getState().setValue("name", "Noah");

  const started = [];
  mock.method(api, "loadRun", async () => ({
    id: "run-maya",
    workflowId: wfId,
    status: "succeeded",
    startedAt: Date.now(),
    durationMs: 5,
    input: { name: "Maya" },
    nodes: {},
    workflow: { nodes: [], edges: [] },
  }));
  mock.method(api, "runWorkflow", async (_wf, input) => {
    started.push(input);
    return "run-replayed";
  });

  await replay("run-maya");
  await new Promise((r) => setTimeout(r, 0));

  assert.equal(usePreview.getState().values[wfId]?.name, "Noah", "replay must not overwrite Noah in the editable Inputs form");
  assert.equal(useRun.getState().replayed, true);
  assert.deepEqual(useRun.getState().input, { name: "Maya" });
  assert.equal(started.length, 1);

  const fields = [{ name: "name", label: "Name", type: "text", required: true, options: [], placeholder: "", help: "", value: "World" }];
  const mismatchHtml = renderToStaticMarkup(
    h(RunInputsNoticeView, {
      input: { name: "Maya" },
      fields,
      replayed: true,
      opened: false,
      matchesForm: false,
      onUseInInputs: () => {},
    }),
  );
  assert.ok(mismatchHtml.includes("Inputs used for this replayed run"));
  assert.ok(mismatchHtml.includes("Differs from the Inputs form"));
  assert.ok(mismatchHtml.includes("Name:"));
  assert.ok(mismatchHtml.includes("Maya"));
  assert.ok(mismatchHtml.includes(">Use in Inputs<"));

  applyRunInputToForm({ name: "Maya" });
  assert.equal(usePreview.getState().values[wfId]?.name, "Maya");
  assert.deepEqual({ ...snapshotFormInput(fields, usePreview.getState().values[wfId]) }, { name: "Maya" });

  // Normal non-replayed matching runs show no banner.
  assert.equal(
    renderToStaticMarkup(
      h(RunInputsNoticeView, {
        input: { name: "Maya" },
        fields,
        replayed: false,
        opened: false,
        matchesForm: true,
        onUseInInputs: () => {},
      }),
    ),
    "",
  );
});

test("LiveFormLinksView marks 127.0.0.1 workflow form links as local-only with sharing guidance (#217)", () => {
  assert.equal(isLoopbackUrl("http://127.0.0.1:8788/forms/workshop"), true);
  assert.equal(isLoopbackUrl("http://localhost:8788/forms/workshop"), true);
  assert.equal(isLoopbackUrl("https://forms.example.com/forms/workshop"), false);

  const html = renderToStaticMarkup(
    h(LiveFormLinksView, {
      forms: ["http://127.0.0.1:8788/forms/workshop"],
      paused: false,
      onOpenMiniApps: () => {},
    }),
  );
  assert.ok(html.includes('title="Copy the form link"'));
  assert.ok(html.includes(">This computer only<"));
  assert.ok(html.includes("127.0.0.1"));
  assert.ok(html.includes("won&#x27;t work"));
  assert.ok(html.includes(">Mini app<"));
});

test("DateFilters and RecordsEmptyView surface localized month names and flag reversed ranges (#218, #219)", () => {
  const validInputsHtml = renderToStaticMarkup(
    h(DateRangeInputs, { from: "2026-12-08", to: "2026-12-09", onFromChange: () => {}, onToChange: () => {} }),
  );
  assert.ok(validInputsHtml.includes('aria-label="From"'));
  assert.ok(validInputsHtml.includes('aria-label="To"'));
  assert.ok(!validInputsHtml.includes("is-invalid"));

  const validStatusHtml = renderToStaticMarkup(
    h(DateRangeStatus, { from: "2026-12-08", to: "2026-12-09", locale: "en-GB" }),
  );
  // The pickers spell the dates out, so a valid range adds no summary (#361).
  assert.equal(validStatusHtml, "");

  const invalidInputsHtml = renderToStaticMarkup(
    h(DateRangeInputs, { from: "2026-12-09", to: "2026-12-08", onFromChange: () => {}, onToChange: () => {} }),
  );
  assert.ok(invalidInputsHtml.includes("is-invalid"));
  assert.ok(invalidInputsHtml.includes('aria-invalid="true"'));

  const invalidStatusHtml = renderToStaticMarkup(
    h(DateRangeStatus, { from: "2026-12-09", to: "2026-12-08", locale: "en-GB" }),
  );
  assert.ok(invalidStatusHtml.includes('role="alert"'));
  assert.ok(invalidStatusHtml.includes("From (9 Dec 2026) is after To (8 Dec 2026)"));
  assert.ok(invalidStatusHtml.includes("Move From to 8 Dec 2026 or earlier, or move To to 9 Dec 2026 or later."));

  const emptyInvalidHtml = renderToStaticMarkup(
    h(RecordsEmptyView, {
      loading: false,
      hasLoaded: true,
      error: null,
      retrying: false,
      filtered: true,
      invalidRange: true,
      onRetry: () => {},
    }),
  );
  assert.ok(!emptyInvalidHtml.includes("No records match"));
  assert.ok(emptyInvalidHtml.includes("Adjust the From or To date above"));
});
