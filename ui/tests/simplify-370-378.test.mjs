// Run with node --test ui/tests/simplify-370-378.test.mjs
// Simplification batch #370–#378: each removes a duplicate control or readout.
import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";

const src = (path) => readFileSync(new URL(`../src/${path}`, import.meta.url), "utf8");

test("#370 the inspector's form preview is read-only and sends answers to Preview", () => {
  const editor = src("inspector/FormFieldsEditor.tsx");
  const preview = editor.slice(editor.indexOf("function FormPreview"));
  assert.ok(!preview.includes("useState"), "no separate answer state");
  assert.ok(preview.includes("<fieldset disabled"));
  assert.ok(preview.includes('setMode("preview")'));
  assert.ok(preview.includes("data-form-preview-hidden"), "hidden-field note stays");
});

test("#371 with no key, Explain is hidden and the callout is the one setup action", () => {
  const assist = src("inspector/NodeAssist.tsx");
  assert.ok(assist.includes("{!missing && (\n          <SparkButton"));
  assert.ok(assist.includes("{explanation && !missing && ("));
});

test("#373 the selected provider card drops its Default badge", () => {
  const settings = src("components/Settings.tsx");
  assert.ok(!settings.includes(">Default</span>"));
  assert.ok(!settings.includes("isDefault"));
});

test("#374 the Inbox badge hides while Inbox is open; the header keeps the count and its urgency", () => {
  assert.ok(src("components/Sidebar.tsx").includes("{total > 0 && !active && ("));
  const inbox = src("components/Inbox.tsx");
  assert.ok(inbox.includes("data-inbox-total data-failing={failures.length > 0 || undefined}"));
  assert.ok(inbox.includes('failures.length > 0 ? "text-[var(--danger)]"'));
});

test("#375 the Records tab label has no total", () => {
  assert.ok(!src("components/MiniApps.tsx").includes('{t === "records" && <span'));
});

test("#376 Form trigger rows show a key only when it is custom, missing or used twice", () => {
  const editor = src("inspector/FormFieldsEditor.tsx");
  assert.ok(editor.includes('{(!key || dupes.has(key) || (s(it.name).trim() !== "" && s(it.name).trim() !== nameFromLabel(s(it.label)))) && ('));
  assert.ok(editor.includes('row("Key", input("name"'), "the Key stays editable in details");
});

test("#377 the sidebar template shortcut hides while the empty canvas offers Browse templates", () => {
  const sidebar = src("components/Sidebar.tsx");
  assert.ok(sidebar.includes("const emptyCanvas = !inInbox && inEditor && graphEmpty && !composing && currentId !== null;"));
  assert.ok(sidebar.includes("{!emptyCanvas && <button"));
  assert.ok(src("canvas/Canvas.tsx").includes("Browse templates"));
});

test("#378 workflow rows drop their unlabeled node counts", () => {
  assert.ok(!src("components/Sidebar.tsx").includes("w.nodeCount"));
});
