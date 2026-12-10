// Run with node --test ui/tests/webhook-reply-fields-279.test.mjs
// #279: a webhook's custom response status and body show only when it replies immediately.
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
const { SchemaForm, repliesAfterRun } = await server.ssrLoadModule("/src/inspector/SchemaForm.tsx");
const catalog = JSON.parse(await readFile(new URL("../src/lib/bindings/catalog.json", import.meta.url), "utf8"));
const nodes = Array.isArray(catalog) ? catalog : Object.values(catalog.nodes ?? catalog);
const schema = nodes.find((n) => n.kind === "trigger.webhook").configSchema;
const h = React.createElement;
const custom = { method: "POST", path: "orders", secret: "s3cret", responseStatus: 201, responseBody: "Queued by test." };
const render = (value) => renderToStaticMarkup(h(SchemaForm, { schema, value, onChange() {} }));

test("repliesAfterRun follows the respond field and its default", () => {
  assert.equal(repliesAfterRun(schema, { respond: "after run" }), true);
  assert.equal(repliesAfterRun(schema, { respond: "immediately" }), false);
  assert.equal(repliesAfterRun(schema, {}), false); // default is immediately
  assert.equal(repliesAfterRun({ properties: { respond: { type: "string", enum: ["a", "b"] } } }, { respond: "after run" }), false);
});

test("Immediately shows the custom response status and body after the reply mode", () => {
  const html = render({ ...custom, respond: "immediately" });
  const respond = html.indexOf(">Respond<");
  assert.ok(respond >= 0 && html.indexOf("Response status") > respond && html.indexOf("Response body") > respond);
  assert.match(html, /value="201"/);
  assert.match(html, /Queued by test\./);
  assert.doesNotMatch(html, /data-after-run-reply-hint/);
});

test("After run hides status and body, says the workflow supplies the reply, and keeps security fields", () => {
  const html = render({ ...custom, respond: "after run" });
  assert.doesNotMatch(html, /Response status/);
  assert.doesNotMatch(html, /Response body/);
  assert.doesNotMatch(html, /Queued by test\./);
  assert.match(html, /data-after-run-reply-hint/);
  assert.match(html, /The workflow supplies the reply/);
  assert.ok(html.indexOf("data-after-run-reply-hint") > html.indexOf(">Respond<"));
  assert.match(html, /Shared secret/);
  assert.match(html, /Delivery ID header/);
  assert.match(html, /Test body/);
});
