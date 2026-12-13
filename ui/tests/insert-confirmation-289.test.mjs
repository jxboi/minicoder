// Run with node --test ui/tests/insert-confirmation-289.test.mjs
// #289: After submitting offers Insert confirmation number, event details
// only for event forms, and a plain preview; the saved format is unchanged.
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
const { ThanksMessageFieldView, thanksPreview, insertAt, CONFIRMATION_TOKEN } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const render = (props) =>
  renderToStaticMarkup(React.createElement(ThanksMessageFieldView, { onChange() {}, example: "VOLQA-7K3QX", ...props }));

test("a plain form says what guests see and offers only the confirmation number", () => {
  const html = render({ value: "Thanks!", eventLinked: false });
  assert.match(html, /This is what guests see after they submit\./);
  assert.match(html, /Insert confirmation number/);
  assert.doesNotMatch(html, /Insert event detail|event\.name|\{\{/);
});

test("an event form also offers event details by name", () => {
  const html = render({ value: "", eventLinked: true });
  assert.match(html, /aria-label="Insert event detail"/);
  for (const label of ["Registration status", "Event name", "Event start", "Event end", "Event location", "Seats left"]) {
    assert.match(html, new RegExp(`>${label}</option>`));
  }
});

test("inserting puts the token at the caret, spaced from neighbouring words", () => {
  assert.equal(CONFIRMATION_TOKEN, "{{confirmation}}");
  assert.deepEqual(insertAt("Your reference is", 17, 17, CONFIRMATION_TOKEN), { text: "Your reference is {{confirmation}}", caret: 34 });
  assert.equal(insertAt("Ref: .", 5, 5, CONFIRMATION_TOKEN).text, "Ref: {{confirmation}}.");
  assert.equal(insertAt("", 0, 0, CONFIRMATION_TOKEN).text, "{{confirmation}}");
  assert.equal(insertAt("Ref XXX please", 4, 7, CONFIRMATION_TOKEN).text, "Ref {{confirmation}} please");
});

test("the preview reads as a guest would see it, and existing templates still work", () => {
  assert.equal(thanksPreview("Thanks! Your reference is {{confirmation}}.", "VOLQA-7K3QX"), "Thanks! Your reference is VOLQA-7K3QX.");
  assert.equal(thanksPreview("{{ confirmation }} for {{event.name}} ({{status}})", "X-1"), "X-1 for [Event name] ([Registration status])");
  assert.equal(thanksPreview("Your customer ID is {{customer_id}}.", "X-1"), "Your customer ID is C-0042.");
  const html = render({ value: "Thanks! Your reference is {{confirmation}}.", eventLinked: false });
  assert.match(html, /data-thanks-preview[^>]*>Guests see: <span[^>]*>Thanks! Your reference is VOLQA-7K3QX\.<\/span>/);
  assert.match(html, /<textarea[^>]*>Thanks! Your reference is \{\{confirmation\}\}\.<\/textarea>/, "the saved text keeps its format");
});

test("an empty message shows no preview", () => {
  assert.doesNotMatch(render({ value: "  ", eventLinked: false }), /Guests see/);
});
