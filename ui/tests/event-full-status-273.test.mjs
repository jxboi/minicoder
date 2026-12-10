// Run with node --test ui/tests/event-full-status-273.test.mjs
// #273: an event with no seats left leads with an amber Full status.
import assert from "node:assert/strict";
import { test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};

const server = await uiServer();
const { EventSummary } = await server.ssrLoadModule("/src/components/Events.tsx");
const h = React.createElement;

function event(over) {
  return {
    id: "ev-1", name: "One-seat workshop", description: "", location: "",
    starts: "2027-01-10T10:00", ends: "2027-01-10T12:00", timeZone: "UTC", allDay: false,
    startsAt: 1799575200000, endsAt: 1799582400000,
    quota: 1, seatsBy: null, opens: null, closes: null, opensAt: null, closesAt: null,
    closed: false, seatsTaken: 1, seatsLeft: 0, open: true, records: 2, createdAt: 0, updatedAt: 0,
    ...over,
  };
}
const render = (e) =>
  renderToStaticMarkup(h(EventSummary, { event: e, appsState: { status: "loading" }, onCreateForm() {}, onOpenApp() {} }));
const registration = (html) => html.match(/<span class="([^"]*)" data-registration-state="true">([^<]*)</);

test("a full event still taking sign-ups leads with Full; registration is secondary", () => {
  const html = render(event());
  assert.match(html, /data-event-full[^>]*>.*Full · 0 seats left/);
  assert.ok(html.indexOf("data-event-full") < html.indexOf(">Seats<"), "Full comes first in the summary");
  assert.match(html, /recorded as full/);
  const [, cls, text] = registration(html);
  assert.equal(text, "Taking sign-ups");
  assert.match(cls, /is-secondary/);
  assert.doesNotMatch(cls, /is-open/);
});

test("a full event closed by hand still shows Full", () => {
  const html = render(event({ closed: true, open: false }));
  assert.match(html, /Full · 0 seats left/);
  assert.match(html, /Every seat is taken\./);
  assert.equal(registration(html)[2], "Closed by hand");
});

test("events with seats left or no limit show no Full status", () => {
  for (const e of [event({ quota: 5, seatsLeft: 4 }), event({ quota: null, seatsLeft: null })]) {
    const html = render(e);
    assert.doesNotMatch(html, /data-event-full/);
    assert.match(registration(html)[1], /is-open/);
  }
});
