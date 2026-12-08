// Run with node --test ui/tests/template-confirmation-focus.test.mjs
// Created from template and Workflow imported use native modal <dialog> with
// trapped Tab focus and an initial primary action (#129).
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

const { focusableControls, handleDialogKey } = await server.ssrLoadModule("/src/lib/modal.ts");
const { ImportSummaryView, TemplateGalleryView } = await server.ssrLoadModule("/src/components/Bundles.tsx");

const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useBundles } = await server.ssrLoadModule("/src/store/bundles.ts");
const h = React.createElement;

function control(name, { disabled = false, tabIndex = 0, visible = true } = {}) {
  const el = {
    name,
    tabIndex,
    focused: 0,
    matches: (sel) => sel === ":disabled" && disabled,
    getClientRects: () => (visible ? [{}] : []),
    focus() {
      this.focused += 1;
      doc.activeElement = this;
    },
  };
  return el;
}

const doc = { activeElement: null };

beforeEach(() => {
  doc.activeElement = null;
});

test("handleDialogKey keeps Tab and Shift+Tab within visible enabled dialog controls", () => {
  const close = control("Close");
  const disabled = control("Disabled", { disabled: true });
  const hidden = control("Hidden", { visible: false });
  const openWorkflow = control("Open workflow");
  const dialog = { querySelectorAll: () => [close, disabled, hidden, openWorkflow] };

  assert.deepEqual(
    focusableControls(dialog).map((c) => c.name),
    ["Close", "Open workflow"],
  );

  // Focus starts outside dialog controls (e.g. on dialog itself): Tab pulls into first control.
  let prevented = false;
  handleDialogKey(
    { key: "Tab", shiftKey: false, preventDefault: () => { prevented = true; }, stopPropagation: () => {}, currentTarget: dialog },
    doc,
  );
  assert.equal(prevented, true);
  assert.equal(doc.activeElement, close);

  // Wrapping from last -> first on Tab.
  doc.activeElement = openWorkflow;
  prevented = false;
  handleDialogKey(
    { key: "Tab", shiftKey: false, preventDefault: () => { prevented = true; }, stopPropagation: () => {}, currentTarget: dialog },
    doc,
  );
  assert.equal(prevented, true);
  assert.equal(doc.activeElement, close);

  // Wrapping from first -> last on Shift+Tab.
  prevented = false;
  handleDialogKey(
    { key: "Tab", shiftKey: true, preventDefault: () => { prevented = true; }, stopPropagation: () => {}, currentTarget: dialog },
    doc,
  );
  assert.equal(prevented, true);
  assert.equal(doc.activeElement, openWorkflow);

  // Escape stops propagation so background handlers don't run before onCancel.
  let stopped = false;
  handleDialogKey(
    { key: "Escape", shiftKey: false, preventDefault: () => {}, stopPropagation: () => { stopped = true; }, currentTarget: dialog },
    doc,
  );
  assert.equal(stopped, true);
});

test("both Created from template and Workflow imported render native modal dialog with initial Open workflow button", () => {
  const report = {
    workflowId: "wf-1",
    name: "Echo hook",
    imported: [{ id: "wf-1", name: "Echo hook" }],
    missingConnections: [],
    missingMcpServers: [],
    unknownKinds: [],
  };

  const templateHtml = renderToStaticMarkup(
    h(TemplateGalleryView, { templates: [], onClose: () => {} }),
  );
  assert.match(templateHtml, /^<dialog[^>]*aria-label="New from template"/);

  const createdHtml = renderToStaticMarkup(
    h(ImportSummaryView, { report, source: "template", needsProvider: false, loaded: true, onClose: () => {} }),
  );
  assert.match(createdHtml, /^<dialog[^>]*aria-label="Import summary"/);
  assert.ok(createdHtml.includes("Created from template"));
  assert.match(createdHtml, /<button[^>]*data-modal-initial="true"[^>]*>Open workflow<\/button>/);

  const importHtml = renderToStaticMarkup(
    h(ImportSummaryView, {
      report: { ...report, name: "Imported flow" },
      source: "file",
      needsProvider: false,
      loaded: true,
      onClose: () => {},
    }),
  );
  assert.match(importHtml, /^<dialog[^>]*aria-label="Import summary"/);
  assert.ok(importHtml.includes("Workflow imported"));
  assert.match(importHtml, /<button[^>]*data-modal-initial="true"[^>]*>Open workflow<\/button>/);
});


test("the gallery can reopen after a failed request and caches only successful results", async () => {
  const templates = [{ id: "echo-hook" }];
  const request = mock.method(api, "listTemplates", async () => templates);
  request.mock.mockImplementationOnce(async () => { throw { error: "Service unavailable" }; });
  const bundles = useBundles.getState;

  try {
    await bundles().openGallery();
    assert.equal(bundles().templates, null);
    assert.equal(bundles().templateError, "Service unavailable");

    bundles().closeGallery();
    await bundles().openGallery();
    assert.deepEqual(bundles().templates, templates);
    assert.equal(bundles().templateError, null);

    bundles().closeGallery();
    await bundles().openGallery();
    assert.equal(request.mock.callCount(), 2);
  } finally {
    request.mock.restore();
  }
});
