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

const { modalOpen } = await server.ssrLoadModule("/src/lib/modal.ts");

/** A document whose querySelector matches only `present` selectors. */
const doc = (present, { modalPseudo = true } = {}) => ({
  querySelector(selector) {
    if (selector === "dialog:modal" && !modalPseudo) throw new SyntaxError("unsupported");
    return present.includes(selector) ? {} : null;
  },
});

test("the template gallery (aria-modal) blocks global shortcuts", () => {
  assert.equal(modalOpen(doc(['[aria-modal="true"]'])), true);
});

test("Settings opened with showModal() blocks global shortcuts", () => {
  assert.equal(modalOpen(doc(["dialog:modal"])), true);
  assert.equal(modalOpen(doc(["dialog[open]"], { modalPseudo: false })), true);
});

test("with no modal open, shortcuts work again", () => {
  assert.equal(modalOpen(doc([])), false);
  assert.equal(modalOpen(doc([], { modalPseudo: false })), false);
});
