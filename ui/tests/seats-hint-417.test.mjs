// #417: the inline event explains "no seat limit" once, beside Seats; the
// placeholder no longer repeats it and the saved-under note stays.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
const storage = new Map();
globalThis.localStorage = window.localStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v) };

const server = await uiServer();
after(() => server.close());
const { MiniAppGalleryView } = await server.ssrLoadModule("/src/components/MiniAppGallery.tsx");
const h = React.createElement;
const gallery = (seats, props = {}) =>
  renderToStaticMarkup(h(MiniAppGalleryView, {
    yours: [], events: [], picked: "event_signup", name: "Pottery night", eventIds: [], eventId: null, busy: false,
    onClose() {}, onPick() {}, onNameChange() {}, onToggleEvent() {}, onEventChange() {},
    newEvent: { date: "2027-03-08", time: "19:00", seats }, onMakeEvent() {}, onNewEventChange() {},
    onCreate() {}, onRenameTemplate: async () => {}, onDeleteTemplate: async () => {}, ...props,
  }));

test("#417 one hint, beside Seats, tied to the box", () => {
  const html = gallery("");
  assert.equal(html.match(/no limit/gi)?.length, 1, "said once");
  assert.match(html, /id="gallery-seats-hint"[^>]*>Leave blank for no limit\.</);
  assert.match(html, /aria-describedby="gallery-seats-hint"[^>]*data-gallery-event-seats/);
  assert.doesNotMatch(html, /placeholder="No limit"/);
});

test("#417 the saved-under note stays, without the seat rule", () => {
  const html = gallery("20");
  assert.match(html, /data-gallery-new-event-note="true">Saved under Events as “Pottery night”\.</);
  assert.match(html, /Leave blank for no limit\./, "still shown with a number entered");
});

test("#417 an error still replaces the note, and the hint stays beside the box", () => {
  const html = gallery("abc", { eventError: "Seats must be a whole number, or blank for no limit." });
  assert.ok(!html.includes("data-gallery-new-event-note"));
  assert.match(html, /Leave blank for no limit\./);
});
