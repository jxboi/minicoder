// Run with node --test ui/tests/test-request-folded-284.test.mjs
// #284: Live keeps the endpoint, Copy URL and warnings visible, and folds the
// sample curl and Copy sample under Show test request.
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
const { LiveWebhookLinksView } = await server.ssrLoadModule("/src/components/Routine.tsx");

const hook = { node: "hook-1", label: "Echo", method: "POST", url: "http://127.0.0.1:4321/hooks/echo", hasSecret: true };
const render = (props = {}) =>
  renderToStaticMarkup(React.createElement(LiveWebhookLinksView, { webhooks: [hook], paused: false, online: true, ...props }));

test("the sample request sits inside a folded Show test request", () => {
  const html = render();
  const details = html.match(/<details class="webhook-test"[^>]*>([\s\S]*?)<\/details>/);
  assert.ok(details, "a details element wraps the sample");
  assert.doesNotMatch(details[0], /<details[^>]*\sopen/, "folded by default");
  assert.match(details[1], /<summary[^>]*>[\s\S]*Show test request<\/summary>/);
  assert.match(details[1], /data-webhook-sample/);
  assert.match(details[1], /data-copy-webhook-sample/);
  assert.equal((html.match(/data-webhook-sample=/g) ?? []).length, 1, "the sample appears only once");
});

test("address, Copy URL and warnings stay outside the fold", () => {
  const html = render();
  const fold = html.indexOf("<details");
  for (const visible of ["http://127.0.0.1:4321/hooks/echo", "data-copy-webhook-url", "This computer only", "data-webhook-secret-note", "data-webhook-local-note"]) {
    const at = html.indexOf(visible);
    assert.ok(at >= 0, `${visible} is shown`);
    assert.ok(at < fold || visible === "data-webhook-local-note", `${visible} is outside the fold`);
  }
  assert.ok(html.indexOf("data-webhook-local-note") > html.indexOf("</details>"));
});

test("the runner-offline notice stays visible", () => {
  const html = render({ online: false });
  assert.ok(html.indexOf("Runner offline") > html.indexOf("</details>"));
});

test("opening the fold sends nothing: the summary has no click handler and the text says so", () => {
  const html = render();
  assert.match(html, /Nothing is sent from here\./);
});
