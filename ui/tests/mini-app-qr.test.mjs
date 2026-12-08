// Run with node --test ui/tests/mini-app-qr.test.mjs
// A published mini app's QR code (docs/MINI-APPS-PLAN.md, Phase 5): made in
// the page with no network call, at error-correction level M, and it reads
// back as the link, prefill included and the access code never.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import jsQR from "jsqr";
import { uiServer } from "./support/vite.mjs";

const server = await uiServer();
after(() => server.close());
const { PNG_SIZE, linkWith, qrMatrix, qrPixels } = await server.ssrLoadModule("/src/lib/qr.ts");

function decode(text) {
  const m = qrMatrix(text);
  const pixels = qrPixels(m, PNG_SIZE);
  return jsQR(pixels, PNG_SIZE, PNG_SIZE)?.data ?? null;
}

/** The error-correction level written in the code's format bits. */
function eccLevel(m) {
  const q = 4; // quiet zone
  const at = (r, c) => (m.dark[q + r][q + c] ? 1 : 0);
  // Format bits 14..0 next to the top-left finder.
  const cells = [[8, 0], [8, 1], [8, 2], [8, 3], [8, 4], [8, 5], [8, 7], [8, 8], [7, 8], [5, 8], [4, 8], [3, 8], [2, 8], [1, 8], [0, 8]];
  const read = cells.reduce((n, [r, c]) => (n << 1) | at(r, c), 0);
  const bch = (data) => {
    let v = data << 10;
    for (let i = 14; i >= 10; i--) if (v & (1 << i)) v ^= 0x537 << (i - 10);
    return ((data << 10) | v) ^ 0x5412;
  };
  for (const [name, bits] of [["L", 1], ["M", 0], ["Q", 3], ["H", 2]])
    for (let mask = 0; mask < 8; mask++) if (bch((bits << 3) | mask) === read) return name;
  return null;
}

test("the code reads back as the link, at 1024 px", () => {
  const link = "https://gala.example.com/apps/gala-rsvp";
  assert.equal(decode(link), link);
  assert.equal(PNG_SIZE, 1024);
});

test("QR codes preserve the ID for each preselected event", () => {
  const base = "http://192.168.1.20:8788/apps/gala-rsvp";
  const ids = ["9fd1b3af-bd37-404e-82f7-f195709db88b", "9762ab6b-94d6-4d85-a126-4c25793189a7"];
  const links = ids.map((event) => linkWith(base, { event }));
  assert.notEqual(links[0], links[1]);
  assert.deepEqual(links.map(decode), ids.map((event) => `${base}?event=${event}`));
});

test("the link never carries the access code", () => {
  const link = linkWith("https://gala.example.com/apps/gala-rsvp", { _mc_code: "secret", event: "gala-night" });
  assert.ok(!link.includes("_mc_code"), link);
  assert.ok(!link.includes("secret"), link);
});

test("codes use error-correction level M", () => {
  for (const link of ["https://gala.example.com/apps/gala-rsvp", "http://10.0.0.5:8788/apps/a?event=x"])
    assert.equal(eccLevel(qrMatrix(link)), "M");
});
