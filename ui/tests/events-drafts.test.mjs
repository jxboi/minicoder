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
    listError: false,
    selectedId: null,
    creatingNew: false,
    drafts: {},
    lastTimes: {},
    lastQuota: {},
    saving: null,
    changingRegistration: false,
  });
});

test("Event save keeps edits typed while pending and preserves the new selection (#171)", async () => {
  const first = makeEvent("first", "First");
  const second = makeEvent("second", "Second");
  let stored = first;
  mock.method(api, "listEvents", async () => [stored, second]);
  const pending = Promise.withResolvers();
  mock.method(api, "saveEvent", async (draft) => {
    await pending.promise;
    stored = { ...first, ...draft };
    return stored;
  });
  await useEvents.getState().refresh();
  useEvents.getState().edit({ location: "Room A" });
  const writing = useEvents.getState().save();

  // Reverting to the old saved value is still an edit relative to Room A.
  useEvents.getState().edit({ location: "" });
  useEvents.getState().open(second.id);
  pending.resolve();
  await writing;
  assert.equal(stored.location, "Room A");
  assert.equal(useEvents.getState().drafts[first.id].location, "");
  assert.equal(useEvents.getState().selectedId, second.id);
});

test("Cancel clears only the unsaved new Event (#185)", async () => {
  const event = makeEvent("first", "First");
  mock.method(api, "listEvents", async () => [event]);
  await useEvents.getState().refresh();
  useEvents.getState().edit({ name: "Existing unsaved edit" });
  useEvents.getState().startNew();
  useEvents.getState().edit({ name: "Abandoned new draft" });
  useEvents.getState().discard();
  assert.equal(useEvents.getState().creatingNew, false);
  assert.equal(useEvents.getState().drafts[NEW_EVENT_KEY], undefined);
  assert.equal(useEvents.getState().drafts[event.id].name, "Existing unsaved edit");
  useEvents.getState().startNew();
  assert.equal(useEvents.getState().drafts[NEW_EVENT_KEY].name, "");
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

test("toggling All day on and back off restores previous event times and clears dirty state (#180)", async () => {
  const timed = {
    ...makeEvent("ev-1", "Evening Talk"),
    starts: "2027-01-12T15:45",
    ends: "2027-01-12T17:15",
    allDay: false,
  };
  const other = makeEvent("ev-2", "Other Event");
  mock.method(api, "listEvents", async () => [structuredClone(timed), structuredClone(other)]);
  await useEvents.getState().refresh();

  useEvents.getState().setAllDay(true);
  assert.equal(useEvents.getState().drafts["ev-1"]?.allDay, true);
  assert.equal(useEvents.getState().drafts["ev-1"]?.starts, "2027-01-12");
  assert.equal(useEvents.getState().drafts["ev-1"]?.ends, "2027-01-12");

  // Even after switching away and returning, turning All day off restores 15:45 / 17:15.
  useEvents.getState().open("ev-2");
  useEvents.getState().open("ev-1");
  useEvents.getState().setAllDay(false);
  assert.equal(useEvents.getState().drafts["ev-1"], undefined);

  // Editing the date in All day mode preserves the new date while restoring the previous times.
  useEvents.getState().setAllDay(true);
  useEvents.getState().edit({ starts: "2027-01-20", ends: "2027-01-21" });
  useEvents.getState().setAllDay(false);
  assert.equal(useEvents.getState().drafts["ev-1"]?.starts, "2027-01-20T15:45");
  assert.equal(useEvents.getState().drafts["ev-1"]?.ends, "2027-01-21T17:15");
});

test("toggling No limit on and back off restores the previous quota including zero (#181)", async () => {
  const twelve = { ...makeEvent("ev-1", "Small Room"), quota: 12, seatsLeft: 12 };
  const zeroQuota = { ...makeEvent("ev-2", "Waitlist Only"), quota: 0, seatsLeft: 0 };
  const alreadyUnlimited = { ...makeEvent("ev-3", "Open Hall"), quota: null, seatsLeft: null };
  mock.method(api, "listEvents", async () => [
    structuredClone(twelve),
    structuredClone(zeroQuota),
    structuredClone(alreadyUnlimited),
  ]);
  await useEvents.getState().refresh();

  useEvents.getState().setNoLimit(true);
  assert.equal(useEvents.getState().drafts["ev-1"]?.quota, null);
  useEvents.getState().open("ev-2");
  useEvents.getState().open("ev-1");
  useEvents.getState().setNoLimit(false);
  assert.equal(useEvents.getState().drafts["ev-1"], undefined);

  // Zero-seat quota is preserved rather than falling back to 100.
  useEvents.getState().open("ev-2");
  useEvents.getState().setNoLimit(true);
  assert.equal(useEvents.getState().drafts["ev-2"]?.quota, null);
  useEvents.getState().setNoLimit(false);
  assert.equal(useEvents.getState().drafts["ev-2"], undefined);

  // An event that started with No limit defaults to 100 when limited.
  useEvents.getState().open("ev-3");
  useEvents.getState().setNoLimit(false);
  assert.equal(useEvents.getState().drafts["ev-3"]?.quota, 100);
});
