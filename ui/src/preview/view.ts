// What the Preview page shows: the live (or last) run on the current graph,
// or a past run opened from the history on the graph it ran. Components
// subscribe per node / per edge, so a run event re-renders only what
// changed.
import { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import type { JsonValue, WireEdge, WireNode } from "../lib/types";
import { useGraph } from "../store/graph";
import { usePreview } from "../store/preview";
import { useRun, type EdgeRun, type NodeRun } from "../store/run";

export function approvalDecision(kind: string, run?: NodeRun): string | undefined {
  if (kind !== "logic.approve" || run?.status !== "done") return;
  const port = Object.keys(run.outputs ?? {}).find((key) => key.startsWith("choice:"));
  return port?.slice("choice:".length);
}

export function useNodeRun(id: string): NodeRun | undefined {
  const opened = usePreview((s) => s.opened);
  const live = useRun((s) => (opened ? undefined : s.nodes[id]));
  return opened ? opened.nodes[id] : live;
}

export function useEdgeRun(id: string): EdgeRun | undefined {
  const opened = usePreview((s) => s.opened);
  const live = useRun((s) => (opened ? undefined : s.edges[id]));
  return opened ? opened.edges[id] : live;
}

export interface ViewGraph {
  nodes: WireNode[];
  edges: WireEdge[];
}

/** The graph being shown. Stable while only run state changes. */
export function useViewGraph(): ViewGraph {
  const opened = usePreview((s) => s.opened);
  const nodes = useGraph((s) => s.nodes);
  const edges = useGraph((s) => s.edges);
  return useMemo(() => {
    if (opened) return { nodes: opened.record.workflow.nodes, edges: opened.record.workflow.edges };
    return {
      nodes: nodes.map((n) => ({
        id: n.id,
        kind: n.data.kind,
        label: n.data.label,
        position: n.position,
        config: n.data.config as JsonValue,
        pinned: n.data.pinned,
      })),
      edges: edges.map((e) => ({
        id: e.id,
        source: e.source,
        sourcePort: e.sourceHandle ?? "out",
        target: e.target,
        targetPort: e.targetHandle ?? "in",
      })),
    };
  }, [opened, nodes, edges]);
}

/** The shown run as a whole: status, timing and input. */
export function useViewSummary() {
  const opened = usePreview((s) => s.opened);
  const live = useRun(
    useShallow((s) => ({
      status: s.status,
      durationMs: s.durationMs,
      error: s.error,
      input: s.input,
      replayed: s.replayed,
      fromNode: s.fromNode,
      runId: s.runId,
    })),
  );
  if (opened) {
    const r = opened.record;
    return {
      status: r.status,
      durationMs: r.durationMs,
      error: r.error ?? null,
      input: r.input,
      replayed: false,
      fromNode: r.fromNode ?? null,
      runId: r.id,
      startedAt: r.startedAt,
    };
  }
  return { ...live, startedAt: null as number | null };
}

/** Node states of the shown run, all at once (for summaries; re-renders on
 * every run update, so keep its users small). */
export function useAllNodeRuns(): Record<string, NodeRun> {
  const opened = usePreview((s) => s.opened);
  const live = useRun((s) => (opened ? null : s.nodes));
  return opened ? opened.nodes : (live ?? {});
}

export function nodeName(n: WireNode | undefined, fallback: string): string {
  return n?.label?.trim() || fallback;
}
