// The browser simulator's mini app templates (docs/MINI-APPS-PLAN.md,
// Phase 2): the built-in list from `mini-app-templates.ts`, and the
// user's own under `minicoder.dev.miniAppTemplates`, as `flow-app`'s
// `mini_app_template_*` commands keep them.
import { BUILTIN_TEMPLATES, templateSettings } from "./mini-app-templates";
import type { JsonValue, MiniAppSettings, MiniAppTemplate, TemplateList } from "./types";

export const TEMPLATES_KEY = "minicoder.dev.miniAppTemplates";

function load(): MiniAppTemplate[] {
  try {
    const list = JSON.parse(localStorage.getItem(TEMPLATES_KEY) ?? "null");
    if (Array.isArray(list)) return list;
  } catch {
    // A broken entry starts over.
  }
  return [];
}
const store = (list: MiniAppTemplate[]) => localStorage.setItem(TEMPLATES_KEY, JSON.stringify(list));

const cleanName = (name: string) => {
  const n = name.trim();
  if (!n) throw "Give the template a name";
  return n;
};

const byName = (a: MiniAppTemplate, b: MiniAppTemplate) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || a.createdAt - b.createdAt;

export async function list(): Promise<TemplateList> {
  return {
    builtin: BUILTIN_TEMPLATES.map((t) => ({ ...t, settings: templateSettings(t.settings) })),
    yours: load().sort(byName),
  };
}

export async function save(name: string, fields: JsonValue, settings: MiniAppSettings): Promise<MiniAppTemplate> {
  if (!Array.isArray(fields)) throw "A template's fields are a list";
  const now = Date.now();
  const t: MiniAppTemplate = {
    id: crypto.randomUUID(),
    name: cleanName(name),
    fields,
    // The events are the app's own; making an app from it asks again.
    settings: { ...settings, event: { ...settings.event, eventId: null, eventIds: [] } },
    createdAt: now,
    updatedAt: now,
  };
  store([...load(), t]);
  return t;
}

export async function rename(id: string, name: string): Promise<MiniAppTemplate> {
  const all = load();
  const t = all.find((x) => x.id === id);
  if (!t) throw `mini app template \`${id}\` not found`;
  Object.assign(t, { name: cleanName(name), updatedAt: Date.now() });
  store(all);
  return t;
}

export async function remove(id: string): Promise<void> {
  const all = load();
  if (!all.some((x) => x.id === id)) throw `mini app template \`${id}\` not found`;
  store(all.filter((x) => x.id !== id));
}
