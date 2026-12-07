import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createServer } from "vite";

const server = await createServer({
  root: "ui",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());

const { csvCell, cellText, recordsCsv } = await server.ssrLoadModule("/src/lib/csv.ts");

/** Splits CSV the way a spreadsheet app reads it: quoted cells may hold
 * commas, doubled quotes and line breaks. */
function parse(text) {
  const rows = [];
  let row = [];
  let cell = "";
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') (cell += '"'), i++;
      else if (c === '"') quoted = false;
      else cell += c;
    } else if (c === '"') quoted = true;
    else if (c === ",") row.push(cell), (cell = "");
    else if (c === "\r" && text[i + 1] === "\n") row.push(cell), rows.push(row), (row = []), (cell = ""), i++;
    else cell += c;
  }
  return rows;
}

test("cells are quoted only when they need it", () => {
  assert.equal(csvCell("Ada"), "Ada");
  assert.equal(csvCell("Lee, Ada"), '"Lee, Ada"');
  assert.equal(csvCell('say "hi"'), '"say ""hi"""');
  assert.equal(csvCell("line one\nline two"), '"line one\nline two"');
  assert.equal(csvCell("=SUM(A1)"), "'=SUM(A1)");
  assert.equal(csvCell("+65 6123 4567"), "+65 6123 4567");
  assert.equal(csvCell("-cmd"), "'-cmd");
  assert.equal(cellText(["Mon", "Tue"]), "Mon, Tue");
  assert.equal(cellText(true), "Yes");
  assert.equal(cellText(null), "");
});

test("a comma, quotes and a line break inside one answer survive a round trip", () => {
  const fields = [
    { label: "Name", name: "name" },
    { label: "Email", name: "email", type: "email" },
    { label: "Contact number", name: "phone" },
  ];
  const at = Date.UTC(2026, 11, 7, 9, 5, 0);
  const records = [
    { confirmation: "GALA-7K3QX", values: { name: 'Cy, "the" Organiser', email: "cy@example.com", phone: "line one\nline two" }, source: "page", createdAt: at },
    // A record from before the Contact number field existed.
    { confirmation: "GALA-2MPRW", values: { name: "Ada", email: "ada@example.com" }, source: "page", createdAt: at },
  ];
  const csv = recordsCsv(fields, records);
  assert.ok(csv.endsWith("\r\n"));
  assert.deepEqual(parse(csv), [
    ["Confirmation", "Name", "Email", "Contact number", "Source", "Received (UTC)"],
    ["GALA-7K3QX", 'Cy, "the" Organiser', "cy@example.com", "line one\nline two", "page", "2026-12-07 09:05:00"],
    ["GALA-2MPRW", "Ada", "ada@example.com", "", "page", "2026-12-07 09:05:00"],
  ]);
});
