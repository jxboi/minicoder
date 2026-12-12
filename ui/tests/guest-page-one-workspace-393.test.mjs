// Run with node --test ui/tests/guest-page-one-workspace-393.test.mjs
// #393: everything guests read on a form (intro, questions, button text and
// the message after submitting) is edited on the Form tab, so a copy change
// that spans the intro and a question needs no tab switch. Settings keeps
// access, publishing and limits.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
globalThis.requestAnimationFrame ??= (cb) => setTimeout(cb, 0);
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};

const server = await uiServer();
after(() => server.close());
const { MiniAppBuilder } = await server.ssrLoadModule("/src/components/MiniAppBuilder.tsx");
const { GuestCopySettings, confirmationExample } = await server.ssrLoadModule("/src/components/MiniAppGuestCopy.tsx");
const { SettingsPane } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const { useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");
const { DEFAULT_SETTINGS } = await server.ssrLoadModule("/src/lib/mini-app-templates.ts");
const h = React.createElement;

function setForm(patch = {}, fields = [{ label: "Your name", name: "name", type: "text", required: true }]) {
  Object.assign(useMiniApps.getInitialState(), {
    draft: { id: "a1", name: "Volunteer QA", slug: "volunteer-qa", fields, settings: { ...DEFAULT_SETTINGS, ...patch } },
    saved: null,
    history: {},
  });
}

test("the form canvas shows the intro, questions, button and thank-you message together", () => {
  setForm({ description: "Help us run the fair.", submitLabel: "Sign me up", thanks: "Thanks! Your number is {{confirmation}}." });
  const html = renderToStaticMarkup(h(MiniAppBuilder));
  const intro = html.indexOf('data-copy="intro"');
  const question = html.indexOf("Your name");
  const submit = html.indexOf('data-copy="submit"');
  const thanks = html.indexOf('data-copy="thanks"');
  assert.ok(intro > 0 && intro < question && question < submit && submit < thanks, "in the order guests meet them");
  assert.match(html, /Help us run the fair\./);
  assert.match(html, /Sign me up/);
  assert.match(html, /Thanks! Your number is VOLUNT-7K3QX\./, "the message reads as guests see it");
  // Each one is a button that picks it for the side panel, like a question.
  assert.match(html, /<button type="button" class="builder-copy is-interactive builder-copy-intro" data-copy="intro" aria-pressed="false"/);
});

test("an empty intro or message offers to add one", () => {
  setForm({ description: "", thanks: "" });
  const html = renderToStaticMarkup(h(MiniAppBuilder));
  assert.match(html, /Add an intro guests read before the questions/);
  assert.match(html, /Add the message guests see after they submit/);
});

test("with Test form open the copy is shown but not pickable", () => {
  setForm({ description: "Hello" });
  const html = renderToStaticMarkup(h(MiniAppBuilder, { compact: true }));
  assert.match(html, /<div class="builder-copy builder-copy-intro" data-copy="intro">/);
  assert.doesNotMatch(html, /aria-pressed="(true|false)"[^>]*data-copy|data-copy="intro" aria-pressed/);
});

test("the side panel edits each part", () => {
  setForm({ description: "Help us run the fair.", submitLabel: "Sign me up" });
  const intro = renderToStaticMarkup(h(GuestCopySettings, { part: "intro" }));
  assert.match(intro, /data-copy-settings="intro"/);
  assert.match(intro, />Help us run the fair\.<\/textarea>/);
  const submit = renderToStaticMarkup(h(GuestCopySettings, { part: "submit" }));
  assert.match(submit, /Button text/);
  assert.match(submit, /value="Sign me up"/);
  const thanks = renderToStaticMarkup(h(GuestCopySettings, { part: "thanks" }));
  assert.match(thanks, /data-thanks-field/);
  assert.match(thanks, /Insert confirmation number/);
  for (const html of [intro, submit, thanks]) assert.match(html, /Access code, publishing and limits stay under/);
});

test("Settings no longer edits guest copy, and points to the Form tab", () => {
  setForm();
  const html = renderToStaticMarkup(h(SettingsPane));
  assert.match(html, /data-guest-copy-moved/);
  for (const gone of ["Description", ">Button<", "After submitting", "data-thanks-field"]) {
    assert.ok(!html.includes(gone), `${gone} is no longer in Settings`);
  }
  for (const kept of ["Access code", "What guests see after submitting", "Submissions a minute", "URL slug"]) {
    assert.ok(html.includes(kept), `${kept} stays in Settings`);
  }
});

test("confirmation examples follow the numbering setting", () => {
  assert.equal(confirmationExample("Gala RSVP", DEFAULT_SETTINGS), "GALA-7K3QX");
  assert.equal(confirmationExample("Gala", { ...DEFAULT_SETTINGS, confirmation: { prefix: "G", style: "in_order" } }), "G-0042");
});
