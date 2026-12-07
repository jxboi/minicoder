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

/** Mirrors `flow_core::ERROR_PORT` / `ON_ERROR`. */
export const ERROR_PORT = "error";
export const ON_ERROR = "onError";

/** Whether a node of this type can have an error output (not triggers). */
export const canRouteErrors = (d: NodeDescriptor): boolean => d.category !== "trigger";

/**
 * Mirrors `NodeDescriptor::outputs_for`: the ports a node grows from its
 * config (a Switch's cases), then the fixed ones, then the error output
 * when `onError` is on. Without a config, the defaults.
 */
export function outputsOf(d: NodeDescriptor, config?: Record<string, JsonValue> | null): PortSpec[] {
  const ports = configOutputs(d, config);
  if (canRouteErrors(d) && config?.[ON_ERROR] === true) {
    return [...ports, { id: ERROR_PORT, label: "Error", type: "object", multiple: false }];
  }
  return ports;
}

function configOutputs(d: NodeDescriptor, config?: Record<string, JsonValue> | null): PortSpec[] {
  const from = d.outputsFrom;
  if (!from) return d.outputs;
  const ports = grown(from, config ?? defaultConfig(d)).filter((p) => !d.outputs.some((o) => o.id === p.id));
  return [...ports, ...d.outputs];
}

/**
 * Mirrors `NodeDescriptor::inputs_for`: the fixed inputs, then those a node
 * grows from its config (Add to mini app's fields). Without a config, the
 * defaults.
 */
export function inputsOf(d: NodeDescriptor, config?: Record<string, JsonValue> | null): PortSpec[] {
  const from = d.inputsFrom;
  if (!from) return d.inputs;
  return [...d.inputs, ...grown(from, config ?? defaultConfig(d)).filter((p) => !d.inputs.some((i) => i.id === p.id))];
}

function grown(from: NonNullable<NodeDescriptor["inputsFrom"]>, config: Record<string, JsonValue>): PortSpec[] {
  const list = config[from.field];
  const seen = new Set<string>();
  const ports: PortSpec[] = [];
  for (const v of Array.isArray(list) ? list : []) {
    if (typeof v !== "string" || !v.trim() || seen.has(v)) continue;
    seen.add(v);
    ports.push({ id: from.prefix + v, label: v, type: from.type, multiple: false });
  }
  return ports;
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
