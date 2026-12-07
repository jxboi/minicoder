import type { Workflow } from "./types";

function canonical(_key: string, value: unknown) {
  if (value && typeof value === "object" && !Array.isArray(value)) {
    const object = value as Record<string, unknown>;
    return Object.fromEntries(Object.keys(object).sort().map((name) => [name, object[name]]));
  }
  return value;
}

/** The runnable graph, excluding canvas layout, labels and edge IDs. */
export function executableDraft({ nodes, edges }: Pick<Workflow, "nodes" | "edges">): string {
  return JSON.stringify({
    nodes: nodes.map(({ id, kind, config, pinned }) => ({ id, kind, config, pinned })),
    edges: edges.map(({ source, sourcePort, target, targetPort }) => ({ source, sourcePort, target, targetPort })),
  }, canonical);
}
