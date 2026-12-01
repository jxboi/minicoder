import { create } from "zustand";
import { api } from "../lib/ipc";
import type { JsonValue, NodeDescriptor } from "../lib/types";

interface CatalogState {
  list: NodeDescriptor[];
  byKind: Record<string, NodeDescriptor>;
  error: string | null;
  load: () => Promise<void>;
}

export const useCatalog = create<CatalogState>()((set) => ({
  list: [],
  byKind: {},
  error: null,
  load: async () => {
    try {
      const list = await api.nodeCatalog();
      set({ list, byKind: Object.fromEntries(list.map((d) => [d.kind, d])), error: null });
    } catch (e) {
      set({ error: String(e) });
    }
  },
}));

export const describe = (kind: string): NodeDescriptor | undefined => useCatalog.getState().byKind[kind];

/** Mirrors `NodeDescriptor::default_config`. */
export function defaultConfig(d: NodeDescriptor): Record<string, JsonValue> {
  const props = (d.configSchema as { properties?: Record<string, { default?: JsonValue }> }).properties ?? {};
  const out: Record<string, JsonValue> = {};
  for (const [key, prop] of Object.entries(props)) {
    if (prop.default !== undefined) out[key] = structuredClone(prop.default);
  }
  return out;
}
