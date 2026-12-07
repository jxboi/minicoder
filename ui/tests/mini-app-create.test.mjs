// Run with node --test ui/tests/mini-app-create.test.mjs
// Creating a new mini app saves the open app's unsaved edits first and leaves
// them intact if saving fails (#141).
import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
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
const { DEFAULT_SETTINGS, isDirty, useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");

function makeApp(id, name, slug) {
  return {
    id,
    name,
    slug,
    revision: 1,
    fields: [{ label: "Name", name: "name", type: "text", required: true }],
    settings: DEFAULT_SETTINGS,
    records: 0,
    createdAt: 1,
    updatedAt: 1,
  };
}

beforeEach(() => {
  mock.restoreAll();
  storage.clear();
  useMiniApps.setState({
    list: [],
    loaded: false,
    currentId: null,
    saved: null,
    draft: null,
    tab: "fields",
    saving: false,
    recordsVersion: 0,
  });
});

test("New mini app saves unsaved edits on the current app before creating another", async () => {
  const saved = [];
  const apps = new Map();
  let seq = 1;
  mock.method(api, "saveMiniApp", async (draft) => {
    saved.push(structuredClone(draft));
    const id = draft.id ?? `app-${seq++}`;
    const next = makeApp(id, draft.name, draft.slug || (draft.name === "Open House RSVP" ? "open-house-rsvp" : "untitled-mini-app"));
    next.fields = draft.fields;
    next.settings = draft.settings;
    apps.set(id, next);
    return structuredClone(next);
  });
  mock.method(api, "listMiniApps", async () =>
    [...apps.values()].map((a) => ({ id: a.id, name: a.name, slug: a.slug, revision: a.revision, records: 0, updatedAt: a.updatedAt })),
  );
  mock.method(api, "getMiniApp", async (id) => structuredClone(apps.get(id)));

  assert.equal(await useMiniApps.getState().create(), true);
  const firstId = useMiniApps.getState().currentId;
  assert.equal(useMiniApps.getState().saved.name, "Untitled mini app");

  useMiniApps.getState().edit({ name: "Open House RSVP" });
  assert.equal(isDirty(useMiniApps.getState().draft, useMiniApps.getState().saved), true);

  assert.equal(await useMiniApps.getState().create(), true);
  const secondId = useMiniApps.getState().currentId;
  assert.notEqual(secondId, firstId);
  // First save committed the renamed draft; second created the new app as Untitled mini app.
  assert.equal(saved[1].id, firstId);
  assert.equal(saved[1].name, "Open House RSVP");
  assert.equal(saved[2].id, null);
  assert.equal(saved[2].name, "Untitled mini app");
  assert.equal(useMiniApps.getState().saved.name, "Untitled mini app");

  assert.equal(await useMiniApps.getState().open(firstId), true);
  assert.equal(useMiniApps.getState().saved.name, "Open House RSVP");
  assert.equal(useMiniApps.getState().draft.name, "Open House RSVP");
});

test("New mini app keeps unsaved edits intact if saving the current app fails", async () => {
  const first = makeApp("app-1", "Untitled mini app", "untitled-mini-app");
  const calls = [];
  useMiniApps.setState({
    list: [{ id: first.id, name: first.name, slug: first.slug, revision: 1, records: 0, updatedAt: 1 }],
    loaded: true,
    currentId: first.id,
    saved: first,
    draft: { id: first.id, name: "   ", slug: first.slug, fields: first.fields, settings: first.settings },
  });
  mock.method(api, "saveMiniApp", async (draft) => {
    calls.push(draft);
    throw new Error("Give the mini app a name");
  });

  assert.equal(await useMiniApps.getState().create(), false);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].id, first.id);
  assert.equal(useMiniApps.getState().currentId, first.id);
  assert.equal(useMiniApps.getState().draft.name, "   ");
  assert.equal(isDirty(useMiniApps.getState().draft, useMiniApps.getState().saved), true);
});
