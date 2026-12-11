// Run with node --test ui/tests/simplify-360-368.test.mjs
// Duplicate UI removed by the simplification issues #360–#368.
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

import { readFileSync } from "node:fs";

const server = await uiServer();
const { EventSummary } = await server.ssrLoadModule("/src/components/Events.tsx");
const { TryConfirmationView } = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const { DateRangeStatus } = await server.ssrLoadModule("/src/components/DateFilters.tsx");
const h = React.createElement;
const src = (path) => readFileSync(new URL(`../src/${path}`, import.meta.url), "utf8");

test("#360 the step inspector shows trigger state; the switch stays in the toolbar", () => {
  const triggers = src("components/Triggers.tsx");
  const panel = triggers.slice(triggers.indexOf('<h4 className="section-title !mb-0">Trigger</h4>'));
  assert.ok(panel.includes("data-trigger-state"));
  assert.ok(!panel.slice(0, 1200).includes("<Switch"), "no switch inside the step panel");
  assert.ok(triggers.includes("Turn triggers on in the toolbar"));
});

test("#361 a valid date range adds no summary; a reversed one still alerts", () => {
  assert.equal(renderToStaticMarkup(h(DateRangeStatus, { from: "2026-12-05", to: "2026-12-11", locale: "en-GB" })), "");
  assert.match(renderToStaticMarkup(h(DateRangeStatus, { from: "2026-12-11", to: "2026-12-05", locale: "en-GB" })), /role="alert"/);
});

test("#362 the selected field's row menu gives way to its settings actions", () => {
  const builder = src("components/MiniAppBuilder.tsx");
  assert.ok(builder.includes("actionsElsewhere={!compact && sel === i}"));
  assert.ok(builder.includes("{!actionsElsewhere && <div className=\"relative\">"));
  // An invisible spacer keeps the selected row as wide as the others.
  assert.ok(builder.includes("{actionsElsewhere && <span className=\"builder-menu-button invisible\" aria-hidden />}"));
});

test("#363 with no form linked, the summary drops its Sign-up form tile", () => {
  const event = {
    id: "ev-1", name: "Clay night", description: "", location: "",
    starts: "2027-01-10T10:00", ends: "2027-01-10T12:00", timeZone: "UTC", allDay: false,
    startsAt: 1799575200000, endsAt: 1799582400000,
    quota: 5, seatsBy: null, opens: null, closes: null, opensAt: null, closesAt: null,
    closed: false, seatsTaken: 0, seatsLeft: 5, open: true, records: 0, createdAt: 0, updatedAt: 0,
  };
  const render = (appsState) => renderToStaticMarkup(h(EventSummary, { event, appsState, onCreateForm() {}, onOpenApp() {} }));
  const none = render({ status: "ready", apps: [] });
  assert.ok(!none.includes("data-no-linked-form"));
  assert.ok(!none.includes(">Sign-up form<"));
  assert.match(none, /No sign-up form is linked/, "the linked-forms section still says so");
  assert.match(render({ status: "error" }), />Unavailable</, "an error still shows");
});

test("#364 the practice receipt shows the confirmation number once", () => {
  const done = (message) => ({
    message,
    record: {
      id: "rec-1", appId: "app-1", revision: 1, values: { name: "Maya Sample" }, source: "practice", sourceRun: null,
      confirmation: "GZ-7Q2KD", eventId: null, seats: 0, status: null, createdAt: 0,
    },
  });
  const inMessage = renderToStaticMarkup(h(TryConfirmationView, { done: done("Your confirmation number is GZ-7Q2KD"), onViewRecord() {}, onAgain() {} }));
  assert.equal(inMessage.split("GZ-7Q2KD").length - 1, 1);
  const plain = renderToStaticMarkup(h(TryConfirmationView, { done: done("Thanks!"), onViewRecord() {}, onAgain() {} }));
  assert.match(plain, /data-try-confirmation[^>]*>GZ-7Q2KD</, "the fallback reference stays");
  assert.match(plain, /View practice record/);
});

test("#365 one row per saved test: Include named by the test, details separate", () => {
  const bundles = src("components/Bundles.tsx");
  assert.ok(!bundles.includes("Include {test.name}"));
  assert.ok(bundles.includes("aria-labelledby={`export-test-include-${index} export-test-name-${index}`}"));
});

test("#366 Inputs hide their Stop while a run is active; the toolbar keeps it", () => {
  const form = src("preview/InputForm.tsx");
  assert.ok(!form.includes("Stop the run"));
  assert.ok(form.includes("if (!running) runFromForm();"));
  assert.match(src("components/Topbar.tsx"), /title="Stop the run \(⌘\.\)"/);
});

test("#367 the result header leaves the failure cause to the banner", () => {
  const preview = src("preview/Preview.tsx");
  assert.ok(!preview.includes("{summary.error}"));
  // A result card after the failed step says it has nothing, not the same error again.
  const outputs = src("preview/Outputs.tsx");
  assert.ok(!outputs.includes("upstream.error"));
  assert.ok(outputs.includes("data-display-upstream-failed"));
});

test("#368 the toolbar routine button drops the revision badge", () => {
  const routine = src("components/Routine.tsx");
  assert.ok(!routine.includes('{published && <span className="routine-rev">r{status!.revision!.number}</span>}'));
  assert.ok(routine.includes("routine-edits"), "the unpublished-edits marker stays");
});
