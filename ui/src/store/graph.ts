import {
  applyEdgeChanges,
  applyNodeChanges,
  type Edge,
  type EdgeChange,
  type Node,
  type NodeChange,
} from "@xyflow/react";
import { create } from "zustand";
import type { JsonValue, WireEdge, WireFrame, WireNode, Workflow } from "../lib/types";

export type NodeConfig = Record<string, JsonValue>;
export type Ports = Record<string, JsonValue>;
/** `pinned`: mock outputs by port, used instead of executing the node. */
export type NodeData = { kind: string; label?: string; config: NodeConfig; pinned?: Ports };
export type FlowNode = Node<NodeData, "flow">;
/** `sourceHandle` / `targetHandle` hold port ids. */
export type FlowEdge = Edge;
/** A titled, colored group box. Nodes fully inside move with it. */
export type FrameData = { title: string; color: string };
export type FrameNode = Node<FrameData, "frame"> & { width: number; height: number };

/** Frames sit below edges and nodes, even while selected (+1000). */
export const FRAME_Z = -2000;

/**
 * Undo/redo is a command pattern over diffs: a command records, per changed
 * node or edge id, the value before and after (`null` = absent). Applying a
 * command writes the "after" side, reverting writes the "before" side, so
 * every editing action (add, delete, move, connect, configure, insert into
 * an edge, paste…) gets an exact inverse for free.
 */
type Pair<T> = [before: T | null, after: T | null];
export interface Diff {
  nodes: Record<string, Pair<FlowNode>>;
  edges: Record<string, Pair<FlowEdge>>;
  frames?: Record<string, Pair<FrameNode>>;
  /** The workflow's name before and after, for a step that renames it
   * (a generated draft), so Undo restores the name with the graph. */
  name?: [before: string, after: string];
}

/** Renames the open workflow when a step with a `name` is applied or
 * undone. The workflows store sets it (it owns names and saving). */
let renameWorkflow: (name: string) => void = () => {};
export function onWorkflowRename(fn: (name: string) => void) {
  renameWorkflow = fn;
}
interface Command {
  label: string;
  diff: Diff;
  /** Consecutive commands with the same key within a short window merge
   * (typing into a field becomes one undo step). */
  coalesceKey?: string;
  at: number;
}

const COALESCE_MS = 1000;
const HISTORY_LIMIT = 200;

export const emptyDiff = (): Diff => ({ nodes: {}, edges: {} });

/** Combine two diffs applied in sequence into one. */
export function mergeDiffs(a: Diff, b: Diff): Diff {
  const out: Diff = { nodes: { ...a.nodes }, edges: { ...a.edges } };
  if (a.frames || b.frames) {
    const frames = { ...a.frames };
    for (const [id, [before, after]] of Object.entries(b.frames ?? {})) {
      frames[id] = [a.frames && id in a.frames ? a.frames[id][0] : before, after];
    }
    out.frames = frames;
  }
  if (a.name || b.name) out.name = [(a.name ?? b.name)![0], (b.name ?? a.name)![1]];
  for (const [id, [before, after]] of Object.entries(b.nodes)) {
    out.nodes[id] = [id in a.nodes ? a.nodes[id][0] : before, after];
  }
  for (const [id, [before, after]] of Object.entries(b.edges)) {
    out.edges[id] = [id in a.edges ? a.edges[id][0] : before, after];
  }
  return out;
}

// Only the persistent fields go into history; selection, measurements and
// drag state stay whatever they currently are.
const cleanNode = (n: FlowNode): FlowNode => ({
  id: n.id,
  type: "flow",
  position: { ...n.position },
  data: n.data,
  // A size estimate lets React Flow paint a new node in its first frame
  // instead of waiting a frame to measure it.
  ...(n.initialWidth ? { initialWidth: n.initialWidth, initialHeight: n.initialHeight } : {}),
});
const cleanFrame = (f: FrameNode): FrameNode => ({
  id: f.id,
  type: "frame",
  position: { ...f.position },
  width: f.width,
  height: f.height,
  data: f.data,
  zIndex: FRAME_Z,
  dragHandle: ".frame-handle",
});
const cleanEdge = (e: FlowEdge): FlowEdge => ({
  id: e.id,
  source: e.source,
  target: e.target,
  sourceHandle: e.sourceHandle,
  targetHandle: e.targetHandle,
});

function applySide<T extends { id: string; selected?: boolean }>(
  items: T[],
  pairs: Record<string, Pair<T>>,
  side: 0 | 1,
  select: Set<string> | null,
): T[] {
  if (Object.keys(pairs).length === 0 && !select) return items;
  const seen = new Set<string>();
  const out: T[] = [];
  for (const item of items) {
    const pair = pairs[item.id];
    seen.add(item.id);
    if (!pair) {
      out.push(select && item.selected ? { ...item, selected: false } : item);
      continue;
    }
    const next = pair[side];
    if (next) out.push({ ...item, ...next, selected: select ? select.has(item.id) : item.selected });
  }
  for (const [id, pair] of Object.entries(pairs)) {
    const next = pair[side];
    if (next && !seen.has(id)) out.push({ ...next, selected: select?.has(id) ?? false });
  }
  return out;
}

interface GraphState {
  nodes: FlowNode[];
  edges: FlowEdge[];
  frames: FrameNode[];
  past: Command[];
  future: Command[];
  /** Bumps on every persistent change; autosave watches it. */
  revision: number;

  /** Replace the whole graph (opening a workflow). Clears history. */
  load: (wf: Workflow) => void;
  toWire: () => Pick<Workflow, "nodes" | "edges" | "frames">;

  /** Transient changes from React Flow (drag frames, selection, sizes). */
  onNodesChange: (changes: NodeChange<FlowNode>[]) => void;
  onEdgesChange: (changes: EdgeChange<FlowEdge>[]) => void;
  onFramesChange: (changes: NodeChange<FrameNode>[]) => void;

  /** Run an undoable command. `select` replaces the selection afterwards. */
  exec: (label: string, diff: Diff, opts?: { coalesceKey?: string; select?: string[] }) => void;
  undo: () => void;
  redo: () => void;
  setSelection: (nodeIds: string[], edgeIds?: string[]) => void;
}

function isEmpty(d: Diff) {
  return (
    Object.keys(d.nodes).length === 0 &&
    Object.keys(d.edges).length === 0 &&
    Object.keys(d.frames ?? {}).length === 0 &&
    (!d.name || d.name[0] === d.name[1])
  );
}

export const useGraph = create<GraphState>()((set, get) => {
  const write = (diff: Diff, side: 0 | 1, select: string[] | null) => {
    const sel = select ? new Set(select) : null;
    set((s) => ({
      nodes: applySide(s.nodes, diff.nodes, side, sel),
      edges: applySide(s.edges, diff.edges, side, sel ? new Set() : null),
      frames: applySide(s.frames, diff.frames ?? {}, side, sel),
      revision: s.revision + 1,
    }));
    if (diff.name && diff.name[0] !== diff.name[1]) renameWorkflow(diff.name[side]);
  };

  return {
    nodes: [],
    edges: [],
    frames: [],
    past: [],
    future: [],
    revision: 0,

    load: (wf) =>
      set({
        nodes: wf.nodes.map(fromWireNode),
        edges: wf.edges.map(fromWireEdge),
        frames: (wf.frames ?? []).map(fromWireFrame),
        past: [],
        future: [],
      }),

    toWire: () => {
      const { nodes, edges, frames } = get();
      return { nodes: nodes.map(toWireNode), edges: edges.map(toWireEdge), frames: frames.map(toWireFrame) };
    },

    onNodesChange: (changes) => set((s) => ({ nodes: applyNodeChanges(changes, s.nodes) })),
    onEdgesChange: (changes) => set((s) => ({ edges: applyEdgeChanges(changes, s.edges) })),
    onFramesChange: (changes) => set((s) => ({ frames: applyNodeChanges(changes, s.frames) as FrameNode[] })),

    exec: (label, raw, opts = {}) => {
      const diff: Diff = {
        nodes: Object.fromEntries(
          Object.entries(raw.nodes).map(([id, [b, a]]) => [id, [b && cleanNode(b), a && cleanNode(a)]]),
        ),
        edges: Object.fromEntries(
          Object.entries(raw.edges).map(([id, [b, a]]) => [id, [b && cleanEdge(b), a && cleanEdge(a)]]),
        ),
        ...(raw.frames && {
          frames: Object.fromEntries(
            Object.entries(raw.frames).map(([id, [b, a]]) => [id, [b && cleanFrame(b), a && cleanFrame(a)]]),
          ),
        }),
        ...(raw.name && { name: raw.name }),
      };
      if (isEmpty(diff)) return;
      write(diff, 1, opts.select ?? null);
      const now = Date.now();
      set((s) => {
        const last = s.past[s.past.length - 1];
        if (opts.coalesceKey && last?.coalesceKey === opts.coalesceKey && now - last.at < COALESCE_MS) {
          const merged = { ...last, diff: mergeDiffs(last.diff, diff), at: now };
          return { past: [...s.past.slice(0, -1), merged], future: [] };
        }
        const cmd: Command = { label, diff, coalesceKey: opts.coalesceKey, at: now };
        return { past: [...s.past, cmd].slice(-HISTORY_LIMIT), future: [] };
      });
    },

    undo: () => {
      const cmd = get().past.at(-1);
      if (!cmd) return;
      write(cmd.diff, 0, null);
      set((s) => ({ past: s.past.slice(0, -1), future: [...s.future, cmd] }));
    },

    redo: () => {
      const cmd = get().future.at(-1);
      if (!cmd) return;
      write(cmd.diff, 1, null);
      set((s) => ({ future: s.future.slice(0, -1), past: [...s.past, { ...cmd, coalesceKey: undefined }] }));
    },

    setSelection: (nodeIds, edgeIds = []) => {
      const n = new Set(nodeIds);
      const e = new Set(edgeIds);
      set((s) => ({
        nodes: s.nodes.map((x) => (!!x.selected === n.has(x.id) ? x : { ...x, selected: n.has(x.id) })),
        edges: s.edges.map((x) => (!!x.selected === e.has(x.id) ? x : { ...x, selected: e.has(x.id) })),
        frames: s.frames.map((x) => (!!x.selected === n.has(x.id) ? x : { ...x, selected: n.has(x.id) })),
      }));
    },
  };
});

export function fromWireNode(n: WireNode): FlowNode {
  const config = n.config && typeof n.config === "object" && !Array.isArray(n.config) ? n.config : {};
  return {
    id: n.id,
    type: "flow",
    position: { x: n.position.x, y: n.position.y },
    data: { kind: n.kind, label: n.label, config: config as NodeConfig, ...(n.pinned ? { pinned: n.pinned as Ports } : {}) },
  };
}

export function fromWireEdge(e: WireEdge): FlowEdge {
  return { id: e.id, source: e.source, target: e.target, sourceHandle: e.sourcePort, targetHandle: e.targetPort };
}

function toWireNode(n: FlowNode): WireNode {
  const out: WireNode = {
    id: n.id,
    kind: n.data.kind,
    position: { x: n.position.x, y: n.position.y },
    config: n.data.config,
  };
  if (n.data.label) out.label = n.data.label;
  if (n.data.pinned) out.pinned = n.data.pinned;
  return out;
}

/** Pins mock outputs on a node (or unpins with null), as one undo step. */
/** The inputs of the run a saved result came from, per workflow and step,
 * kept on this computer so a later run can say they changed (#306). They
 * stay out of the workflow file: only the saved result itself is shared. */
const SAVED_INPUTS_KEY = "minicoder.savedResultInputs";

function savedInputs(): Record<string, Ports | null> {
  try {
    const raw = JSON.parse(localStorage.getItem(SAVED_INPUTS_KEY) ?? "{}");
    return raw && typeof raw === "object" && !Array.isArray(raw) ? raw : {};
  } catch {
    return {};
  }
}

/** The inputs the saved result of `nodeId` came from; undefined when unknown
 * (typed by hand, or saved elsewhere). */
export function savedResultInputs(workflowId: string, nodeId: string): Ports | null | undefined {
  return savedInputs()[`${workflowId}/${nodeId}`];
}

/** Records (or with `undefined`, forgets) a saved result's source inputs. */
export function rememberSavedResultInputs(workflowId: string, nodeId: string, inputs: Ports | null | undefined) {
  try {
    const all = savedInputs();
    if (inputs === undefined) delete all[`${workflowId}/${nodeId}`];
    else all[`${workflowId}/${nodeId}`] = inputs;
    localStorage.setItem(SAVED_INPUTS_KEY, JSON.stringify(all));
  } catch {
    // Only a convenience.
  }
}

export function pinNode(id: string, pinned: Ports | null) {
  const node = useGraph.getState().nodes.find((n) => n.id === id);
  if (!node) return;
  const { pinned: _, ...rest } = node.data;
  const next: FlowNode = { ...node, data: pinned ? { ...rest, pinned } : rest };
  useGraph.getState().exec(pinned ? "Reuse saved result" : "Run step for real again", { nodes: { [id]: [node, next] }, edges: {} });
}

export function fromWireFrame(f: WireFrame): FrameNode {
  return cleanFrame({
    id: f.id,
    type: "frame",
    position: { x: f.position.x, y: f.position.y },
    width: f.width,
    height: f.height,
    data: { title: f.title, color: f.color },
  });
}

function toWireFrame(f: FrameNode): WireFrame {
  return {
    id: f.id,
    title: f.data.title,
    color: f.data.color,
    position: { x: f.position.x, y: f.position.y },
    width: f.width,
    height: f.height,
  };
}

function toWireEdge(e: FlowEdge): WireEdge {
  return {
    id: e.id,
    source: e.source,
    sourcePort: e.sourceHandle ?? "out",
    target: e.target,
    targetPort: e.targetHandle ?? "in",
  };
}

export const newId = (prefix: string) => `${prefix}_${crypto.randomUUID().slice(0, 8)}`;
