import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, test } from "node:test";
import { createServer } from "vite";

const server = await createServer({
  root: "ui",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());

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
