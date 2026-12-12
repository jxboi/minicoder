// Run with node --test ui/tests/one-off-signup-392.test.mjs
// A one-off sign-up starts and ends in **New mini app** (#392): Event sign-up
// makes its event from a date, a start time and seats, with no trip to
// Events, and the new form opens on Share where it is published by hand.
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
const { MiniAppGalleryView } = await server.ssrLoadModule("/src/components/MiniAppGallery.tsx");
const { blankOneOffEvent, oneOffEventDraft, ONE_OFF_EVENT_HOURS } = await server.ssrLoadModule("/src/lib/events.ts");
const { DEFAULT_SETTINGS, useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");

const h = React.createElement;
const NOW = new Date("2027-03-01T10:00").getTime();

const savedEvent = {
  id: "ev-1",
  name: "Spring workshop",
  description: "",
  location: "",
  starts: "2027-04-01T19:00",
  ends: "2027-04-01T23:00",
  timeZone: "UTC",
  allDay: false,
  quota: 20,
  seatsBy: null,
  opens: null,
  closes: null,
  closed: false,
  startsAt: new Date("2027-04-01T19:00").getTime(),
  endsAt: new Date("2027-04-01T23:00").getTime(),
  opensAt: null,
  closesAt: null,
  seatsTaken: 0,
  seatsLeft: 20,
  createdAt: 1,
  updatedAt: 1,
};

function gallery(props = {}) {
  return renderToStaticMarkup(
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
      newEvent: { date: "2027-03-08", time: "19:00", seats: "40" },
      onMakeEvent: () => {},
      onNewEventChange: () => {},
      onCreate: () => {},
      onRenameTemplate: async () => {},
      onDeleteTemplate: async () => {},
      ...props,
    }),
  );
}

test("with no events, Event sign-up asks for date, start and seats in the gallery and can be created", () => {
  const html = gallery();
  assert.ok(html.includes("data-gallery-new-event-fields"));
  assert.match(html, /type="date"[^>]*value="2027-03-08"/);
  assert.match(html, /type="time"[^>]*value="19:00"/);
  assert.match(html, /type="number"[^>]*value="40"/);
  assert.ok(html.includes("Saved under Events as “Event sign-up”"));
  // No hand-off to Events, and Create is not blocked.
  assert.ok(!html.includes("Create an event first"));
  assert.ok(!html.includes("data-gallery-create-event"));
  assert.ok(!html.includes("data-gallery-pick-saved"), "nothing saved to pick instead");
  assert.doesNotMatch(html, /<button[^>]*disabled=""[^>]*data-gallery-create="true"/);
  assert.match(html, /data-gallery-create="true"[^>]*>.*Create event and form/);
});

test("the note names the event after the form's typed name", () => {
  assert.ok(gallery({ name: "Pottery night" }).includes("Saved under Events as “Pottery night”"));
});

test("with saved events, the picker stays and New event switches to the inline fields", () => {
  const picking = gallery({ events: [savedEvent] });
  assert.ok(picking.includes('id="gallery-event"'));
  assert.ok(picking.includes("data-gallery-new-event"));
  assert.ok(!picking.includes("data-gallery-new-event-fields"));
  assert.match(picking, /Create from Event sign-up/);

  const making = gallery({ events: [savedEvent], makingEvent: true });
  assert.ok(making.includes("data-gallery-new-event-fields"));
  assert.ok(making.includes("data-gallery-pick-saved"), "can go back to a saved event");
  assert.ok(!making.includes('id="gallery-event"'));
});

test("an inline event problem shows in place of the note", () => {
  const html = gallery({ eventError: "Seats must be a whole number, or blank for no limit." });
  assert.ok(html.includes('role="alert"'));
  assert.ok(html.includes("Seats must be a whole number"));
  assert.ok(!html.includes("data-gallery-new-event-note"));
});

test("other templates are unchanged", () => {
  const html = gallery({ picked: "contact" });
  assert.ok(!html.includes("data-gallery-new-event-fields"));
  assert.match(html, /Create from Contact/);
});

test("blankOneOffEvent is a week ahead at 19:00 with 50 seats", () => {
  assert.deepEqual(blankOneOffEvent(NOW), { date: "2027-03-08", time: "19:00", seats: "50" });
});

test("oneOffEventDraft names the event after the form and takes seats as its quota", () => {
  const { draft, error } = oneOffEventDraft("  Pottery night ", { date: "2027-03-08", time: "18:30", seats: "12" }, NOW);
  assert.equal(error, undefined);
  assert.equal(draft.id, null);
  assert.equal(draft.name, "Pottery night");
  assert.equal(draft.starts, "2027-03-08T18:30");
  assert.equal(ONE_OFF_EVENT_HOURS, 4);
  assert.equal(draft.ends, "2027-03-08T22:30");
  assert.equal(draft.quota, 12);
  assert.equal(draft.allDay, false);
  assert.equal(draft.closed, false);
  assert.equal(draft.opens, null);
  assert.equal(draft.closes, null);
});

test("oneOffEventDraft ends past midnight on the next day", () => {
  const { draft } = oneOffEventDraft("Late", { date: "2027-03-08", time: "22:00", seats: "" }, NOW);
  assert.equal(draft.ends, "2027-03-09T02:00");
  assert.equal(draft.quota, null, "blank seats is no limit");
});

test("oneOffEventDraft refuses what guests could not sign up for", () => {
  assert.match(oneOffEventDraft("x", { date: "", time: "19:00", seats: "5" }, NOW).error, /date and start time/);
  assert.match(oneOffEventDraft("x", { date: "2027-03-01", time: "09:00", seats: "5" }, NOW).error, /still to come/);
  assert.match(oneOffEventDraft("x", { date: "2027-03-08", time: "19:00", seats: "2.5" }, NOW).error, /whole number/);
  assert.match(oneOffEventDraft("x", { date: "2027-03-08", time: "19:00", seats: "-3" }, NOW).error, /whole number/);
  assert.match(oneOffEventDraft("x", { date: "2027-03-08", time: "19:00", seats: "0" }, NOW).error, /1 or more/);
});

beforeEach(() => {
  mock.restoreAll();
  useMiniApps.setState({ list: [], loaded: false, currentId: null, saved: null, draft: null, tab: "overview", saving: false, recordsVersion: 0 });
});

test("create opens the new app on the tab asked for, and on Fields otherwise", async () => {
  let seq = 0;
  mock.method(api, "saveMiniApp", async (d) => ({
    id: `app-${++seq}`,
    name: d.name,
    slug: `app-${seq}`,
    revision: 1,
    fields: d.fields,
    settings: d.settings,
    records: 0,
    createdAt: 1,
    updatedAt: 1,
  }));
  mock.method(api, "listMiniApps", async () => []);
  const from = { name: "Sign-up", fields: [], settings: DEFAULT_SETTINGS };

  assert.equal(await useMiniApps.getState().create(from, { tab: "share" }), true);
  assert.equal(useMiniApps.getState().tab, "share");
  assert.equal(await useMiniApps.getState().create(from), true);
  assert.equal(useMiniApps.getState().tab, "fields");
});
