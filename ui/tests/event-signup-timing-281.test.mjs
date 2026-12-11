// Run with node --test ui/tests/event-signup-timing-281.test.mjs
// #281: sign-up timing shows as one line by default; custom Opens/Closes sit behind "Set custom sign-up times".
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { mock, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";
import { dayAllowed, valueAllowed } from "../src/lib/date-picker.ts";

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
const { eventDraftProblem, eventTimesProblem, registrationWindowProblem } = await server.ssrLoadModule("/src/lib/events.ts");
const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { NEW_EVENT_KEY, useEvents } = await server.ssrLoadModule("/src/store/events.ts");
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
  assert.equal((html.match(/data-date-picker="(Opens|Closes)"/g) ?? []).length, 2);
  assert.match(html, /value="Tue 5 Jan 2027, 09:00"/);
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

test("the date pickers can't go backwards: Closes starts at Opens, Opens stops at Closes (#347)", async () => {
  const src = await readFile(new URL("../src/components/Events.tsx", import.meta.url), "utf8");
  assert.match(src, /label="Opens"[\s\S]*?limits=\{\{ max: closes, maxExclusive: true \}\}/);
  assert.match(src, /label="Closes"[\s\S]*?limits=\{\{ min: opens, minExclusive: true \}\}/);
  const closes = { min: "2027-01-05T09:00", minExclusive: true };
  assert.equal(dayAllowed("2027-01-04", closes, "datetime"), false);
  assert.equal(valueAllowed("2027-01-05T09:00", closes, "datetime"), false);
  assert.equal(valueAllowed("2027-01-05T09:05", closes, "datetime"), true);
  const opens = { max: "2027-01-11T18:00", maxExclusive: true };
  assert.equal(dayAllowed("2027-01-12", opens, "datetime"), false);
  assert.equal(valueAllowed("2027-01-11T18:00", opens, "datetime"), false);
  // With only one set, the other has no limit.
  assert.equal(dayAllowed("2099-01-01", { max: null, maxExclusive: true }, "datetime"), true);
});

test("eventDraftProblem catches backwards event and registration times", () => {
  const ok = { starts: "2027-02-06T10:00", ends: "2027-02-06T12:00", allDay: false, opens: null, closes: null };
  assert.equal(eventDraftProblem(ok), null);
  assert.equal(eventTimesProblem({ ...ok, ends: "2027-02-06T09:00" }), "Ends must be after Starts.");
  assert.equal(eventTimesProblem({ ...ok, ends: "2027-02-06T10:00" }), "Ends must be after Starts.");
  assert.equal(eventTimesProblem({ starts: "2027-02-06", ends: "2027-02-06", allDay: true }), null); // one-day all-day event
  assert.equal(eventTimesProblem({ starts: "2027-02-06", ends: "2027-02-05", allDay: true }), "Ends must be after Starts.");
  assert.equal(registrationWindowProblem("2027-01-10T09:00", null), null);
  assert.equal(eventDraftProblem({ ...ok, opens: "2027-01-10T09:00", closes: "2027-01-09T09:00" }), "Closes is before Opens, so sign-ups would never open.");
});

test("Save refuses a backwards window without calling the server, and Save is disabled for it", async () => {
  const draft = {
    id: null, name: "Pottery workshop", description: "", location: "", starts: "2027-02-06T10:00", ends: "2027-02-06T12:00",
    timeZone: "Asia/Singapore", allDay: false, quota: 12, seatsBy: null, opens: "2027-01-20T09:00", closes: "2027-01-10T09:00", closed: false,
  };
  useEvents.setState({ list: [], creatingNew: true, selectedId: null, drafts: { [NEW_EVENT_KEY]: draft }, saving: null, changingRegistration: false });
  const calls = mock.method(api, "saveEvent", async () => { throw new Error("should not be called"); });
  assert.equal(await useEvents.getState().save(), null);
  assert.equal(calls.mock.callCount(), 0);
  assert.equal(useEvents.getState().drafts[NEW_EVENT_KEY], draft, "the draft is kept to fix");
  mock.restoreAll();

  const src = await readFile(new URL("../src/components/Events.tsx", import.meta.url), "utf8");
  assert.match(src, /disabled=\{!dirty \|\| !!saving \|\| changingRegistration \|\| !!eventDraftProblem\(draft\)\}/);
  assert.match(src, /limits=\{\{ min: draft\.starts \|\| null, minExclusive: !draft\.allDay \}\}/);
});
