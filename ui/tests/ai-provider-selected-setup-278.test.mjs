// Run with node --test ui/tests/ai-provider-selected-setup-278.test.mjs
// #278: the selected AI provider's setup sits right under the selector; the others are a quieter, collapsed list.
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
const { DEFAULT_AI_SETTINGS } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { AiSectionView, orderedProviders } = await server.ssrLoadModule("/src/components/Settings.tsx");
const h = React.createElement;

const providers = [
  { provider: "openrouter", label: "OpenRouter", needsKey: true, hasKey: false },
  { provider: "anthropic", label: "Anthropic", needsKey: true, hasKey: true },
  { provider: "openai", label: "OpenAI", needsKey: true, hasKey: false },
  { provider: "ollama", label: "Ollama", needsKey: false, hasKey: true },
];
const render = (defaultProvider) =>
  renderToStaticMarkup(h(AiSectionView, { settings: { ...DEFAULT_AI_SETTINGS, defaultProvider }, providers, update() {} }));

test("orderedProviders puts the selected provider first and keeps the rest in order", () => {
  assert.deepEqual(orderedProviders("ollama").map((p) => p.kind), ["ollama", "openrouter", "anthropic", "openai"]);
  assert.deepEqual(orderedProviders("openrouter").map((p) => p.kind), ["openrouter", "anthropic", "openai", "ollama"]);
});

test("with Ollama selected, its card and setup come right after the selector, before the other providers", () => {
  const html = render("ollama");
  const selector = html.indexOf("Default provider");
  const selected = html.indexOf('data-provider="ollama"');
  const others = html.indexOf("data-other-providers");
  assert.ok(selector >= 0 && selected > selector && others > selected, "selector, then Ollama card, then Other providers");
  const card = html.slice(selected, others);
  assert.match(card, /data-selected-provider/);
  // #373: the selector marks the default; the card doesn't repeat it.
  assert.doesNotMatch(card, />Default</);
  assert.match(card, /Base URL/);
  assert.match(card, /http:\/\/localhost:11434/);
  assert.match(card, />Local</);
  assert.doesNotMatch(html.slice(0, selected), /data-provider="openrouter"/);
});

test("other providers are collapsed rows that still show name, status and their setup when opened", () => {
  const html = render("ollama");
  const rest = html.slice(html.indexOf("data-other-providers"));
  for (const kind of ["openrouter", "anthropic", "openai"]) {
    assert.match(rest, new RegExp(`<details class="provider-card is-other[^"]*" data-provider="${kind}"`));
  }
  assert.doesNotMatch(rest, /<details[^>]* open/);
  assert.doesNotMatch(rest, /data-selected-provider/);
  assert.match(rest, />Key saved</); // Anthropic's status stays visible while collapsed
  assert.match(rest, />No key</);
  assert.match(rest, /https:\/\/openrouter\.ai\/keys/); // its key field is still there inside the row
  assert.equal((html.match(/>Default</g) ?? []).length, 0);
});
