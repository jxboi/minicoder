// Run with node --test ui/tests/paused-link-note-291.test.mjs
// #291: a paused routine's published link says, in view, that it isn't
// accepting requests and how to turn it back on; the 503 stays in a tooltip.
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
const storage = new Map();
globalThis.localStorage = window.localStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v), removeItem: (k) => storage.delete(k) };

const server = await uiServer();
after(() => server.close());
const { LiveWebhookLinksView } = await server.ssrLoadModule("/src/components/Routine.tsx");

const hook = { node: "hook-1", label: "Echo hook", method: "POST", url: "http://127.0.0.1:8788/hooks/echo", hasSecret: false };
const render = (paused) => renderToStaticMarkup(React.createElement(LiveWebhookLinksView, { webhooks: [hook], paused, online: true }));
const NOTE = "This link isn&#x27;t accepting requests. Resume the workflow to turn it back on.";

test("a paused link says so beside it, without hovering", () => {
  const html = render(true);
  assert.match(html, /<p[^>]*role="status"[^>]*data-webhook-paused-note[^>]*>/);
  assert.ok(html.includes(NOTE));
  const url = html.indexOf("Copy URL");
  const note = html.indexOf("data-webhook-paused-note");
  const sample = html.indexOf("data-webhook-sample");
  assert.ok(url < note && note < sample, "the note sits right under the link, above the sample");
});

test("developers can still find the HTTP status", () => {
  const html = render(true);
  assert.match(html, /title="While paused, requests are refused: HTTP 503, or no answer when no other published routine keeps the runner listening\."/);
  assert.match(html, /title="Paused: requests are refused until resumed"/);
});

test("paused, the card points to Resume rather than repairing the runner", () => {
  const html = renderToStaticMarkup(React.createElement(LiveWebhookLinksView, { webhooks: [hook], paused: true, online: false }));
  assert.ok(html.includes(NOTE));
  assert.doesNotMatch(html, /Runner offline/);
  const offline = renderToStaticMarkup(React.createElement(LiveWebhookLinksView, { webhooks: [hook], paused: false, online: false }));
  assert.match(offline, /Runner offline: start or repair the runner/);
});

test("a running link shows no pause note", () => {
  const html = render(false);
  assert.doesNotMatch(html, /data-webhook-paused-note|accepting requests/);
  assert.match(html, /title="http:\/\/127\.0\.0\.1:8788\/hooks\/echo"/);
});
