// Run with node --test ui/tests/duplicate-form-400.test.mjs
// **Duplicate** (#400): one separate copy of a form, with no template or
// gallery round-trip. Questions and guest wording are copied; records, the
// link, publication and the access code are not; the event link only on ask.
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
const { DEFAULT_SETTINGS, duplicateFrom, linksEvents, useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");
const { DuplicateDialogView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");

const h = React.createElement;
const fields = [
  { label: "Name", name: "name", type: "text", required: true },
  { label: "Session", name: "session", type: "event", required: true },
];
const source = {
  name: "Pottery night",
  fields,
  settings: {
    ...DEFAULT_SETTINGS,
    description: "Bring an apron.",
    submitLabel: "Save my seat",
    thanks: "See you there. {{confirmation}}",
    accessCode: "clay-2027",
    maxPerMinute: 5,
    confirmation: { prefix: "POT", style: "in_order" },
    event: { mode: "guest_picks", eventId: null, eventIds: ["ev-1", "ev-2"], whenFull: "refuse" },
  },
};

test("the copy keeps questions and guest wording, and drops the access code", () => {
  const copy = duplicateFrom(source, { keepEvents: true });
  assert.equal(copy.name, "Pottery night (copy)");
  assert.deepEqual(copy.fields, fields);
  assert.notEqual(copy.fields, fields, "a separate copy, not shared");
  assert.equal(copy.settings.description, "Bring an apron.");
  assert.equal(copy.settings.submitLabel, "Save my seat");
  assert.equal(copy.settings.thanks, "See you there. {{confirmation}}");
  assert.equal(copy.settings.maxPerMinute, 5);
  assert.deepEqual(copy.settings.confirmation, { prefix: "POT", style: "in_order" });
  assert.equal(copy.settings.accessCode, "");
  assert.equal(source.settings.accessCode, "clay-2027", "the original is left as it is");
});

test("events are kept only when asked; otherwise the mode stays with none picked", () => {
  const kept = duplicateFrom(source, { keepEvents: true });
  assert.deepEqual(kept.settings.event, source.settings.event);
  assert.notEqual(kept.settings.event.eventIds, source.settings.event.eventIds);
  const cleared = duplicateFrom(source, { keepEvents: false });
  assert.deepEqual(cleared.settings.event, { mode: "guest_picks", eventId: null, eventIds: [], whenFull: "refuse" });
  const one = { ...source, settings: { ...source.settings, event: { mode: "one", eventId: "ev-1", eventIds: [], whenFull: "tell" } } };
  assert.equal(duplicateFrom(one, { keepEvents: false }).settings.event.eventId, null);
  assert.equal(duplicateFrom(one, { keepEvents: true }).settings.event.eventId, "ev-1");
});

test("a typed name is used, trimmed; a blank one falls back", () => {
  assert.equal(duplicateFrom(source, { name: "  Pottery night — March ", keepEvents: true }).name, "Pottery night — March");
  assert.equal(duplicateFrom(source, { name: "  ", keepEvents: true }).name, "Pottery night (copy)");
});

test("linksEvents says when there is an event link to ask about", () => {
  assert.equal(linksEvents(source.settings), true);
  assert.equal(linksEvents(DEFAULT_SETTINGS), false);
  assert.equal(linksEvents({ ...DEFAULT_SETTINGS, event: { mode: "one", eventId: null, eventIds: [], whenFull: "tell" } }), false);
  assert.equal(linksEvents({ ...DEFAULT_SETTINGS, event: { mode: "guest_picks", eventId: null, eventIds: [], whenFull: "tell" } }), false);
});

function dialog(props = {}) {
  return renderToStaticMarkup(
    h(DuplicateDialogView, {
      source: "Pottery night",
      name: "Pottery night (copy)",
      linkedEvents: null,
      keepEvents: true,
      hasAccessCode: false,
      busy: false,
      onNameChange() {},
      onKeepEventsChange() {},
      onClose() {},
      onConfirm() {},
      ...props,
    }),
  );
}

test("the dialog names what is and isn't copied", () => {
  const html = dialog();
  assert.ok(html.includes("Duplicate “Pottery night”"));
  assert.match(html, /value="Pottery night \(copy\)"/);
  for (const copied of ["Questions", "Description, button and thank-you wording"]) assert.ok(html.includes(copied));
  for (const not of ["Submissions", "The link: the copy gets its own", "Publishing: the copy starts off", "Workflows that run on sign-ups"]) {
    assert.ok(html.includes(not), not);
  }
  assert.ok(!html.includes("The access code"), "only mentioned when there is one");
  assert.ok(!html.includes("data-duplicate-keep-events"), "no event question without an event link");
  assert.ok(dialog({ hasAccessCode: true }).includes("The access code"));
});

test("with an event link it asks whether to keep it, and says what each choice means", () => {
  const keep = dialog({ linkedEvents: ["Spring workshop"] });
  assert.ok(keep.includes("Keep taking sign-ups for “Spring workshop”"));
  assert.ok(keep.includes("Both forms then fill the same seats."));
  assert.match(keep, /type="checkbox"[^>]*checked=""/);
  const drop = dialog({ linkedEvents: ["Spring workshop"], keepEvents: false });
  assert.ok(drop.includes("The copy asks for an event before guests can sign up."));
});

test("a blank name can't be duplicated", () => {
  assert.match(dialog({ name: " " }), /<button[^>]*disabled=""[^>]*data-duplicate-confirm/);
});

beforeEach(() => {
  mock.restoreAll();
  useMiniApps.setState({ list: [], loaded: false, currentId: null, saved: null, draft: null, tab: "overview", saving: false, recordsVersion: 0 });
});

test("Duplicate saves a new app with no id or slug, so the server makes a fresh link", async () => {
  const saved = [];
  mock.method(api, "saveMiniApp", async (d) => {
    saved.push(structuredClone(d));
    return { ...d, id: "app-2", slug: "pottery-night-copy", revision: 1, records: 0, createdAt: 1, updatedAt: 1, published: false };
  });
  mock.method(api, "listMiniApps", async () => []);
  assert.equal(await useMiniApps.getState().create(duplicateFrom(source, { keepEvents: false })), true);
  assert.equal(saved.length, 1);
  assert.equal(saved[0].id, null);
  assert.equal(saved[0].slug, "");
  assert.equal(saved[0].name, "Pottery night (copy)");
  assert.equal(saved[0].settings.accessCode, "");
  assert.equal(useMiniApps.getState().currentId, "app-2");
});
