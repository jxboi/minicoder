// Frames: titled, colored group boxes. Membership is geometric: a node
// fully inside a frame moves with it, so dragging a node in or out is all
// it takes to change what a frame holds.
import type { XYPosition } from "@xyflow/react";
import { emptyDiff, newId, useGraph, type FlowNode, type FrameNode } from "../store/graph";
import { GRID, NODE_WIDTH, nodeHeight } from "./layout";

export const FRAME_COLORS = ["gray", "blue", "green", "yellow", "orange", "red", "purple", "pink"] as const;
export type FrameColor = (typeof FRAME_COLORS)[number];

/** Room above the nodes for the title bar, and around them. */
export const FRAME_PAD = 28;
export const FRAME_TITLE_H = 36;
export const FRAME_MIN = { w: 200, h: 120 };

const g = () => useGraph.getState();
const snap = (v: number) => Math.round(v / GRID) * GRID;

export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

export const nodeBox = (n: FlowNode): Box => ({
  x: n.position.x,
  y: n.position.y,
  w: n.measured?.width ?? NODE_WIDTH,
  h: n.measured?.height ?? nodeHeight(1),
});

export const frameBox = (f: FrameNode): Box => ({ x: f.position.x, y: f.position.y, w: f.width, h: f.height });

const inside = (inner: Box, outer: Box) =>
  inner.x >= outer.x && inner.y >= outer.y && inner.x + inner.w <= outer.x + outer.w && inner.y + inner.h <= outer.y + outer.h;

/** Nodes wholly inside the frame. */
export function nodesInFrame(frame: FrameNode, nodes: FlowNode[] = g().nodes): FlowNode[] {
  const box = frameBox(frame);
  return nodes.filter((n) => inside(nodeBox(n), box));
}

/** A frame that wraps `boxes` (title bar above, padding around). */
export function boxAround(boxes: Box[]): Box {
  const x0 = Math.min(...boxes.map((b) => b.x)) - FRAME_PAD;
  const y0 = Math.min(...boxes.map((b) => b.y)) - FRAME_PAD - FRAME_TITLE_H;
  const x1 = Math.max(...boxes.map((b) => b.x + b.w)) + FRAME_PAD;
  const y1 = Math.max(...boxes.map((b) => b.y + b.h)) + FRAME_PAD;
  const x = snap(x0 - GRID / 2);
  const y = snap(y0 - GRID / 2);
  return { x, y, w: snap(x1 - x + GRID / 2), h: snap(y1 - y + GRID / 2) };
}

/** A new frame around the selected nodes, or an empty one at `center`. */
export function addFrame(center: XYPosition | null): string {
  const selected = g().nodes.filter((n) => n.selected);
  const used = new Set(g().frames.map((f) => f.data.color));
  const color = FRAME_COLORS.find((c) => c !== "gray" && !used.has(c)) ?? "blue";
  const box: Box = selected.length
    ? boxAround(selected.map(nodeBox))
    : { x: snap((center?.x ?? 0) - 240), y: snap((center?.y ?? 0) - 150), w: 480, h: 300 };
  const frame: FrameNode = {
    id: newId("f"),
    type: "frame",
    position: { x: box.x, y: box.y },
    width: box.w,
    height: box.h,
    data: { title: selected.length ? "Group" : "Frame", color },
  };
  const diff = emptyDiff();
  diff.frames = { [frame.id]: [null, frame] };
  g().exec("Add frame", diff, { select: [frame.id] });
  return frame.id;
}

function editFrame(id: string, label: string, f: (frame: FrameNode) => FrameNode, coalesceKey?: string) {
  const frame = g().frames.find((x) => x.id === id);
  if (!frame) return;
  const diff = emptyDiff();
  diff.frames = { [id]: [frame, f(frame)] };
  g().exec(label, diff, { coalesceKey });
}

export const setFrameColor = (id: string, color: string) =>
  editFrame(id, "Frame color", (f) => ({ ...f, data: { ...f.data, color } }));

export const renameFrame = (id: string, title: string) =>
  editFrame(id, "Rename frame", (f) => ({ ...f, data: { ...f.data, title } }), `${id}.title`);

export function deleteFrame(id: string) {
  const frame = g().frames.find((x) => x.id === id);
  if (!frame) return;
  const diff = emptyDiff();
  diff.frames = { [id]: [frame, null] };
  g().exec("Delete frame", diff);
}

/** One undo step for a resize: `before` is the frame as the resize began. */
export function commitResize(before: FrameNode) {
  const now = g().frames.find((x) => x.id === before.id);
  if (!now) return;
  const same =
    now.position.x === before.position.x &&
    now.position.y === before.position.y &&
    now.width === before.width &&
    now.height === before.height;
  if (same) return;
  const diff = emptyDiff();
  diff.frames = { [before.id]: [before, { ...now, width: snap(now.width), height: snap(now.height) }] };
  g().exec("Resize frame", diff);
}
