// Run with node --test ui/tests/mini-app-builder.test.mjs
// The mini app builder's edits (docs/MINI-APPS-PLAN.md, Phase 2): adding
// at a slot, moving by drag slot and by Alt+Up/Down, duplicate and delete,
// undo and redo, and the Phase 2 release check's sequence through the store.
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
const b = await server.ssrLoadModule("/src/lib/builder.ts");
const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");
const { BUILTIN_TEMPLATES, templateSettings } = await server.ssrLoadModule("/src/lib/mini-app-templates.ts");

const keys = (fields) => fields.map((f) => f.name);
const abc = () => ["a", "b", "c", "d"].map((n) => ({ label: n.toUpperCase(), name: n, type: "text" }));

test("a drop slot counts in the list as it is, so dragging down lands below the field under the indicator", () => {
  // Slots: 0 above A, 1 between A and B … 4 below D.
  assert.deepEqual(keys(b.moveToSlot(abc(), 0, 2).fields), ["b", "a", "c", "d"]);
  assert.equal(b.moveToSlot(abc(), 0, 2).index, 1);
  assert.deepEqual(keys(b.moveToSlot(abc(), 0, 4).fields), ["b", "c", "d", "a"]);
  assert.deepEqual(keys(b.moveToSlot(abc(), 3, 0).fields), ["d", "a", "b", "c"]);
  assert.deepEqual(keys(b.moveToSlot(abc(), 2, 1).fields), ["a", "c", "b", "d"]);
  const same = abc();
  assert.equal(b.moveToSlot(same, 1, 1).fields, same, "dropping where it is changes nothing");
  assert.equal(b.moveToSlot(same, 1, 2).fields, same, "nor just below itself");
});

test("Alt+Up and Alt+Down move one place and stop at the ends", () => {
  assert.deepEqual(keys(b.moveBy(abc(), 2, -1).fields), ["a", "c", "b", "d"]);
  assert.deepEqual(keys(b.moveBy(abc(), 1, 1).fields), ["a", "c", "b", "d"]);
  assert.equal(b.moveBy(abc(), 1, 1).index, 2);
  const f = abc();
  assert.equal(b.moveBy(f, 0, -1).fields, f);
  assert.equal(b.moveBy(f, 3, 1).fields, f);
});

test("a new field gets a key no other field has, at the slot it was dropped on", () => {
  const { fields, index } = b.insertField(abc(), "phone", 1);
  assert.equal(index, 1);
  assert.deepEqual(fields[1], { label: "Phone", name: "phone", type: "phone", required: false });
  const again = b.insertField(fields, "phone");
  assert.equal(again.index, 5, "clicking adds at the end");
  assert.equal(again.fields[5].name, "phone_2");
  const choice = b.insertField([], "multiple").fields[0];
  assert.equal(choice.options, "Option 1\nOption 2");
  const event = b.insertField([], "event").fields[0];
  assert.deepEqual(event, { label: "Event", name: "event", type: "event", required: true });
  assert.equal(b.canAdd([event], "event"), false, "one Event field per form");
  assert.equal(b.canAdd([event], "text"), true);
});

test("duplicate goes right below with its own key; delete picks the next field", () => {
  const d = b.duplicateField(abc(), 1);
  assert.deepEqual(keys(d.fields), ["a", "b", "b_copy", "c", "d"]);
  assert.equal(d.index, 2);
  const ev = [{ label: "Event", name: "event", type: "event" }];
  assert.equal(b.duplicateField(ev, 0).fields, ev, "an Event field isn't copied");
  assert.deepEqual(b.removeField(abc(), 3), { fields: abc().slice(0, 3), index: 2 });
  assert.equal(b.removeField(abc(), 1).index, 1);
  assert.equal(b.removeField([abc()[0]], 0).index, null);
});

test("the key follows the label until it's edited on its own", () => {
  const f = { label: "Phone", name: "phone", type: "phone" };
  assert.equal(b.relabel(f, "Contact number").name, "contact_number");
  assert.equal(b.relabel({ ...f, name: "tel" }, "Contact number").name, "tel");
});

test("undo and redo step through changes; typing in one box is one step", () => {
  let h = b.emptyHistory();
  const v0 = abc();
  const v1 = b.moveBy(v0, 2, -1).fields;
  h = b.record(h, v0, null, 1000);
  const v2 = b.moveBy(v1, 1, -1).fields;
  h = b.record(h, v1, null, 1100);
  let u = b.undo(h, v2);
  assert.deepEqual(keys(u.fields), keys(v1));
  u = b.undo(u.history, u.fields);
  assert.deepEqual(keys(u.fields), keys(v0));
  assert.equal(b.undo(u.history, u.fields), null, "nothing left to undo");
  const r = b.redo(u.history, u.fields);
  assert.deepEqual(keys(r.fields), keys(v1));
  assert.equal(r.history.future.length, 1);
  // A new change after undo drops the redo.
  assert.equal(b.record(r.history, r.fields).future.length, 0);
  // Typing: three edits to field 0's label within a second and a half.
  let t = b.emptyHistory();
  t = b.record(t, v0, "label:0", 0);
  t = b.record(t, v0, "label:0", 500);
  t = b.record(t, v0, "label:0", 1000);
  assert.equal(t.past.length, 1);
  t = b.record(t, v0, "label:0", 5000);
  assert.equal(t.past.length, 2, "a pause starts a new step");
  t = b.record(t, v0, "label:1", 5100);
  assert.equal(t.past.length, 3, "another box starts a new step");
});

beforeEach(() => {
  mock.restoreAll();
  storage.clear();
  useMiniApps.setState({ list: [], loaded: false, currentId: null, saved: null, draft: null, tab: "fields", saving: false, recordsVersion: 0, history: {} });
});

test("release check: from RSVP, drag Dietary needs between Event date and Guests, Alt+Up, undo both, redo one, save and reopen", async () => {
  const apps = new Map();
  mock.method(api, "saveMiniApp", async (draft) => {
    const id = draft.id ?? "gala";
    const prev = apps.get(id);
    const changed = !prev || JSON.stringify([prev.fields, prev.settings]) !== JSON.stringify([draft.fields, draft.settings]);
    const app = { ...draft, id, slug: draft.slug || "gala-rsvp", revision: (prev?.revision ?? 0) + (changed ? 1 : 0), records: 0, createdAt: 1, updatedAt: 2 };
    apps.set(id, structuredClone(app));
    return structuredClone(app);
  });
  mock.method(api, "listMiniApps", async () => [...apps.values()].map((a) => ({ id: a.id, name: a.name, slug: a.slug, revision: a.revision, records: 0, updatedAt: 2 })));
  mock.method(api, "getMiniApp", async (id) => structuredClone(apps.get(id)));

  const rsvp = BUILTIN_TEMPLATES.find((t) => t.id === "rsvp");
  assert.ok(await useMiniApps.getState().create({ name: "Gala RSVP", fields: rsvp.fields, settings: templateSettings(rsvp.settings) }));
  const st = () => useMiniApps.getState();
  const fields = () => st().draft.fields;
  assert.deepEqual(keys(fields()), ["patron_name", "email", "contact_number", "event", "guests"]);

  // Drag Multiple choice onto the slot between Event date (3) and Guests (4).
  const dropped = b.insertField(fields(), "multiple", 4);
  st().editFields(dropped.fields);
  st().editFields(fields().map((f, i) => (i === dropped.index ? b.relabel(f, "Dietary needs") : f)), "label:4");
  assert.deepEqual(keys(fields()), ["patron_name", "email", "contact_number", "event", "dietary_needs", "guests"]);
  // Alt+Up.
  st().editFields(b.moveBy(fields(), 4, -1).fields);
  assert.deepEqual(keys(fields()), ["patron_name", "email", "contact_number", "dietary_needs", "event", "guests"]);
  // Undo both moves (the label is its own step), then redo one.
  assert.ok(st().undoFields());
  assert.deepEqual(keys(fields()), ["patron_name", "email", "contact_number", "event", "dietary_needs", "guests"]);
  assert.ok(st().undoFields());
  assert.ok(st().undoFields());
  assert.deepEqual(keys(fields()), ["patron_name", "email", "contact_number", "event", "guests"]);
  assert.ok(st().redoFields());
  assert.ok(st().redoFields());
  const order = keys(fields());
  assert.deepEqual(order, ["patron_name", "email", "contact_number", "event", "dietary_needs", "guests"]);
  assert.equal(st().draft.settings.event.mode, "guest_picks", "the Event field keeps Guest picks");

  const saved = await st().save();
  assert.equal(saved.revision, 2, "a field change saves a new revision");
  useMiniApps.setState({ currentId: null, saved: null, draft: null });
  assert.ok(await st().open("gala"));
  assert.deepEqual(keys(fields()), order, "reopened in the same order");
});

test("removing the Event field turns Guest picks off, and undo turns it back on", () => {
  useMiniApps.setState({
    draft: { id: "x", name: "X", slug: "x", fields: [{ label: "Event", name: "event", type: "event" }], settings: templateSettings({ event: { mode: "guest_picks", eventId: null, eventIds: ["e1"], whenFull: "tell" } }) },
  });
  const st = () => useMiniApps.getState();
  st().editFields(b.removeField(st().draft.fields, 0).fields);
  assert.equal(st().draft.settings.event.mode, "none");
  assert.deepEqual(st().draft.settings.event.eventIds, ["e1"], "the ticked events are kept");
  st().undoFields();
  assert.equal(st().draft.settings.event.mode, "guest_picks");
});
