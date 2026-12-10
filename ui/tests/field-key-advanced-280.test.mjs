// Run with node --test ui/tests/field-key-advanced-280.test.mjs
// #280: a mini app field's raw key sits under "Advanced field options", which opens by itself for a custom or duplicate key.
import assert from "node:assert/strict";
import { test } from "node:test";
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
const { keyIsCustom, relabel } = await server.ssrLoadModule("/src/lib/builder.ts");
const { FieldSettings } = await server.ssrLoadModule("/src/components/MiniAppBuilder.tsx");
const h = React.createElement;
const render = (fields, index = 0) => renderToStaticMarkup(h(FieldSettings, { index, fields, onPatch() {}, onAction() {} }));

test("keyIsCustom: a key that follows the label isn't custom; a hand-set one is", () => {
  assert.equal(keyIsCustom({ label: "Preferred name", name: "preferred_name" }), false);
  assert.equal(keyIsCustom({ label: "Preferred name", name: "" }), false);
  assert.equal(keyIsCustom({ label: "Preferred name", name: "volunteer_name" }), true);
  // Relabelling keeps following, or keeps the custom key, as before.
  assert.equal(relabel({ label: "Name", name: "name" }, "Preferred name").name, "preferred_name");
  assert.equal(relabel({ label: "Name", name: "volunteer_name" }, "Preferred name").name, "volunteer_name");
});

test("a key that follows the label is folded under Advanced field options, after Label, Type and Required", () => {
  const html = render([{ label: "Preferred name", name: "preferred_name", type: "text", required: false }]);
  assert.match(html, /data-field-advanced="closed"/);
  assert.match(html, /aria-expanded="false"/);
  assert.match(html, /data-field-advanced-key="true">preferred_name</); // summary still names it
  assert.doesNotMatch(html, />Key</);
  assert.doesNotMatch(html, /Custom key|Duplicate key/);
  const label = html.indexOf(">Label<");
  const type = html.indexOf(">Type<");
  const required = html.indexOf(">Required<");
  const advanced = html.indexOf("Advanced field options");
  assert.ok(label >= 0 && label < type && type < required && required < advanced);
});

test("a hand-set key opens the section with a Custom key flag and the Key field", () => {
  const html = render([{ label: "Preferred name", name: "volunteer_name", type: "text" }]);
  assert.match(html, /data-field-advanced="open"/);
  assert.match(html, /aria-expanded="true"/);
  assert.match(html, />Custom key</);
  assert.match(html, />Key</);
  assert.match(html, /value="volunteer_name"/);
  assert.match(html, /Guests never see it/);
});

test("a duplicate key opens the section, flags it and explains it", () => {
  const fields = [
    { label: "Email", name: "email", type: "email" },
    { label: "Email", name: "email", type: "email" },
  ];
  const html = render(fields, 1);
  assert.match(html, /data-field-advanced="open"/);
  assert.match(html, />Duplicate key</);
  assert.match(html, /data-key-duplicate/);
  assert.match(html, /aria-invalid="true"/);
  assert.match(html, /only the first counts/);
});

test("choices still show before the advanced section", () => {
  const html = render([{ label: "Meal", name: "meal", type: "select", options: "Fish\nVeg" }]);
  assert.ok(html.indexOf(">Choices<") >= 0 && html.indexOf(">Choices<") < html.indexOf("Advanced field options"));
});
