// Run with node --test ui/tests/share-audience-396.test.mjs
// Share starts with who should open the link (#396): the audience picks the
// address, its steps follow (Publish first), and a this-computer-only link
// is never shown unless the user chose "Just me".
import assert from "node:assert/strict";
import { test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};

const server = await uiServer();
const {
  ShareAddressRadioGroupView,
  ShareReachabilityView,
  audienceSteps,
  initialAudience,
  publishedToast,
  savedAudience,
} = await server.ssrLoadModule("/src/components/MiniAppShare.tsx");

const h = React.createElement;
const none = { publicUrl: null, networkUrl: null, localNetwork: false };

test("nothing is picked for a new app with no address set up, so no local-only link shows by default", () => {
  assert.equal(initialAudience(null, none), null);
  assert.equal(initialAudience(null, { ...none, networkUrl: "http://192.168.1.4:8788/apps/x" }), null, "LAN sharing still off");
});

test("an address already set up, or a saved choice, picks the audience", () => {
  assert.equal(initialAudience(null, { ...none, publicUrl: "https://forms.example.test/apps/x" }), "public");
  assert.equal(initialAudience(null, { ...none, localNetwork: true, networkUrl: "http://192.168.1.4:8788/apps/x" }), "network");
  assert.equal(initialAudience("local", { ...none, publicUrl: "https://forms.example.test/apps/x" }), "local", "the user's choice wins");
});

test("the choice is remembered per app and bad stored values are ignored", () => {
  storage.set("minicoder.share.audience", JSON.stringify({ a: "network", b: "everyone" }));
  assert.equal(savedAudience("a"), "network");
  assert.equal(savedAudience("b"), null);
  assert.equal(savedAudience("c"), null);
  storage.set("minicoder.share.audience", "{not json");
  assert.equal(savedAudience("a"), null);
});

test("Wi-Fi needs publishing and local-network sharing; publishing alone leaves a step", () => {
  const share = { published: true, localNetwork: false, networkUrl: "http://192.168.1.4:8788/apps/x", publicUrl: null };
  const steps = audienceSteps(share, "network");
  assert.equal(steps.published, true);
  assert.deepEqual(steps.setup, { done: false, title: "Let people on your Wi-Fi open it" });
  assert.equal(steps.left, 1);
  assert.equal(audienceSteps({ ...share, localNetwork: true }, "network").left, 0);
  assert.equal(audienceSteps({ ...share, localNetwork: true, networkUrl: null }, "network").setup.done, false, "no network, no address");
  assert.equal(audienceSteps({ ...share, published: false }, "network").left, 2);
});

test("elsewhere needs your own address; just me only needs publishing", () => {
  const share = { published: false, localNetwork: false, networkUrl: null, publicUrl: null };
  assert.equal(audienceSteps(share, "public").setup.title, "Give it an address people elsewhere can reach");
  assert.equal(audienceSteps(share, "public").left, 2);
  assert.equal(audienceSteps({ ...share, publicUrl: "https://forms.example.test/apps/x" }, "public").left, 1);
  assert.equal(audienceSteps(share, "local").setup, null);
  assert.equal(audienceSteps({ ...share, published: true }, "local").left, 0);
});

test("the Publish toast says what is left for the audience", () => {
  assert.equal(publishedToast("Pottery night", "network", false), "Pottery night is published. One step left before people on your Wi-Fi can open it.");
  assert.equal(publishedToast("Pottery night", "public", false), "Pottery night is published. One step left before people elsewhere can open it.");
  assert.equal(publishedToast("Pottery night", "network", true), "Pottery night is published");
  assert.equal(publishedToast("Pottery night", null, true), "Pottery night is published");
});

test("the audience picker starts with nothing checked and the first choice focusable", () => {
  const html = renderToStaticMarkup(h(ShareAddressRadioGroupView, { address: null, onSelect() {} }));
  assert.ok(html.includes('aria-label="Who should open the link?"'));
  assert.equal((html.match(/aria-checked="true"/g) ?? []).length, 0);
  assert.match(html, /role="radio"[^>]*aria-checked="false"[^>]*tabindex="0"[^>]*data-audience="local"/);
  assert.ok(html.includes("Opens on this computer only"));
  assert.ok(html.includes("Phones and laptops on this network"));
  assert.ok(html.includes("Anyone, through your own address"));
});

test("a published page isn't called ready for Wi-Fi until that step is done", () => {
  const pending = renderToStaticMarkup(h(ShareReachabilityView, { state: "ready", onOpenSettings() {}, audience: "network", setupDone: false }));
  assert.ok(pending.includes("open to people on your Wi-Fi until the next step is done."));
  assert.ok(!pending.includes("Ready"));
  const ready = renderToStaticMarkup(h(ShareReachabilityView, { state: "ready", onOpenSettings() {}, audience: "network", setupDone: true }));
  assert.ok(ready.includes("Ready: people on your Wi-Fi can open it."));
  const me = renderToStaticMarkup(h(ShareReachabilityView, { state: "ready", onOpenSettings() {}, audience: "local" }));
  assert.ok(me.includes("Ready to open on this computer"));
});
