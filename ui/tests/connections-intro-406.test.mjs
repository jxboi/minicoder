// #406: Settings → Connections opens with a short, app-level intro; the HTTP
// credential syntax and host rules sit with the custom API connection.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, test } from "node:test";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.window.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });
globalThis.document = new EventTarget();
const storage = new Map();
globalThis.localStorage = window.localStorage = { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, v) };

const server = await uiServer();
after(() => server.close());
const src = readFileSync(new URL("../src/components/Settings.tsx", import.meta.url), "utf8");
const section = src.slice(src.indexOf("function ConnectionsSection()"), src.indexOf("data-connect-custom") + 2000);

test("#406 the custom API connection carries the HTTP syntax and host rules", () => {
  const custom = section.slice(section.indexOf("data-connect-custom"));
  assert.match(custom, /Custom API connection \(advanced\)/);
  assert.match(custom, /\{\{ secrets\.name \}\}/);
  assert.match(custom, /HTTP node's Auth field/);
  assert.match(custom, /only ever sent to the hosts you list/);
  assert.match(custom, /masked in run traces/);
});

test("#406 nothing technical comes before Connect an app", () => {
  const before = section.slice(0, section.indexOf("data-connect-apps"));
  assert.doesNotMatch(before, /secrets\.name|headers|hosts you list|HTTP node/);
  assert.match(section, /Connect Outlook[\s\S]*Connect Gmail[\s\S]*Connect Notion/);
});

test("#406 the desktop intro is short and app-level", () => {
  const intro = src.match(/\? "(Connect the apps[^"]+)"/)?.[1];
  assert.ok(intro, "the real-backend intro");
  assert.doesNotMatch(intro, /HTTP|secrets|header|host/i);
  assert.match(intro, /system keychain/);
  assert.match(intro, /only store the connection's name/);
});
