// Auto-layout: lays the workflow out as layered columns, animates every
// node (and frame) to its new place, and records it as one undo step.
import type { ReactFlowInstance, XYPosition } from "@xyflow/react";
import { emptyDiff, useGraph, type FlowEdge, type FlowNode, type FrameNode } from "../store/graph";
import { layered } from "./autolayout";
import { boxAround, nodeBox, nodesInFrame, type Box } from "./frames";

const DURATION = 320;
const easeOut = (t: number) => 1 - (1 - t) ** 3;
let running: (() => void) | null = null;

export interface Arrangement {
  nodes: Record<string, XYPosition>;
  frames: Record<string, Box>;
}

const GAP = 32;
const overlaps = (a: Box, b: Box) =>
  a.x < b.x + b.w + GAP && a.x + a.w + GAP > b.x && a.y < b.y + b.h + GAP && a.y + a.h + GAP > b.y;

/** Where everything goes; the layout keeps the graph's top-left corner.
 * A frame's nodes are laid out as a cluster, the frame wraps them, and
 * frames (and loose nodes) that would overlap are pushed apart. */
export function arrangement(nodes: FlowNode[], edges: FlowEdge[], frames: FrameNode[]): Arrangement {
  const sized = nodes.map((n) => ({ ...nodeBox(n), id: n.id, kind: n.data.kind }));
  const size = new Map(sized.map((s) => [s.id, s]));
  // Each node belongs to at most one frame (the smallest that holds it).
  const groups: Record<string, string> = {};
  const byArea = [...frames].sort((a, b) => a.width * a.height - b.width * b.height);
  for (const f of byArea) for (const n of nodesInFrame(f, nodes)) groups[n.id] ??= f.id;
  const pos = layered(
    sized,
    edges.map((e) => ({ source: e.source, target: e.target, sourcePort: e.sourceHandle ?? undefined })),
    groups,
  );

  // Blocks: each frame with its nodes, and each loose node.
  type Block = { ids: string[]; frame?: string; box: Box };
  const blocks: Block[] = [];
  for (const f of frames) {
    const ids = Object.keys(groups).filter((id) => groups[id] === f.id);
    if (ids.length) blocks.push({ ids, frame: f.id, box: boxAround(ids.map((id) => ({ ...size.get(id)!, ...pos[id] }))) });
  }
  for (const s of sized) if (!groups[s.id]) blocks.push({ ids: [s.id], box: { ...s, ...pos[s.id] } });
  blocks.sort((a, b) => a.box.y - b.box.y || a.box.x - b.box.x);
  const placed: Block[] = [];
  for (const b of blocks) {
    for (let moved = true; moved; ) {
      moved = false;
      for (const p of placed) {
        if (!overlaps(b.box, p.box)) continue;
        const dy = p.box.y + p.box.h + GAP - b.box.y;
        b.box = { ...b.box, y: b.box.y + dy };
        for (const id of b.ids) pos[id] = { ...pos[id], y: pos[id].y + dy };
        moved = true;
      }
    }
    placed.push(b);
  }

  const all = placed.map((b) => b.box);
  const dx = Math.min(...nodes.map((n) => n.position.x)) - Math.min(...all.map((b) => b.x));
  const dy = Math.min(...nodes.map((n) => n.position.y)) - Math.min(...all.map((b) => b.y));
  const out: Record<string, Box> = {};
  for (const b of placed) if (b.frame) out[b.frame] = { ...b.box, x: b.box.x + dx, y: b.box.y + dy };
  for (const p of Object.values(pos)) {
    p.x += dx;
    p.y += dy;
  }
  return { nodes: pos, frames: out };
}

/** Lays out the whole workflow, animated, as one undo step. */
export function autoLayout(rf?: Pick<ReactFlowInstance, "fitBounds">) {
  running?.();
  const { nodes, edges, frames } = useGraph.getState();
  if (nodes.length < 2) return;
  const target = arrangement(nodes, edges, frames);
  const startNodes = new Map(nodes.map((n) => [n.id, { ...n.position }]));
  const startFrames = new Map(frames.map((f) => [f.id, { x: f.position.x, y: f.position.y, w: f.width, h: f.height }]));

  const diff = emptyDiff();
  for (const n of nodes) {
    const to = target.nodes[n.id];
    if (to && (to.x !== n.position.x || to.y !== n.position.y)) diff.nodes[n.id] = [n, { ...n, position: to }];
  }
  diff.frames = {};
  for (const f of frames) {
    const to = target.frames[f.id];
    if (to) diff.frames[f.id] = [f, { ...f, position: { x: to.x, y: to.y }, width: to.w, height: to.h }];
  }

  // Bring the result into view as it forms.
  if (rf) {
    const boxes = [...Object.entries(target.nodes).map(([id, p]) => ({ ...nodeBox(nodes.find((n) => n.id === id)!), ...p })), ...Object.values(target.frames)];
    const x = Math.min(...boxes.map((b) => b.x));
    const y = Math.min(...boxes.map((b) => b.y));
    const w = Math.max(...boxes.map((b) => b.x + b.w)) - x;
    const h = Math.max(...boxes.map((b) => b.y + b.h)) - y;
    void rf.fitBounds({ x, y, width: w, height: h }, { padding: 0.15, duration: DURATION + 80 });
  }

  const finish = () => {
    running = null;
    useGraph.getState().exec("Auto-layout", diff);
  };
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) return finish();

  // Frames of transient positions (no history, no autosave), then the
  // command, whose "after" side is exactly where the animation ends.
  const t0 = performance.now();
  let raf = 0;
  const step = (now: number) => {
    const t = Math.min(1, (now - t0) / DURATION);
    const k = easeOut(t);
    const lerp = (a: number, b: number) => a + (b - a) * k;
    useGraph.setState((s) => ({
      nodes: s.nodes.map((n) => {
        const from = startNodes.get(n.id);
        const to = target.nodes[n.id];
        return from && to ? { ...n, position: { x: lerp(from.x, to.x), y: lerp(from.y, to.y) } } : n;
      }),
      frames: s.frames.map((f) => {
        const from = startFrames.get(f.id);
        const to = target.frames[f.id];
        if (!from || !to) return f;
        return { ...f, position: { x: lerp(from.x, to.x), y: lerp(from.y, to.y) }, width: lerp(from.w, to.w), height: lerp(from.h, to.h) };
      }),
    }));
    if (t < 1) raf = requestAnimationFrame(step);
    else finish();
  };
  raf = requestAnimationFrame(step);
  running = () => {
    cancelAnimationFrame(raf);
    finish();
  };
}
