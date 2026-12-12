// Run with node --test ui/tests/runner-advanced-285.test.mjs
// #285: Settings → Routines leads with serving, sharing and the public
// address, and folds the runner's port and queue size under Advanced runner
// settings, with a summary when either differs from its default.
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
const { runnerAdvancedSummary, runnerAdvancedProblem, RUNNER_DEFAULTS } = await server.ssrLoadModule("/src/components/Settings.tsx");

const source = readFileSync(new URL("../src/components/Settings.tsx", import.meta.url), "utf8");
const section = source.slice(source.indexOf("function RoutinesSection()"), source.indexOf("function AppearanceSection()"));

test("the defaults match the backend's", () => {
  assert.deepEqual({ ...RUNNER_DEFAULTS }, { webhookPort: 8788, queueCapacity: 32 });
  const rust = readFileSync(new URL("../../crates/flow-app/src/routines.rs", import.meta.url), "utf8");
  assert.match(rust, /webhook_port: 8788,/);
  assert.match(rust, /queue_capacity: 32,/);
});

test("the summary says when the defaults are in use, and lists what differs", () => {
  assert.equal(runnerAdvancedSummary(8788, 32), "Port and queue size use their defaults");
  assert.equal(runnerAdvancedSummary(8788, 33), "Queue of 33 runs per routine");
  assert.equal(runnerAdvancedSummary(9001, 32), "Port 9001");
  assert.equal(runnerAdvancedSummary(9001, 1), "Port 9001 · Queue of 1 run per routine");
});

test("port and queue size sit in the folded section, after serving, sharing and the public address", () => {
  const details = section.indexOf("<details");
  assert.ok(details > 0, "Advanced runner settings is a details element");
  assert.ok(!/<details[^>]*\sopen[=\s>]/.test(section.slice(details, details + 300)), "folded by default");
  for (const first of ["data-setting-published-webhooks", "<LocalNetworkSettingView", "Your own public address"]) {
    const at = section.indexOf(first);
    assert.ok(at >= 0 && at < details, `${first} comes before the fold`);
  }
  const end = section.indexOf("</details>");
  for (const inside of ["Runner's webhook port", "Queue per routine"]) {
    const at = section.indexOf(inside);
    assert.ok(at > details && at < end, `${inside} is inside the fold`);
  }
});

test("a port or queue size that can't be saved opens the section so its error shows", () => {
  assert.equal(runnerAdvancedProblem("8788", "32"), false);
  assert.equal(runnerAdvancedProblem("", ""), false, "not before the settings load");
  assert.equal(runnerAdvancedProblem("80", "32"), true);
  assert.equal(runnerAdvancedProblem("8788", "0"), true);
  assert.match(section, /if \(advancedProblem && advancedRef\.current\) advancedRef\.current\.open = true;/);
});

test("a problem also shows in the folded summary, so closing the section can't hide it", async () => {
  const { runnerAdvancedProblemText } = await server.ssrLoadModule("/src/components/Settings.tsx");
  assert.equal(runnerAdvancedProblemText("80", "32"), "Not saved: the port must be between 1024 and 65535.");
  assert.equal(runnerAdvancedProblemText("80", "0"), "Not saved: the port must be between 1024 and 65535, and the queue size must be from 1 to 10000.");
  // #387: only while folded; open, each error shows (and is announced) beside its field.
  assert.match(section, /advancedProblem && !advancedOpen \? \([\s\S]*?role="alert"[\s\S]*?runnerAdvancedProblemText\(port, capacity\)/);
  assert.match(section, /onToggle=\{\(e\) => setAdvancedOpen\(/);
  assert.match(section, /role=\{portValid \? undefined : "alert"\}/);
  assert.match(section, /role=\{capacityValid \? undefined : "alert"\}/);
});
