import { create } from "zustand";
import { api } from "../lib/ipc";
import type { JsonValue, NodeDescriptor, PortSpec } from "../lib/types";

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

/**
 * Mirrors `NodeDescriptor::outputs_for`: the ports a node grows from its
 * config (a Switch's cases), then the fixed ones. Without a config, the
 * defaults.
 */
export function outputsOf(d: NodeDescriptor, config?: Record<string, JsonValue> | null): PortSpec[] {
  const from = d.outputsFrom;
  if (!from) return d.outputs;
  const list = (config ?? defaultConfig(d))[from.field];
  const seen = new Set<string>();
  const ports: PortSpec[] = [];
  for (const v of Array.isArray(list) ? list : []) {
    if (typeof v !== "string" || !v.trim() || seen.has(v)) continue;
    seen.add(v);
    const id = from.prefix + v;
    if (!d.outputs.some((p) => p.id === id)) ports.push({ id, label: v, type: from.type, multiple: false });
  }
  return [...ports, ...d.outputs];
}

/** Mirrors `NodeDescriptor::default_config`. */
export function defaultConfig(d: NodeDescriptor): Record<string, JsonValue> {
  const props = (d.configSchema as { properties?: Record<string, { default?: JsonValue }> }).properties ?? {};
  const out: Record<string, JsonValue> = {};
  for (const [key, prop] of Object.entries(props)) {
    if (prop.default !== undefined) out[key] = structuredClone(prop.default);
  }
  return out;
}
