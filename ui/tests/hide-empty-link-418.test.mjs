// #418: Share shows its Link section only when there's something to use
// there: a link (live or the inactive preview) or an unavailable preselected
// event to fix. While setup is pending, step 2 alone says what's missing.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const src = readFileSync(new URL("../src/components/MiniAppShare.tsx", import.meta.url), "utf8");

test("#418 the Link section needs a link or an event to fix", () => {
  assert.match(src, /\{address && \(full \|\| selectionUnavailable\) && \(\s*<section className="flex flex-col gap-3" data-share-link-section>/);
});

test("#418 the 'link appears once step 2 is done' placeholder is gone", () => {
  assert.doesNotMatch(src, /data-share-link-pending/);
  assert.doesNotMatch(src, /The link appears here once step 2 is done/);
});

test("#418 real links, the inactive preview and the event picker stay inside the section", () => {
  const section = src.slice(src.indexOf("data-share-link-section"), src.indexOf("function TestShareLink"));
  assert.match(section, /Preselect event/);
  assert.match(section, /<InactiveLinkView link=\{full\} \/>/);
  assert.match(section, /<CopyLink link=\{full\} \/>/);
  assert.match(section, /<ExternalLink size=\{12\} \/> Open/);
});

test("#418 step 2 keeps its setup message and Settings button", () => {
  assert.match(src, /label: "Open Local network setting"/);
});
