// Run with node --test ui/tests/simplify-382-389.test.mjs
// #382–#389: remove or merge UI that repeated itself or could not be used.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

const src = (p) => readFile(new URL(`../src/${p}`, import.meta.url), "utf8");

test("#382 History in the Routine popover opens the docked history directly", async () => {
  const s = await src("components/Routine.tsx");
  assert.doesNotMatch(s, /Open published history<\/button>|>\s*Open published history\s*</);
  assert.doesNotMatch(s, /role="tablist"/);
  assert.match(s, /setDocked\(id\);\s*setOpen\(false\);\s*trigger\.current\?\.focus\(\);/);
  const panel = s.slice(s.indexOf("function RoutinePanel"), s.indexOf("export function RoutineHistoryDock"));
  assert.doesNotMatch(panel, /<History /, "the popover no longer lists runs");
  assert.match(panel, /data-open-published-history/);
  assert.doesNotMatch(await src("store/routines.ts"), /panelTab/);
});

test("#383 the trace header shows the step type only when the name differs", async () => {
  const s = await src("preview/Trace.tsx");
  assert.match(s, /const name = node\.label \|\| kindLabel;/);
  assert.match(s, /\{name !== kindLabel && <div[^>]*data-trace-kind>\{kindLabel\}<\/div>\}/);
});

test("#384 #385 #386 Share: no raw route, one no-workflow line, no empty QR card", async () => {
  const s = await src("components/MiniAppShare.tsx");
  assert.doesNotMatch(s, /<code className="font-mono">\/apps\/\{app\.slug\}<\/code>/);
  assert.match(s, /serves the page even with the editor closed/);
  assert.match(s, /"Submissions are saved\. No workflow runs, so guests see your confirmation message\."/);
  assert.match(s, /share\.respondNote && share\.routines\.length > 1 &&/);
  assert.doesNotMatch(s, /No QR code for this address/);
  assert.doesNotMatch(s, /rounded-lg border border-line p-3 text-\[12px\] text-muted" data-share-no-qr/);
  assert.match(s, /\{withQr && \(\s*<QrCard/);
  assert.match(s, /This link works only on this computer\./);
});

test("#388 one picked run is a prompt; two show Compare runs", async () => {
  const s = await src("preview/History.tsx");
  assert.doesNotMatch(s, /Compare \{picked\.length\}\/2/);
  assert.match(s, /picked\.length < 2 \? \(\s*<span[^>]*data-compare-prompt>\s*Pick one more run/);
  assert.match(s, /<Columns2 size=\{12\} \/> Compare runs/);
  assert.match(s, /title="Clear the selection"/);
});

test("#389 the workflow-wait hint shows only with Wait for a workflow result", async () => {
  const s = await src("components/MiniApps.tsx");
  assert.match(s, /hint=\{s\.respond === "with the result" \? "With one connected published workflow, the page waits up to 30 seconds for its result\." : undefined\}/);
});
