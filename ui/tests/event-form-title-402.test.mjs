// #402: a sign-up form created from a saved event starts named after the
// event; from the general gallery it keeps the template's name.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
const storage = new Map();
globalThis.localStorage = window.localStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v) };

const server = await uiServer();
after(() => server.close());
const { galleryDefaultName, pickGalleryTemplate } = await server.ssrLoadModule("/src/components/MiniAppGallery.tsx");
const events = [{ id: "e1", name: "Spring pottery workshop" }, { id: "e2", name: "  " }];

test("#402 opened from an event, the name starts as the event's name", () => {
  assert.equal(galleryDefaultName(null, "e1", events), "Spring pottery workshop");
});

test("#402 from the general gallery, the template name is kept", () => {
  assert.equal(galleryDefaultName(null, null, events), null);
});

test("#402 what the organizer types wins, including an emptied field", () => {
  assert.equal(galleryDefaultName("May wheel class", "e1", events), "May wheel class");
  assert.equal(galleryDefaultName("", "e1", events), "");
});

test("#402 an event that isn't loaded yet, or has a blank name, falls back to the template", () => {
  assert.equal(galleryDefaultName(null, "missing", events), null);
  assert.equal(galleryDefaultName(null, "e2", events), null);
});

test("#402 picking another template still starts from the event's name", () => {
  const next = pickGalleryTemplate("event_signup", "rsvp", null);
  assert.equal(galleryDefaultName(next.name, "e1", events), "Spring pottery workshop");
});
