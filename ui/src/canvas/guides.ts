import type { XYPosition } from "@xyflow/react";
import type { Guide } from "../store/editor";

export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Screen pixels within which an edge or center snaps to another node's. */
const SNAP_PX = 6;

/**
 * Where a dragged box should land: aligned with another node's left, center
 * or right (top, middle, bottom) when one is close, otherwise on the grid.
 * Returns the guide lines to draw for the alignments it used.
 */
export function snapBox(raw: Box, others: Box[], zoom: number, grid: number): { pos: XYPosition; guides: Guide[] } {
  const threshold = SNAP_PX / zoom;
  const x = alignAxis(raw.x, raw.w, others.map((o) => [o.x, o.w] as const), threshold);
  const y = alignAxis(raw.y, raw.h, others.map((o) => [o.y, o.h] as const), threshold);
  const pos = {
    x: x ? raw.x + x.delta : Math.round(raw.x / grid) * grid,
    y: y ? raw.y + y.delta : Math.round(raw.y / grid) * grid,
  };
  const guides: Guide[] = [];
  const box = { ...raw, ...pos };
  if (x) guides.push(span("x", x.at, box, others.filter((o) => touches(o.x, o.w, x.at)), (b) => [b.y, b.y + b.h]));
  if (y) guides.push(span("y", y.at, box, others.filter((o) => touches(o.y, o.h, y.at)), (b) => [b.x, b.x + b.w]));
  return { pos, guides };
}

function alignAxis(start: number, size: number, others: (readonly [number, number])[], threshold: number) {
  let best: { delta: number; at: number } | null = null;
  for (const [oStart, oSize] of others) {
    for (const target of [oStart, oStart + oSize / 2, oStart + oSize]) {
      for (const mine of [start, start + size / 2, start + size]) {
        const delta = target - mine;
        if (Math.abs(delta) <= threshold && (!best || Math.abs(delta) < Math.abs(best.delta))) {
          best = { delta, at: target };
        }
      }
    }
  }
  return best;
}

const touches = (start: number, size: number, at: number) =>
  [start, start + size / 2, start + size].some((v) => Math.abs(v - at) < 0.5);

function span(axis: "x" | "y", at: number, box: Box, aligned: Box[], extent: (b: Box) => [number, number]): Guide {
  let [from, to] = extent(box);
  for (const o of aligned) {
    const [a, b] = extent(o);
    from = Math.min(from, a);
    to = Math.max(to, b);
  }
  return { axis, at, from, to };
}
