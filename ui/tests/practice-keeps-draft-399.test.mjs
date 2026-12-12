// Run with node --test ui/tests/practice-keeps-draft-399.test.mjs
// #399: a practice submission never commits pending form edits without a yes.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const src = readFileSync(new URL("../src/components/MiniApps.tsx", import.meta.url), "utf8");

test("#399 practice with pending edits asks before saving the form", () => {
  assert.match(src, /if \(dirty && !confirmed\) \{\s*setConfirmSave\(true\);\s*return;/);
  assert.match(src, /Save form and practice submission/);
  assert.match(src, /void test\(true, true\)/);
});

test("#399 the note no longer promises a silent save", () => {
  assert.doesNotMatch(src, /also saves any pending form edits/);
});
