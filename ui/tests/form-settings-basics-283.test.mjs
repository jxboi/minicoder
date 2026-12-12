// Run with node --test ui/tests/form-settings-basics-283.test.mjs
// #283: Settings shows the guest-facing basics first and folds URL slug,
// confirmation numbering, the per-minute limit and Count on Overview under
// Advanced form options, with a summary of what's changed.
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
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};

const server = await uiServer();
after(() => server.close());
const { SettingsPane, advancedFormSummary } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const { useMiniApps } = await server.ssrLoadModule("/src/store/miniApps.ts");
const { DEFAULT_SETTINGS } = await server.ssrLoadModule("/src/lib/mini-app-templates.ts");


const settings = (patch = {}) => ({ ...DEFAULT_SETTINGS, ...patch });

function render(patch = {}, fields = []) {
  // Server rendering reads the store's initial state, so set the form there.
  Object.assign(useMiniApps.getInitialState(), {
    draft: { id: "a1", name: "Volunteer QA", slug: "volunteer-qa", fields, settings: settings(patch) },
    saved: null,
  });
  return renderToStaticMarkup(React.createElement(SettingsPane));
}

test("basics come before the folded Advanced form options", () => {
  const html = render();
  const advanced = html.indexOf("data-form-advanced");
  assert.ok(advanced > 0, "Advanced form options is rendered");
  // The intro, button and thank-you message moved to the Form tab (#393).
  for (const basic of ["data-guest-copy-moved", "data-event-settings", "Access code", "What guests see after submitting"]) {
    const at = html.indexOf(basic);
    assert.ok(at >= 0 && at < advanced, `${basic} shows before Advanced form options`);
  }
  for (const technical of ["URL slug", "Confirmation numbers", "Submissions a minute", "Count on Overview"]) {
    assert.ok(html.indexOf(technical) > advanced, `${technical} is inside Advanced form options`);
  }
  assert.match(html, /<details class="form-advanced[^"]*" data-form-advanced="true">/, "folded by default (no open attribute)");
});

test("the summary says the defaults are in use on a new form", () => {
  assert.equal(advancedFormSummary(settings()), "URL, confirmation numbers and rate limit use their defaults");
  assert.match(render(), /data-form-advanced-summary="true">URL, confirmation numbers and rate limit use their defaults</);
});

test("the summary lists configured overrides", () => {
  const s = settings({ confirmation: { prefix: "VOLQA", style: "in_order" }, maxPerMinute: 10, countBy: "guests" });
  assert.equal(advancedFormSummary(s, "Guests"), "Prefix VOLQA · Numbers in order · 10 submissions a minute · Overview counts Guests");
  assert.equal(advancedFormSummary(settings({ maxPerMinute: 1 })), "1 submission a minute");
  const html = render(
    { confirmation: { prefix: "VOLQA", style: "in_order" }, countBy: "guests" },
    [{ label: "Guests", name: "guests", type: "number" }],
  );
  assert.match(html, /data-form-advanced-summary="true">Prefix VOLQA · Numbers in order · Overview counts Guests</);
});

test("values stay in the folded section so nothing is lost", () => {
  const html = render({ confirmation: { prefix: "VOLQA", style: "in_order" }, maxPerMinute: 7 });
  assert.match(html, /value="volunteer-qa"/);
  assert.match(html, /value="VOLQA"/);
  assert.match(html, /value="7"/);
  assert.match(html, /data-confirmation-example="true">VOLQA-0042</);
});

test("access status stays visible in the basics", () => {
  assert.match(render(), /Anyone with the link can open the form\./);
  assert.match(render({ accessCode: "rsvp" }), /Guests must enter this code with their answers\./);
});
