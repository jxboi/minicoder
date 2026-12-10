// Run with node --test ui/tests/notion-token-message-287.test.mjs
// #287: a refused Notion token gets one message and the retry step, with
// Notion's 401 answer folded under Diagnostics and the token never shown.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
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
const { notionTokenError, NOTION_TOKEN_REFUSED } = await server.ssrLoadModule("/src/lib/errors.ts");
const { NotionTokenErrorView } = await server.ssrLoadModule("/src/components/Notion.tsx");

// What `check_token` returns today for Notion's 401.
const REFUSED =
  "Notion refused this token; copy it again from the integration's Configuration tab (Notion answered 401 Unauthorized (the token was refused): API token is invalid.)";

test("the backend still words a refused token this way", () => {
  const rust = readFileSync(new URL("../../crates/flow-nodes/src/nodes/notion.rs", import.meta.url), "utf8");
  assert.match(rust, /"Notion refused this token; copy it again from the integration's Configuration tab \(\{e\}\)"/);
  assert.match(rust, /"Notion answered \{status\}\{hint\}\{\}"/);
  assert.match(rust, /401 => " \(the token was refused\)"/);
});

test("a refused token says it once, with the retry step, and keeps the 401 as a detail", () => {
  const { message, detail } = notionTokenError(REFUSED);
  assert.equal(message, "Notion didn't accept this token. Copy a fresh token from your Notion integration's Configuration tab, paste it here, and try again.");
  assert.equal(message, NOTION_TOKEN_REFUSED);
  assert.doesNotMatch(message, /401|Unauthorized|refused/);
  assert.equal(detail, "Notion answered 401 Unauthorized (the token was refused): API token is invalid.");
});

test("a token-shaped string in Notion's answer is masked", () => {
  const { detail } = notionTokenError(
    "Notion refused this token; copy it again from the integration's Configuration tab (Notion answered 401 Unauthorized (the token was refused): ntn_abc123SECRET is invalid)",
  );
  assert.doesNotMatch(detail, /abc123SECRET/);
  assert.match(detail, /ntn_…/);
});

test("a timeout or a non-integration token keeps its own message", () => {
  for (const raw of ["operation timed out", "this token isn't an integration's; create an internal integration and copy its token"]) {
    assert.deepEqual(notionTokenError(raw), { message: raw, detail: null });
  }
});

test("the dialog shows the message, with the 401 folded under Diagnostics", () => {
  const html = renderToStaticMarkup(React.createElement(NotionTokenErrorView, notionTokenError(REFUSED)));
  assert.match(html, /role="alert"/);
  assert.match(html, /Notion didn&#x27;t accept this token\./);
  assert.match(html, /<details[^>]*data-notion-error-detail[^>]*><summary[^>]*>Diagnostics<\/summary>/);
  assert.doesNotMatch(html, /<details[^>]*\sopen/);
  assert.equal((html.match(/401/g) ?? []).length, 1, "the 401 appears once, in Diagnostics");
  const plain = renderToStaticMarkup(React.createElement(NotionTokenErrorView, notionTokenError("operation timed out")));
  assert.match(plain, /operation timed out/);
  assert.doesNotMatch(plain, /Diagnostics/);
});
