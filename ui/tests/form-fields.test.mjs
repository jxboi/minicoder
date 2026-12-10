import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { uiServer } from "./support/vite.mjs";

const server = await uiServer();

const { checkAnswer, formFields, initialValue } = await server.ssrLoadModule("/src/lib/form-fields.ts");

// The same cases `flow-nodes` checks in `form.rs`, so the served page and
// Preview agree on every rule.
const { cases } = JSON.parse(readFileSync(new URL("../../crates/flow-nodes/tests/fixtures/form-cases.json", import.meta.url), "utf8"));

for (const c of cases) {
  test(`${c.field.type} ${JSON.stringify(c.given)} → ${JSON.stringify(c.ok ?? c.error)}`, () => {
    const [field] = formFields([c.field]);
    const given = c.given === null ? (field.type === "checkbox" ? false : "") : c.given;
    const got = checkAnswer(field, initialValue(field, given));
    assert.deepEqual(got, "ok" in c ? { ok: c.ok } : { error: c.error });
  });
}

test("reserved keys and hidden fields' required flag are dropped", () => {
  const f = formFields([{ name: "_mc_code" }, { name: "src", type: "hidden", required: true }]);
  assert.deepEqual(f.map((x) => [x.name, x.required]), [["src", false]]);
});

// Ask with mini app (MINI-APPS-PLAN Phase 4) asks a Guest picks Event field
// as a choice of event ids, each shown by its label, as the page shows it.
test("a choice keeps the labels its options are shown by", () => {
  const [event] = formFields([
    { label: "Event", name: "event", type: "select", options: ["ev-1", "ev-2"], optionLabels: ["Gala Night · Tue 12 Jan", "Workshop"] },
  ]);
  assert.deepEqual(event.options, ["ev-1", "ev-2"]);
  assert.deepEqual(event.optionLabels, ["Gala Night · Tue 12 Jan", "Workshop"]);
  assert.deepEqual(checkAnswer(event, "ev-2"), { ok: "ev-2" });
  const [plain] = formFields([{ name: "room", type: "select", options: "A\nB", optionLabels: ["only one"] }]);
  assert.equal(plain.optionLabels, undefined, "labels that don't match the options are ignored");
});
