// Layered left-to-right layout for graphs the copilot creates, and spots for
// nodes it adds to an existing graph. Small graphs only need something
// tidy and instant, so this is a few passes of a Sugiyama-style layout
// rather than a layout engine.
import type { XYPosition } from "@xyflow/react";
import { describe } from "../store/catalog";
import type { FlowNode } from "../store/graph";
import { GRID, NODE_WIDTH, nodeHeight } from "./layout";
import { rowsOf } from "./commands";

const COL_GAP = 96;
const ROW_GAP = 44;
/** The config summary line under the ports. */
const SUMMARY_H = 28;

interface LNode {
  id: string;
  kind: string;
}
interface LEdge {
  source: string;
  target: string;
  sourcePort: string;
}

const snap = (v: number) => Math.round(v / GRID) * GRID;
export const estimatedHeight = (kind: string) => nodeHeight(rowsOf(kind)) + SUMMARY_H;

/** Ranks by longest path from the sources; nodes on a cycle go last. */
function ranks(nodes: LNode[], edges: LEdge[]): Map<string, number> {
  const indeg = new Map(nodes.map((n) => [n.id, 0]));
  const out = new Map<string, string[]>();
  for (const e of edges) {
    if (!indeg.has(e.source) || !indeg.has(e.target)) continue;
    indeg.set(e.target, indeg.get(e.target)! + 1);
    out.set(e.source, [...(out.get(e.source) ?? []), e.target]);
  }
  const rank = new Map<string, number>();
  const queue = nodes.filter((n) => indeg.get(n.id) === 0).map((n) => n.id);
  for (const id of queue) rank.set(id, 0);
  while (queue.length) {
    const id = queue.shift()!;
    for (const next of out.get(id) ?? []) {
      rank.set(next, Math.max(rank.get(next) ?? 0, rank.get(id)! + 1));
      const d = indeg.get(next)! - 1;
      indeg.set(next, d);
      if (d === 0) queue.push(next);
    }
  }
  const last = Math.max(0, ...rank.values()) + 1;
  for (const n of nodes) if (!rank.has(n.id)) rank.set(n.id, last);
  return rank;
}

/** Index of a port among its node's outputs, so `true` sits above `false`. */
function portIndex(kind: string, port: string) {
  const i = describe(kind)?.outputs.findIndex((p) => p.id === port) ?? 0;
  return Math.max(0, i);
}

/**
 * Positions for a whole graph, columns by rank, each node level with the
 * nodes that feed it where there's room.
 */
export function layoutGraph(nodes: LNode[], edges: LEdge[], origin: XYPosition = { x: 0, y: 0 }): Record<string, XYPosition> {
  const rank = ranks(nodes, edges);
  const kindOf = new Map(nodes.map((n) => [n.id, n.kind]));
  const columns: LNode[][] = [];
  for (const n of nodes) (columns[rank.get(n.id)!] ??= []).push(n);
  const center = new Map<string, number>();
  const pos: Record<string, XYPosition> = {};

  columns.forEach((col, r) => {
    if (!col) return;
    const want = col.map((n, i) => {
      const parents = edges.filter((e) => e.target === n.id && center.has(e.source));
      if (!parents.length) return { n, y: i * 120, order: i };
      // Branches fan out: offset by the source port's row.
      const ys = parents.map((e) => center.get(e.source)! + (portIndex(kindOf.get(e.source)!, e.sourcePort) - 0.5) * 24);
      return { n, y: ys.reduce((a, b) => a + b, 0) / ys.length - estimatedHeight(n.kind) / 2, order: i };
    });
    want.sort((a, b) => a.y - b.y || a.order - b.order);
    // Sweep down so nothing overlaps, then shift the column back so it's
    // centered on where its nodes wanted to be.
    let bottom = -Infinity;
    const placed = want.map(({ n, y }) => {
      const top = Math.max(y, bottom + ROW_GAP);
      bottom = top + estimatedHeight(n.kind);
      return { n, y: top, wanted: y };
    });
    const shift = placed.reduce((a, p) => a + (p.wanted - p.y), 0) / placed.length;
    for (const p of placed) {
      const y = p.y + shift;
      pos[p.n.id] = { x: snap(origin.x + r * (NODE_WIDTH + COL_GAP)), y: snap(origin.y + y) };
      center.set(p.n.id, origin.y + y + estimatedHeight(p.n.kind) / 2);
    }
  });
  // Recenter vertically on the origin.
  const ys = Object.values(pos).map((p) => p.y);
  const mid = (Math.min(...ys) + Math.max(...ys)) / 2 - origin.y;
  for (const p of Object.values(pos)) p.y = snap(p.y - mid);
  return pos;
}

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}
const overlaps = (a: Box, b: Box) =>
  a.x < b.x + b.w + 24 && a.x + a.w + 24 > b.x && a.y < b.y + b.h + 16 && a.y + a.h + 16 > b.y;

export interface Placement {
  /** Where each added node goes. */
  positions: Record<string, XYPosition>;
  /** Existing nodes moved right to make room for an insertion. */
  moved: Record<string, XYPosition>;
}

/**
 * Spots for nodes added to an existing graph: right of what feeds them
 * (or left of what they feed), moved down until they don't overlap. A node
 * inserted between two existing ones pushes everything downstream right,
 * so the chain stays a straight line.
 */
export function placeNew(existing: FlowNode[], added: LNode[], edges: LEdge[]): Placement {
  const boxes = new Map<string, Box>(
    existing.map((n) => [
      n.id,
      { x: n.position.x, y: n.position.y, w: n.measured?.width ?? NODE_WIDTH, h: n.measured?.height ?? estimatedHeight(n.data.kind) },
    ]),
  );
  const order = ranks(added, edges);
  const queue = [...added].sort((a, b) => order.get(a.id)! - order.get(b.id)!);
  const pos: Record<string, XYPosition> = {};
  const moved: Record<string, XYPosition> = {};
  const existingIds = new Set(existing.map((n) => n.id));
  const all = () => [...boxes.values()];
  const downstream = (from: string) => {
    const seen = new Set([from]);
    const stack = [from];
    while (stack.length) {
      const id = stack.pop()!;
      for (const e of edges) if (e.source === id && !seen.has(e.target)) (seen.add(e.target), stack.push(e.target));
    }
    return seen;
  };
  for (const n of queue) {
    const h = estimatedHeight(n.kind);
    const preds = edges.filter((e) => e.target === n.id && boxes.has(e.source)).map((e) => boxes.get(e.source)!);
    const succs = edges.filter((e) => e.source === n.id && boxes.has(e.target)).map((e) => boxes.get(e.target)!);
    let x: number;
    let y: number;
    if (preds.length) {
      x = Math.max(...preds.map((b) => b.x + b.w)) + COL_GAP;
      y = preds.reduce((a, b) => a + b.y + b.h / 2, 0) / preds.length - h / 2;
      // Make room: whatever this node feeds must sit to its right.
      for (const e of edges.filter((e) => e.source === n.id && boxes.has(e.target))) {
        const succ = boxes.get(e.target)!;
        const dx = snap(x + NODE_WIDTH + COL_GAP - succ.x);
        if (dx <= 0) continue;
        for (const id of downstream(e.target)) {
          const b = boxes.get(id);
          if (!b || id === n.id) continue;
          b.x += dx;
          if (existingIds.has(id)) moved[id] = { x: b.x, y: b.y };
          else if (pos[id]) pos[id] = { x: b.x, y: b.y };
        }
      }
    } else if (succs.length) {
      x = Math.min(...succs.map((b) => b.x)) - COL_GAP - NODE_WIDTH;
      y = succs.reduce((a, b) => a + b.y + b.h / 2, 0) / succs.length - h / 2;
    } else {
      const boxesNow = all();
      x = boxesNow.length ? Math.min(...boxesNow.map((b) => b.x)) : 0;
      y = boxesNow.length ? Math.max(...boxesNow.map((b) => b.y + b.h)) + 80 : 0;
    }
    const box = { x: snap(x), y: snap(y), w: NODE_WIDTH, h };
    // Try just below, then just above, alternating outwards.
    for (let i = 1; i < 60 && all().some((b) => overlaps(box, b)); i++) {
      const step = Math.ceil(i / 2) * (h / 2 + ROW_GAP / 2);
      box.y = snap(y + (i % 2 ? step : -step));
    }
    boxes.set(n.id, box);
    pos[n.id] = { x: box.x, y: box.y };
  }
  return { positions: pos, moved };
}
