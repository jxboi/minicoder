// Run with node --test ui/tests/events-drafts.test.mjs
// Switching events keeps unsaved drafts per event in memory without
// discarding or auto-saving them (#153).
import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
globalThis.localStorage = window.localStorage = { getItem: () => null, setItem: () => {} };

const server = await uiServer();

const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { draftOf, isEventDraftDirty, NEW_EVENT_KEY, useEvents } = await server.ssrLoadModule("/src/store/events.ts");

function makeEvent(id, name) {
  return {
    id,
    name,
    description: "",
    location: "",
    starts: "2027-01-12T09:00",
    ends: "2027-01-12T12:00",
    timeZone: "UTC",
    allDay: false,
    startsAt: Date.UTC(2027, 0, 12, 9),
    endsAt: Date.UTC(2027, 0, 12, 12),
    quota: 30,
    seatsBy: null,
    opens: null,
    closes: null,
    opensAt: null,
    closesAt: null,
    closed: false,
    seatsTaken: 0,
    seatsLeft: 30,
    open: true,
    records: 0,
    createdAt: 1,
    updatedAt: 1,
  };
}

beforeEach(() => {
  mock.restoreAll();
  useEvents.setState({
    list: [],
    loaded: false,
    selectedId: null,
    creatingNew: false,
    drafts: {},
    saving: false,
    changingRegistration: false,
  });
});

test("switching between events preserves unsaved drafts without saving or discarding (#153)", async () => {
  const morning = makeEvent("ev-1", "QA Morning Workshop");
  const afternoon = makeEvent("ev-2", "QA Afternoon Workshop");
  const savedCalls = [];
  mock.method(api, "listEvents", async () => [structuredClone(morning), structuredClone(afternoon)]);
  mock.method(api, "saveEvent", async (draft) => {
    savedCalls.push(structuredClone(draft));
    return { ...morning, name: draft.name };
  });

  await useEvents.getState().refresh();
  assert.equal(useEvents.getState().selectedId, "ev-1");

  // Edit morning event without saving.
  useEvents.getState().edit({ name: "Draft QA Morning Workshop" });
  assert.equal(useEvents.getState().drafts["ev-1"]?.name, "Draft QA Morning Workshop");
  assert.equal(isEventDraftDirty(useEvents.getState().drafts["ev-1"], morning), true);

  // Switch to afternoon event: neither saved nor discarded.
  useEvents.getState().open("ev-2");
  assert.equal(useEvents.getState().selectedId, "ev-2");
  assert.equal(savedCalls.length, 0);
  assert.equal(useEvents.getState().drafts["ev-1"]?.name, "Draft QA Morning Workshop");

  // Switch to New event and type a name, then return to morning event.
  useEvents.getState().startNew();
  useEvents.getState().edit({ name: "Draft New Event" });
  assert.equal(useEvents.getState().creatingNew, true);
  assert.equal(useEvents.getState().drafts[NEW_EVENT_KEY]?.name, "Draft New Event");

  useEvents.getState().open("ev-1");
  assert.equal(useEvents.getState().selectedId, "ev-1");
  assert.equal(useEvents.getState().creatingNew, false);
  assert.equal(useEvents.getState().drafts["ev-1"]?.name, "Draft QA Morning Workshop");
  assert.equal(useEvents.getState().drafts[NEW_EVENT_KEY]?.name, "Draft New Event");

  // Closing registration updates only `closed` on the pending draft without losing the edited name.
  mock.method(api, "setEventClosed", async (_id, closed) => ({ ...morning, closed }));
  await useEvents.getState().setRegistration("ev-1", true);
  assert.equal(useEvents.getState().drafts["ev-1"]?.name, "Draft QA Morning Workshop");
  assert.equal(useEvents.getState().drafts["ev-1"]?.closed, true);

  // Explicit save clears the draft and commits it.
  await useEvents.getState().save();
  assert.equal(savedCalls.length, 1);
  assert.equal(savedCalls[0].name, "Draft QA Morning Workshop");
  assert.equal(useEvents.getState().drafts["ev-1"], undefined);

  // Editing and reverting back to saved removes the dirty entry automatically.
  useEvents.getState().edit({ name: "Temporary" });
  assert.ok(useEvents.getState().drafts["ev-1"]);
  useEvents.getState().edit({ name: draftOf(morning).name });
  assert.equal(useEvents.getState().drafts["ev-1"], undefined);
});
