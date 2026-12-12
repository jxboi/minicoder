// #416: the New mini app preview shows the name typed in the Name box, as
// guests will see it; the template list keeps the template's own name.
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
const { MiniAppGalleryView, galleryPreviewTitle } = await server.ssrLoadModule("/src/components/MiniAppGallery.tsx");
const h = React.createElement;

const view = (picked, name) =>
  renderToStaticMarkup(h(MiniAppGalleryView, {
    yours: [], events: [], picked, name, eventIds: [], eventId: null, eventError: null, busy: false,
    onClose() {}, onPick() {}, onNameChange() {}, onToggleEvent() {}, onEventChange() {}, onCreate() {},
    onRenameTemplate: async () => {}, onDeleteTemplate: async () => {},
  }));
const heading = (html) => html.match(/data-gallery-preview-title="true">([^<]*)</)?.[1] ?? html.match(/data-gallery-preview-title="">([^<]*)</)?.[1];

test("#416 the preview heading follows the typed name", () => {
  const html = view("contact", "Pottery workshop questions");
  assert.equal(heading(html), "Pottery workshop questions");
});

test("#416 the template list still says which template is picked", () => {
  const html = view("contact", "Pottery workshop questions");
  const list = html.slice(0, html.indexOf("data-gallery-preview"));
  assert.match(list, />Contact</);
  assert.match(html, /Create from Contact/);
});

test("#416 with nothing typed, or only spaces, the template's name shows", () => {
  assert.equal(heading(view("contact", null)), "Contact");
  assert.equal(heading(view("contact", "   ")), "Contact");
  assert.equal(galleryPreviewTitle("", { id: "blank", name: "Blank" }), "Untitled mini app");
  assert.equal(galleryPreviewTitle(" Club night ", { id: "blank", name: "Blank" }), "Club night");
});
