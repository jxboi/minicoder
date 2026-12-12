// Run with node --test ui/tests/overview-open-submission-394.test.mjs
// #394: an Overview row opens the submission itself, and Close goes back.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const apps = readFileSync(new URL("../src/components/MiniApps.tsx", import.meta.url), "utf8");
const store = readFileSync(new URL("../src/store/miniApps.ts", import.meta.url), "utf8");
const overview = readFileSync(new URL("../src/components/MiniAppOverview.tsx", import.meta.url), "utf8");

test("#394 showRecord asks Records to open the drawer and remembers the tab to return to", () => {
  assert.match(store, /openRecord: \{ confirmation, returnTo: s\.tab === "records" \? null : s\.tab \}/);
});

test("#394 Records opens the requested submission and Close returns to the prior tab", () => {
  assert.match(apps, /r\.confirmation === wanted\.confirmation/);
  assert.match(apps, /setViewing\(hit\.id\)/);
  assert.match(apps, /useMiniApps\.getState\(\)\.setTab\(back\)/);
});

test("#394 Overview rows say they open the submission", () => {
  assert.match(overview, /Open submission \$\{r\.confirmation\}/);
  assert.doesNotMatch(overview, /Open in Records/);
});
