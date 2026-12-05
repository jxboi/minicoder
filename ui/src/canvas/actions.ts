// Higher-level editor actions shared by keyboard shortcuts and ⌘K.
import type { ReactFlowInstance, XYPosition } from "@xyflow/react";
import { describe, outputsOf, useCatalog } from "../store/catalog";
import { useEditor } from "../store/editor";
import { emptyDiff, useGraph, type FlowEdge, type FlowNode } from "../store/graph";
import { useWorkflows } from "../store/workflows";
import { addNode, centeredAt, compatiblePort, makeNode } from "./commands";
import { GRID, NODE_WIDTH, portCenterY } from "./layout";

type RF = ReactFlowInstance<FlowNode, FlowEdge>;

const canvasEl = () => document.querySelector<HTMLElement>(".react-flow");

export function viewportCenter(rf: Pick<RF, "screenToFlowPosition">): XYPosition | null {
  const r = canvasEl()?.getBoundingClientRect();
  return r ? rf.screenToFlowPosition({ x: r.left + r.width / 2, y: r.top + r.height / 2 }) : null;
}

/** Open the quick-add menu at a flow position. */
function openQuickAdd(rf: RF, at: XYPosition, from?: { nodeId: string; portId: string }) {
  const r = canvasEl()?.getBoundingClientRect();
  if (!r) return;
  const s = rf.flowToScreenPosition(at);
  useEditor.getState().setQuickAdd({
    anchor: { x: s.x - r.left, y: s.y - r.top },
    at,
    from: from && { ...from, side: "source" },
  });
}

/**
 * `/`: with one node selected, add after it (wired to its first output);
 * otherwise add at the pointer, or the middle of the view.
 */
export function quickAdd(rf: RF, pointer: XYPosition | null) {
  const selected = useGraph.getState().nodes.filter((n) => n.selected);
  if (selected.length === 1) {
    const n = selected[0];
    const d = describe(n.data.kind);
    const first = d && outputsOf(d, n.data.config)[0];
    if (first) {
      const at = {
        x: n.position.x + (n.measured?.width ?? NODE_WIDTH) + 4 * GRID,
        y: n.position.y + portCenterY(0),
      };
      openQuickAdd(rf, at, { nodeId: n.id, portId: first.id });
      return;
    }
  }
  const at = pointer ?? viewportCenter(rf);
  if (at) openQuickAdd(rf, at);
}

export function addAtCenter(rf: RF, kind: string) {
  const c = viewportCenter(rf);
  if (!c) return;
  const p = centeredAt(kind, c);
  const pos = { x: Math.round(p.x / GRID) * GRID, y: Math.round(p.y / GRID) * GRID };
  // Repeated adds cascade instead of stacking exactly on top of each other.
  const taken = (q: XYPosition) =>
    useGraph.getState().nodes.some((n) => Math.abs(n.position.x - q.x) < GRID && Math.abs(n.position.y - q.y) < GRID);
  for (let i = 0; i < 50 && taken(pos); i++) {
    pos.x += 2 * GRID;
    pos.y += 2 * GRID;
  }
  addNode(kind, pos);
}

/**
 * Perf check: a new workflow with `count` nodes on a grid, each row a chain
 * of compatible nodes.
 */
export async function generateStressTest(rf: RF, count = 500) {
  const kinds = useCatalog.getState().list.filter((d) => d.inputs.length && d.outputs.length);
  const id = await useWorkflows.getState().create(`Stress test · ${count} nodes`);
  if (!id || !kinds.length) return;
  const cols = 25;
  const diff = emptyDiff();
  let prev: FlowNode | null = null;
  for (let i = 0; i < count; i++) {
    const col = i % cols;
    const kind = kinds[(i * 7 + Math.floor(i / cols) * 5) % kinds.length];
    const node = makeNode(kind.kind, { x: col * 320, y: Math.floor(i / cols) * 200 })!;
    diff.nodes[node.id] = [null, node];
    if (prev && col > 0) {
      const out = outputsOf(describe(prev.data.kind)!, prev.data.config)[0];
      const inp = compatiblePort(kind, "target", out.type);
      if (inp) {
        const e: FlowEdge = {
          id: `e_${i}`,
          source: prev.id,
          sourceHandle: out.id,
          target: node.id,
          targetHandle: inp.id,
        };
        diff.edges[e.id] = [null, e];
      }
    }
    prev = node;
  }
  useGraph.getState().exec(`Generate ${count} nodes`, diff);
  requestAnimationFrame(() => rf.fitView({ padding: 0.05 }));
}
