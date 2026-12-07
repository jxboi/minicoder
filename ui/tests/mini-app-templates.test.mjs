// Run with node --test ui/tests/mini-app-templates.test.mjs
// The built-in mini app templates (docs/MINI-APPS-PLAN.md, Phase 2) live in
// the UI and in `crates/flow-app` for the CLI; the two lists must match.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { uiServer } from "./support/vite.mjs";

const server = await uiServer();
const { BUILTIN_TEMPLATES } = await server.ssrLoadModule("/src/lib/mini-app-templates.ts");
const { formFields } = await server.ssrLoadModule("/src/lib/form-fields.ts");
const rust = JSON.parse(readFileSync(new URL("../../crates/flow-app/src/mini_app_templates.json", import.meta.url), "utf8"));

test("the UI's built-in templates are exactly flow-app's", () => {
  assert.deepEqual(BUILTIN_TEMPLATES, rust);
});

test("the gallery offers the templates the plan names, each a valid form", () => {
  assert.deepEqual(
    BUILTIN_TEMPLATES.map((t) => t.name),
    ["RSVP", "Contact", "Event sign-up", "Bug report", "Feedback"],
  );
  for (const t of BUILTIN_TEMPLATES) assert.equal(formFields(t.fields).length, t.fields.length, `${t.name}: every field has its own key`);
  const rsvp = BUILTIN_TEMPLATES[0];
  assert.deepEqual(
    rsvp.fields.map((f) => [f.label, f.type]),
    [["Patron name", "text"], ["Email", "email"], ["Contact number", "phone"], ["Event date", "event"], ["Guests", "number"]],
  );
});
