// Editing operations. Each builds a diff against the current graph and runs
// it through `exec`, so every one of them is a single undo step.
import type { Connection, XYPosition } from "@xyflow/react";
import { defaultConfig, describe, ERROR_PORT, ON_ERROR, inputsOf, outputsOf } from "../store/catalog";
import {
  emptyDiff,
  mergeDiffs,
  newId,
  useGraph,
  type Diff,
  type FlowEdge,
  type FlowNode,
  type NodeConfig,
} from "../store/graph";
import { accepts, type JsonValue, type NodeDescriptor, type PortSpec, type PortType } from "../lib/types";
import { GRID, NODE_WIDTH, nodeHeight, portCenterY } from "./layout";

const g = () => useGraph.getState();

export type HandleSide = "source" | "target";

export function portOf(nodeId: string, side: HandleSide, portId: string | null | undefined): PortSpec | undefined {
  const node = g().nodes.find((n) => n.id === nodeId);
  const d = node && describe(node.data.kind);
  if (!d) return undefined;
  return (side === "source" ? outputsOf(d, node.data.config) : inputsOf(d, node.data.config)).find((p) => p.id === portId);
}

/** First port on `d`'s `side` that can connect to a port of type `other`. */
export function compatiblePort(d: NodeDescriptor, side: HandleSide, other: PortType): PortSpec | undefined {
  return side === "target"
    ? d.inputs.find((p) => accepts(p.type, other))
    : outputsOf(d).find((p) => accepts(other, p.type));
}

export function isValidConnection(c: Connection | FlowEdge): boolean {
  if (c.source === c.target) return false;
  const out = portOf(c.source, "source", c.sourceHandle);
  const inp = portOf(c.target, "target", c.targetHandle);
  if (!out || !inp || !accepts(inp.type, out.type)) return false;
  return !g().edges.some(
    (e) =>
      e.source === c.source &&
      e.target === c.target &&
      e.sourceHandle === c.sourceHandle &&
      e.targetHandle === c.targetHandle,
  );
}

/** The diff for a new edge. A single-input port drops its old edge. */
function connectDiff(c: Connection, edges: FlowEdge[] = g().edges): Diff {
  const diff = emptyDiff();
  const inp = portOf(c.target, "target", c.targetHandle);
  if (inp && !inp.multiple) {
    for (const e of edges) {
      if (e.target === c.target && e.targetHandle === c.targetHandle) diff.edges[e.id] = [e, null];
    }
  }
  const edge: FlowEdge = { id: newId("e"), ...c };
  diff.edges[edge.id] = [null, edge];
  return diff;
}

export function connect(c: Connection) {
  if (!isValidConnection(c)) return;
  g().exec("Connect", connectDiff(c));
}

export function makeNode(kind: string, position: XYPosition, config?: NodeConfig, label?: string): FlowNode | null {
  const d = describe(kind);
  if (!d) return null;
  return {
    id: newId("n"),
    type: "flow",
    position,
    data: { kind, label, config: config ?? defaultConfig(d) },
    initialWidth: NODE_WIDTH,
    initialHeight: nodeHeight(rowsOf(kind)),
  };
}

/** Center a new node on `at` (both axes), the way a drop feels natural. */
export function rowsOf(kind: string, config?: NodeConfig | null): number {
  const d = describe(kind);
  return d ? Math.max(inputsOf(d, config).length, outputsOf(d, config).length) : 0;
}

export function centeredAt(kind: string, at: XYPosition): XYPosition {
  return { x: at.x - NODE_WIDTH / 2, y: at.y - nodeHeight(rowsOf(kind)) / 2 };
}

/** Keep an automatically placed card clear of existing cards in its column. */
export function freePosition(kind: string, at: XYPosition): XYPosition {
  const x = Math.round(at.x / GRID) * GRID;
  let y = Math.round(at.y / GRID) * GRID;
  const height = nodeHeight(rowsOf(kind));
  const column = g().nodes.filter((n) =>
    x < n.position.x + (n.measured?.width ?? NODE_WIDTH) + GRID && x + NODE_WIDTH + GRID > n.position.x
  ).sort((a, b) => a.position.y - b.position.y);
  for (const n of column) {
    const bottom = n.position.y + (n.measured?.height ?? nodeHeight(rowsOf(n.data.kind, n.data.config)));
    if (y < bottom + GRID && y + height + GRID > n.position.y) y = Math.ceil(bottom / GRID) * GRID + GRID;
  }
  return { x, y };
}

/** Add a node; `dropPoint` (flow space) is where the pointer let go, used to
 * detect a drop onto an edge. */
export function addNode(kind: string, position: XYPosition, dropPoint?: XYPosition): string | null {
  const node = makeNode(kind, position);
  if (!node) return null;
  const diff = emptyDiff();
  diff.nodes[node.id] = [null, node];
  const edge = edgeUnder(node, dropPoint); // dropped straight onto a wire
  g().exec(`Add ${describe(kind)?.label}`, edge ? mergeDiffs(diff, insertDiff(node, edge) ?? emptyDiff()) : diff, {
    select: [node.id],
  });
  return node.id;
}

// Filled by the canvas: finds the edge under a flow-space point, if any.
let edgeAtPoint: ((p: XYPosition) => FlowEdge | null) | null = null;
export function setEdgeHitTest(fn: typeof edgeAtPoint) {
  edgeAtPoint = fn;
}
function edgeUnder(node: FlowNode, dropPoint?: XYPosition): FlowEdge | null {
  if (!edgeAtPoint) return null;
  // The pointer, then the node's first port row (where an inserted node's
  // wires attach), then its center.
  const x = node.position.x + NODE_WIDTH / 2;
  const probes = [
    dropPoint,
    { x, y: node.position.y + portCenterY(0) },
    { x, y: node.position.y + nodeHeight(rowsOf(node.data.kind, node.data.config)) / 2 },
  ];
  for (const p of probes) {
    const edge = p && edgeAtPoint(p);
    if (edge && insertPorts(node.data.kind, edge)) return edge;
  }
  return null;
}

/** Ports of `kind` that let it sit in the middle of `edge`. */
export function insertPorts(kind: string, edge: FlowEdge): { input: PortSpec; output: PortSpec } | null {
  const d = describe(kind);
  const out = portOf(edge.source, "source", edge.sourceHandle);
  const inp = portOf(edge.target, "target", edge.targetHandle);
  if (!d || !out || !inp || edge.source === undefined) return null;
  const input = d.inputs.find((p) => accepts(p.type, out.type));
  const output = outputsOf(d).find((p) => accepts(inp.type, p.type));
  return input && output ? { input, output } : null;
}

/** Replace `edge` with source → node → target. */
export function insertDiff(node: FlowNode, edge: FlowEdge): Diff | null {
  const ports = insertPorts(node.data.kind, edge);
  if (!ports || node.id === edge.source || node.id === edge.target) return null;
  const diff = emptyDiff();
  diff.edges[edge.id] = [edge, null];
  const a: FlowEdge = {
    id: newId("e"),
    source: edge.source,
    sourceHandle: edge.sourceHandle,
    target: node.id,
    targetHandle: ports.input.id,
  };
  const b: FlowEdge = {
    id: newId("e"),
    source: node.id,
    sourceHandle: ports.output.id,
    target: edge.target,
    targetHandle: edge.targetHandle,
  };
  diff.edges[a.id] = [null, a];
  diff.edges[b.id] = [null, b];
  return diff;
}

/** Whether a node can be dropped into an edge: it must be unconnected. */
export function canInsert(nodeId: string, edge: FlowEdge): boolean {
  const node = g().nodes.find((n) => n.id === nodeId);
  if (!node || g().edges.some((e) => e.source === nodeId || e.target === nodeId)) return false;
  return !!insertPorts(node.data.kind, edge);
}

/** Add `kind` wired to a dangling connection (port dragged to empty canvas). */
export function addConnected(kind: string, at: XYPosition, from: { nodeId: string; portId: string; side: HandleSide }) {
  const d = describe(kind);
  const fromPort = portOf(from.nodeId, from.side, from.portId);
  if (!d || !fromPort) return;
  // Dragged from an output → the new node needs a matching input, and v.v.
  const port = from.side === "source" ? compatiblePort(d, "target", fromPort.type) : compatiblePort(d, "source", fromPort.type);
  if (!port) return;
  const ports = from.side === "source" ? d.inputs : outputsOf(d);
  const row = ports.indexOf(port);
  const position = {
    x: from.side === "source" ? at.x : at.x - NODE_WIDTH,
    y: at.y - portCenterY(row),
  };
  const node = makeNode(kind, position);
  if (!node) return;
  const diff = emptyDiff();
  diff.nodes[node.id] = [null, node];
  const c: Connection =
    from.side === "source"
      ? { source: from.nodeId, sourceHandle: from.portId, target: node.id, targetHandle: port.id }
      : { source: node.id, sourceHandle: port.id, target: from.nodeId, targetHandle: from.portId };
  g().exec(`Add ${d.label}`, mergeDiffs(diff, connectDiff(c)), { select: [node.id] });
}

/** Kinds that could attach to a port of `type` dragged out from `side`. */
export function kindsFor(list: NodeDescriptor[], side: HandleSide, type: PortType): NodeDescriptor[] {
  return list.filter((d) => compatiblePort(d, side === "source" ? "target" : "source", type));
}

export function deleteSelection() {
  const { nodes, edges, frames } = g();
  const gone = new Set(nodes.filter((n) => n.selected).map((n) => n.id));
  const diff = emptyDiff();
  // A selected frame goes; the nodes inside it stay.
  const framesGone = frames.filter((f) => f.selected);
  if (framesGone.length) diff.frames = Object.fromEntries(framesGone.map((f) => [f.id, [f, null]]));
  for (const n of nodes) if (gone.has(n.id)) diff.nodes[n.id] = [n, null];
  for (const e of edges) {
    if (e.selected || gone.has(e.source) || gone.has(e.target)) diff.edges[e.id] = [e, null];
  }
  g().exec("Delete", diff);
}

export function moveNodes(before: Map<string, XYPosition>) {
  const diff = emptyDiff();
  for (const n of g().nodes) {
    const from = before.get(n.id);
    if (from && (from.x !== n.position.x || from.y !== n.position.y)) {
      diff.nodes[n.id] = [{ ...n, position: from }, n];
    }
  }
  return diff;
}

export function updateConfig(nodeId: string, key: string, value: JsonValue) {
  const node = g().nodes.find((n) => n.id === nodeId);
  if (!node) return;
  const next: FlowNode = { ...node, data: { ...node.data, config: { ...node.data.config, [key]: value } } };
  const diff = emptyDiff();
  diff.nodes[nodeId] = [node, next];
  g().exec("Edit config", diff, { coalesceKey: `${nodeId}.${key}` });
}

/** Turns a node's error output on or off. Off also removes the
 * connections that left from it. */
export function setErrorOutput(nodeId: string, on: boolean) {
  const node = g().nodes.find((n) => n.id === nodeId);
  if (!node) return;
  const config = { ...node.data.config };
  if (on) config[ON_ERROR] = true;
  else delete config[ON_ERROR];
  const diff = emptyDiff();
  diff.nodes[nodeId] = [node, { ...node, data: { ...node.data, config } }];
  if (!on) {
    for (const e of g().edges) {
      if (e.source === nodeId && e.sourceHandle === ERROR_PORT) diff.edges[e.id] = [e, null];
    }
  }
  g().exec(on ? "Add error output" : "Remove error output", diff);
}

export function renameNode(nodeId: string, label: string) {
  const node = g().nodes.find((n) => n.id === nodeId);
  if (!node) return;
  const next: FlowNode = { ...node, data: { ...node.data, label: label || undefined } };
  const diff = emptyDiff();
  diff.nodes[nodeId] = [node, next];
  g().exec("Rename node", diff, { coalesceKey: `${nodeId}.label` });
}

// Clipboard -------------------------------------------------------------

type Clip = { nodes: FlowNode[]; edges: FlowEdge[] };
let clipboard: Clip | null = null;
let pasteCount = 0;

function snapshotSelection(): Clip | null {
  const { nodes, edges } = g();
  const picked = nodes.filter((n) => n.selected);
  if (!picked.length) return null;
  const ids = new Set(picked.map((n) => n.id));
  return {
    nodes: structuredClone(picked.map((n) => ({ id: n.id, type: n.type, position: n.position, data: n.data }))),
    edges: edges
      .filter((e) => ids.has(e.source) && ids.has(e.target))
      .map((e) => ({ id: e.id, source: e.source, target: e.target, sourceHandle: e.sourceHandle, targetHandle: e.targetHandle })),
  };
}

export function copySelection(): boolean {
  const clip = snapshotSelection();
  if (!clip) return false;
  clipboard = clip;
  pasteCount = 0;
  return true;
}

export function cutSelection() {
  if (copySelection()) deleteSelection();
}

function pasteClip(clip: Clip, label: string, offset: (minX: number, minY: number) => XYPosition) {
  const minX = Math.min(...clip.nodes.map((n) => n.position.x));
  const minY = Math.min(...clip.nodes.map((n) => n.position.y));
  const { x: dx, y: dy } = offset(minX, minY);
  const idMap = new Map<string, string>();
  const diff = emptyDiff();
  for (const n of clip.nodes) {
    const id = newId("n");
    idMap.set(n.id, id);
    diff.nodes[id] = [null, { ...structuredClone(n), id, position: { x: n.position.x + dx, y: n.position.y + dy } }];
  }
  for (const e of clip.edges) {
    const id = newId("e");
    diff.edges[id] = [null, { ...e, id, source: idMap.get(e.source)!, target: idMap.get(e.target)! }];
  }
  g().exec(label, diff, { select: [...idMap.values()] });
}

/** Paste with the copied group's top-left at `at`, or offset from the original. */
export function paste(at?: XYPosition) {
  if (!clipboard?.nodes.length) return;
  pasteCount += 1;
  const step = 2 * GRID * pasteCount;
  pasteClip(clipboard, "Paste", (minX, minY) => (at ? { x: at.x - minX, y: at.y - minY } : { x: step, y: step }));
}

/** ⌘D: copy-and-paste in place, without touching the clipboard. */
export function duplicateSelection() {
  const clip = snapshotSelection();
  if (clip) pasteClip(clip, "Duplicate", () => ({ x: 2 * GRID, y: 2 * GRID }));
}

export function selectAll() {
  g().setSelection(g().nodes.map((n) => n.id));
}

/** Adds a `kind` trigger below the workflow's Manual trigger and selects it,
 * so its setup opens in the inspector (#323). It isn't wired in: the first
 * step's inputs were made for the Manual trigger, so the user connects it.
 * Turns nothing on: the draft still needs publishing. */
export function addTriggerBesideManual(kind: string): string | null {
  const manual = g().nodes.find((n) => n.data.kind === "trigger.manual");
  const at = manual
    ? freePosition(kind, { x: manual.position.x, y: manual.position.y + GRID * 8 })
    : freePosition(kind, { x: 0, y: 0 });
  const node = makeNode(kind, at);
  if (!node) return null;
  const diff = emptyDiff();
  diff.nodes[node.id] = [null, node];
  g().exec(`Add ${describe(kind)?.label ?? "trigger"}`, diff, { select: [node.id] });
  return node.id;
}
