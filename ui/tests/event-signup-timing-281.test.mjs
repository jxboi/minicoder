// Run with node --test ui/tests/event-signup-timing-281.test.mjs
// #281: sign-up timing shows as one line by default; custom Opens/Closes sit behind "Set custom sign-up times".
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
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
const { RegistrationTimingView, signupTiming } = await server.ssrLoadModule("/src/components/Events.tsx");
const h = React.createElement;
const render = (props) =>
  renderToStaticMarkup(h(RegistrationTimingView, { opens: null, closes: null, expanded: false, onExpand() {}, onUseDefault() {}, onChange() {}, ...props }));

test("signupTiming says the default in one line and describes custom times", () => {
  assert.deepEqual(signupTiming(null, null), { custom: false, summary: "Opens now · closes when the event starts", problem: null });
  assert.equal(signupTiming("2027-01-05T09:00", null).summary, "Opens 5 Jan 2027, 09:00 · closes when the event starts");
  assert.equal(signupTiming(null, "2027-01-11T18:00").summary, "Opens now · closes 11 Jan 2027, 18:00");
  assert.equal(signupTiming("  ", "").custom, false);
  assert.equal(signupTiming("2027-01-10T09:00", "2027-01-09T09:00").problem, "Closes is before Opens, so sign-ups would never open.");
  assert.equal(signupTiming("2027-01-10T09:00", "2027-01-10T09:00").problem !== null, true);
  assert.equal(signupTiming("2027-01-05T09:00", "2027-01-11T18:00").problem, null);
});

test("by default: one line and Set custom sign-up times, with no date inputs", () => {
  const html = render({});
  assert.match(html, /data-signup-timing="default"/);
  assert.match(html, /Opens now · closes when the event starts/);
  assert.match(html, /Set custom sign-up times/);
  assert.doesNotMatch(html, /datetime-local/);
  assert.doesNotMatch(html, /Use default timing/);
});

test("custom times show the inputs, the summary and Use default timing", () => {
  const html = render({ opens: "2027-01-05T09:00", expanded: true });
  assert.match(html, /data-signup-timing="custom"/);
  assert.match(html, /Opens 5 Jan 2027, 09:00 · closes when the event starts/);
  assert.equal((html.match(/type="datetime-local"/g) ?? []).length, 2);
  assert.match(html, /value="2027-01-05T09:00"/);
  assert.match(html, /Use default timing/);
  assert.doesNotMatch(html, /Set custom sign-up times/);
});

test("a window that closes before it opens is flagged right away", () => {
  const html = render({ opens: "2027-01-10T09:00", closes: "2027-01-09T09:00", expanded: true });
  assert.match(html, /role="alert"/);
  assert.match(html, /Closes is before Opens/);
  assert.match(html, /aria-invalid="true"/);
});

test("the editor opens custom timing for events that have it, and keeps Status visible", async () => {
  const src = await readFile(new URL("../src/components/Events.tsx", import.meta.url), "utf8");
  assert.match(src, /const hasCustomTiming = !!\(draft\.opens \|\| draft\.closes\);/);
  assert.match(src, /useState\(hasCustomTiming\)/);
  assert.match(src, /if \(hasCustomTiming\) setCustomTiming\(true\);/);
  const reg = src.slice(src.indexOf("<RegistrationTimingView"), src.indexOf("While registration is closed"));
  assert.match(reg, /<Labeled label="Status">/);
  assert.match(reg, /set\(\{ opens: null, closes: null \}\)/);
});
