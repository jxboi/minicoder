// The AI copilot's UI state: the prompt composer, a proposal under review,
// node suggestions and explanations, validation issues, and the brief
// appear animation of generated nodes. None of it is saved or undoable;
// accepting a proposal or a draft goes through `exec` as one undo step.
import type { XYPosition } from "@xyflow/react";
import { create } from "zustand";
import { estimatedHeight, layoutGraph, placeNew } from "../canvas/autolayout";
import { NODE_WIDTH } from "../canvas/layout";
import { api } from "../lib/ipc";
import type { CopilotError, InputSet, Issue, NodeChange, Progress, Proposal, ProviderKind, Suggestion, Workflow } from "../lib/types";
import { useAi } from "./ai";
import { describe as describeKind, useCatalog } from "./catalog";
import { emptyDiff, fromWireEdge, fromWireNode, newId, useGraph, type Diff, type FlowEdge, type FlowNode } from "./graph";
import { DEFAULT_NAME, useWorkflows } from "./workflows";

/** Any failure as a `CopilotError` (Tauri rejects with the typed error;
 * anything else becomes an `ai` error). */
export function copilotError(e: unknown): CopilotError {
  if (e && typeof e === "object" && "kind" in e && "message" in e) return e as CopilotError;
  return { kind: "ai", message: e instanceof Error ? e.message : String(e) };
}

/** The provider the copilot will use, when it has no key. */
export function useCopilotMissingKey(): ProviderKind | null {
  return useAi((s) => {
    if (!s.loaded) return null;
    const p = s.settings.defaultProvider;
    const status = s.providers.find((x) => x.provider === p);
    return status && !status.hasKey ? p : null;
  });
}

export function currentWorkflow(): Workflow {
  const { currentId, list } = useWorkflows.getState();
  const name = list.find((w) => w.id === currentId)?.name ?? DEFAULT_NAME;
  return { id: currentId ?? "", name, ...useGraph.getState().toWire() };
}

export type ComposerMode = "describe" | "edit";
export type Job = "describe" | "edit" | "fix";

export interface Review {
  job: "edit" | "fix";
  prompt: string;
  proposal: Proposal;
  /** Where the proposal's new nodes go. */
  positions: Record<string, XYPosition>;
  /** Existing nodes shifted to make room. */
  moved: Record<string, XYPosition>;
  /** The workflow as it was sent, to tell which later edits the proposal
   * would collide with. */
  base: Workflow;
}

interface CopilotState {
  open: boolean;
  mode: ComposerMode;
  text: string;
  /** The request in flight, and the workflow it was asked about. */
  busy: { job: Job; progress: Progress | null; startedAt: number; workflowId: string | null } | null;
  error: CopilotError | null;
  review: Review | null;
  /** A change line being hovered: its node or edge lights up. */
  hover: string | null;
  /** Generated node and edge ids → animation delay (ms). */
  appear: Record<string, number>;
  /** Bumps when the canvas should fit the graph (after accepting). */
  fitRequest: number;
  /** A template the copilot said already does what was described. */
  templateHint: string | null;
  /** What the last draft or accepted change still needs the user to
   * choose (a connection, a database…), a line per node. */
  setupHint: string[];
  /** What the last draft lost of what was asked (settings that fell back
   * to defaults, a schedule's time, "no AI"…). */
  draftWarnings: string[];
  /** The description that made that draft, to ask again. */
  draftPrompt: string | null;

  openComposer: (mode?: ComposerMode, text?: string) => void;
  close: () => void;
  setText: (text: string) => void;
  setMode: (mode: ComposerMode) => void;
  /** Runs the composer's prompt. Resolves with what to fit the view to. */
  submit: () => Promise<"draft" | "review" | null>;
  fix: () => Promise<boolean>;
  /** Applies the proposal, unless edits since asking collide with it. */
  accept: () => void;
  reject: () => void;
  /** Asks again for the proposal under review, against the workflow as it
   * is now. */
  regenerate: () => Promise<boolean>;
  cancel: () => void;
  setHover: (id: string | null) => void;
}

/** Each request gets a number; replies to a superseded one are ignored. */
let ticket = 0;
/** The id of the request in flight, which `cancel` stops in the backend
 * (model call included), not just ignores. */
let inFlight: string | null = null;
const session = Math.random().toString(36).slice(2, 8);
/** True while a reply is being put on the canvas: a draft may open a new
 * workflow for itself, which is not the user switching away. */
let applying = false;

/** Unsent prompt text by workflow id, kept while the user looks at another
 * workflow so it comes back on its own canvas only (#118). */
const unsent = new Map<string, string>();

/** Shown when switching workflows stops a request. */
export const SWITCHED_AWAY = "Stopped because you switched workflows. Send it again to use this one.";

export const useCopilot = create<CopilotState>()((set, get) => {
  const begin = (job: Job) => {
    const id = ++ticket;
    const request = `copilot-${session}-${id}`;
    inFlight = request;
    const workflowId = useWorkflows.getState().currentId;
    set({ busy: { job, progress: null, startedAt: performance.now(), workflowId }, error: null });
    const onProgress = (progress: Progress) => {
      if (id === ticket) set((s) => (s.busy ? { busy: { ...s.busy, progress } } : s));
    };
    // A reply counts only while it is still the latest request and its
    // workflow is still the one open.
    const live = () => id === ticket && useWorkflows.getState().currentId === workflowId;
    const done = () => {
      if (inFlight === request) inFlight = null;
    };
    return { id, request, onProgress, live, done };
  };

  const toReview = (job: "edit" | "fix", prompt: string, proposal: Proposal, base: Workflow) => {
    const existing = useGraph.getState().nodes.filter((n) => !proposal.removedNodes.includes(n.id));
    const { positions, moved } = placeNew(
      existing,
      proposal.addedNodes.map((n) => ({ id: n.id, kind: n.kind })),
      allEdgesAfter(proposal).map((e) => ({ source: e.source, target: e.target, sourcePort: e.sourceHandle ?? "out" })),
    );
    set({ review: { job, prompt, proposal, positions, moved, base }, busy: null, open: false, text: "" });
  };

  return {
    open: false,
    mode: "describe",
    text: "",
    busy: null,
    error: null,
    review: null,
    hover: null,
    appear: {},
    fitRequest: 0,
    templateHint: null,
    setupHint: [],
    draftWarnings: [],
    draftPrompt: null,

    openComposer: (mode, text) => {
      if (get().review) return;
      const empty = useGraph.getState().nodes.length === 0;
      set({ open: true, mode: mode ?? (empty ? "describe" : "edit"), error: null, ...(text !== undefined ? { text } : {}) });
    },
    close: () => {
      if (get().busy) get().cancel();
      set({ open: false, error: null });
    },
    setText: (text) => set({ text, error: null }),
    setMode: (mode) => set({ mode, error: null }),
    setHover: (hover) => set({ hover }),

    cancel: () => {
      ticket++;
      set({ busy: null });
      const request = inFlight;
      inFlight = null;
      // Stop the model request too; the reply would be ignored anyway.
      if (request) void api.copilotCancel(request).catch(() => false);
    },

    submit: async () => {
      const { mode, text, busy } = get();
      const prompt = text.trim();
      if (!prompt || busy) return null;
      const job = begin(mode);
      try {
        if (mode === "describe") {
          const draft = await api.copilotDescribe(prompt, job.onProgress, job.request);
          if (!job.live()) return null;
          applying = true;
          try {
            await placeDraft(draft.name, draft.nodes, draft.edges);
          } finally {
            applying = false;
          }
          set({
            busy: null,
            open: false,
            text: "",
            templateHint: draft.template,
            setupHint: draft.setup ?? [],
            draftWarnings: draft.warnings ?? [],
            draftPrompt: prompt,
          });
          return "draft";
        }
        const base = currentWorkflow();
        const proposal = await api.copilotEdit(base, prompt, job.onProgress, job.request);
        if (!job.live()) return null;
        if (proposal.items.length === 0) {
          set({ busy: null, error: { kind: "badRequest", message: "The copilot didn't find anything to change." } });
          return null;
        }
        toReview("edit", prompt, proposal, base);
        return "review";
      } catch (e) {
        if (job.live()) set({ busy: null, error: copilotError(e) });
        return null;
      } finally {
        job.done();
      }
    },

    fix: async () => {
      if (get().busy || get().review) return false;
      const job = begin("fix");
      set({ open: true, mode: "edit", text: "" });
      try {
        const base = currentWorkflow();
        const proposal = await api.copilotFix(base, job.onProgress, job.request);
        if (!job.live()) return false;
        toReview("fix", "Fix validation errors", proposal, base);
        return true;
      } catch (e) {
        if (job.live()) set({ busy: null, error: copilotError(e) });
        return false;
      } finally {
        job.done();
      }
    },

    accept: () => {
      const review = get().review;
      if (!review) return;
      if (staleReview(review, useGraph.getState().nodes).length > 0) return;
      const diff = proposalDiff(review);
      const added = review.proposal.addedNodes.map((n) => n.id);
      set((s) => ({
        review: null,
        hover: null,
        appear: stagger(added, []),
        fitRequest: s.fitRequest + 1,
        setupHint: review.proposal.setup ?? [],
        draftWarnings: [],
        templateHint: null,
      }));
      useGraph.getState().exec(review.proposal.summary, diff, { select: added });
      clearAppearSoon();
    },

    reject: () => set({ review: null, hover: null }),

    regenerate: async () => {
      const review = get().review;
      if (!review || get().busy) return false;
      set({ review: null, hover: null });
      if (review.job === "fix") return get().fix();
      set({ open: true, mode: "edit", text: review.prompt });
      return (await get().submit()) === "review";
    },
  };
});

function stagger(nodes: string[], edges: string[], step = 70): Record<string, number> {
  const out: Record<string, number> = {};
  nodes.forEach((id, i) => (out[id] = i * step));
  // Edges draw in once both of their ends are in.
  edges.forEach((id, i) => (out[id] = 120 + Math.min(i, nodes.length) * step));
  return out;
}

let appearTimer = 0;
function clearAppearSoon() {
  clearTimeout(appearTimer);
  appearTimer = window.setTimeout(() => useCopilot.setState({ appear: {} }), 1600);
}

/** Puts a generated workflow on the canvas as one undo step: in the current
 * workflow when it's empty, else in a new one. Renaming a blank draft is
 * part of that step, so Undo restores its name with the canvas. */
async function placeDraft(name: string, nodes: Workflow["nodes"], edges: Workflow["edges"]) {
  const wfs = useWorkflows.getState();
  let rename: [string, string] | undefined;
  if (useGraph.getState().nodes.length > 0 || !wfs.currentId) {
    const id = await wfs.create(name);
    if (!id || useWorkflows.getState().currentId !== id) throw new Error("Couldn’t open a workflow for the draft.");
  } else {
    const current = wfs.list.find((w) => w.id === wfs.currentId);
    if (current && current.name.startsWith(DEFAULT_NAME)) rename = [current.name, name];
  }
  const pos = layoutGraph(
    nodes.map((n) => ({ id: n.id, kind: n.kind })),
    edges.map((e) => ({ source: e.source, target: e.target, sourcePort: e.sourcePort })),
  );
  const diff = emptyDiff();
  for (const n of nodes) {
    const node = fromWireNode({ ...n, position: pos[n.id] ?? n.position });
    diff.nodes[node.id] = [null, node];
  }
  for (const e of edges) diff.edges[e.id] = [null, fromWireEdge(e)];
  const order = Object.keys(pos).sort((a, b) => pos[a].x - pos[b].x || pos[a].y - pos[b].y);
  useCopilot.setState({ appear: stagger(order, edges.map((e) => e.id)) });
  if (rename) diff.name = rename;
  useGraph.getState().exec(`Generate “${name}”`, diff, { select: [] });
  clearAppearSoon();
}

/** The graph's edges after the proposal (for placing its new nodes). */
function allEdgesAfter(p: Proposal): FlowEdge[] {
  const gone = new Set(p.removedEdges);
  return [...useGraph.getState().edges.filter((e) => !gone.has(e.id)), ...p.addedEdges.map(fromWireEdge)];
}

/** The proposal as one diff over the current graph. */
export function proposalDiff({ proposal: p, positions, moved }: Review): Diff {
  const { nodes, edges } = useGraph.getState();
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const diff = emptyDiff();
  for (const n of p.addedNodes) {
    const node = fromWireNode({ ...n, position: positions[n.id] ?? n.position });
    diff.nodes[n.id] = [null, node];
  }
  for (const change of p.updatedNodes) {
    const old = byId.get(change.node.id);
    if (!old) continue;
    diff.nodes[old.id] = [old, { ...mergeChange(old, change), position: moved[old.id] ?? old.position }];
  }
  for (const [id, position] of Object.entries(moved)) {
    const old = byId.get(id);
    if (old && !diff.nodes[id]) diff.nodes[id] = [old, { ...old, position }];
  }
  for (const id of p.removedNodes) {
    const old = byId.get(id);
    if (old) diff.nodes[id] = [old, null];
  }
  for (const e of p.addedEdges) diff.edges[e.id] = [null, fromWireEdge(e)];
  for (const id of p.removedEdges) {
    const old = edges.find((e) => e.id === id);
    if (old) diff.edges[id] = [old, null];
  }
  return diff;
}

/** `current` with only the fields the proposal changes taken from it, so
 * edits made since asking (another setting, a pin) are kept. A change of
 * type replaces the whole config. */
export function mergeChange(current: FlowNode, { node, fields }: NodeChange): FlowNode {
  const proposed = fromWireNode({ ...node, position: current.position });
  if (fields.includes("kind")) {
    return { ...current, data: { ...proposed.data, ...(current.data.pinned ? { pinned: current.data.pinned } : {}) } };
  }
  const config = { ...current.data.config } as Record<string, unknown>;
  const from = proposed.data.config as Record<string, unknown>;
  for (const f of fields) {
    if (f === "label") continue;
    if (f in from) config[f] = from[f];
    else delete config[f];
  }
  const data = { ...current.data, config: config as FlowNode["data"]["config"] };
  if (fields.includes("label")) data.label = proposed.data.label;
  return { ...current, data };
}

function same(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") {
    // A missing label and an empty one are the same thing.
    return (a ?? "") === (b ?? "");
  }
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a);
  const kb = Object.keys(b);
  return ka.length === kb.length && ka.every((k) => same((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k]));
}

/** A node's name for people: its label, else its type's. */
function nodeName(id: string, kind: string, label?: string | null): string {
  return label?.trim() || describeKind(kind)?.label || id;
}

/** A setting's title from the node type's schema, else its key. */
function fieldName(kind: string, key: string): string {
  if (key === "label") return "name";
  if (key === "kind") return "type";
  const props = (describeKind(kind)?.configSchema as { properties?: Record<string, { title?: string }> } | undefined)?.properties;
  return props?.[key]?.title ?? key;
}

/** Why the proposal no longer fits the graph: edits made since asking to
 * the very settings it changes, or nodes it needs that are gone. Edits to
 * anything else are kept on accept, so they don't count. */
export function staleReview(review: Review, nodes: FlowNode[]): string[] {
  const p = review.proposal;
  const now = new Map(nodes.map((n) => [n.id, n]));
  const was = new Map(review.base.nodes.map((n) => [n.id, n]));
  const out: string[] = [];
  for (const { node, fields } of p.updatedNodes) {
    const before = was.get(node.id);
    const cur = now.get(node.id);
    const name = nodeName(node.id, node.kind, before?.label ?? node.label);
    if (!cur) {
      out.push(`“${name}” was deleted.`);
      continue;
    }
    if (!before) continue;
    const curConfig = cur.data.config as Record<string, unknown>;
    const oldConfig = (before.config ?? {}) as Record<string, unknown>;
    const keys = fields.includes("kind")
      ? ["kind", "label", ...new Set([...Object.keys(oldConfig), ...Object.keys(curConfig)])]
      : fields;
    const changed = keys.filter((f) =>
      f === "kind" ? before.kind !== cur.data.kind : f === "label" ? !same(before.label, cur.data.label) : !same(oldConfig[f], curConfig[f]),
    );
    if (changed.length) {
      out.push(`You changed ${changed.map((f) => fieldName(before.kind, f)).join(", ")} of “${name}”.`);
    }
  }
  const adding = new Set(p.addedNodes.map((n) => n.id));
  const gone = new Set(p.removedNodes);
  const missing = new Set<string>();
  for (const e of p.addedEdges) {
    for (const id of [e.source, e.target]) {
      if (!adding.has(id) && !gone.has(id) && !now.has(id)) missing.add(id);
    }
  }
  for (const id of missing) {
    const before = was.get(id);
    out.push(`“${before ? nodeName(id, before.kind, before.label) : id}” was deleted.`);
  }
  return out;
}

/** The canvas while a proposal is under review: current nodes marked as
 * changed or removed, new ones as added. */
export function reviewGraph(review: Review, nodes: FlowNode[], edges: FlowEdge[]): { nodes: FlowNode[]; edges: FlowEdge[] } {
  const p = review.proposal;
  const removed = new Set(p.removedNodes);
  const updated = new Map(p.updatedNodes.map((u) => [u.node.id, u]));
  const goneEdges = new Set(p.removedEdges);
  const outNodes: FlowNode[] = nodes.map((n0) => {
    const at = review.moved[n0.id];
    const n = at ? { ...n0, position: at } : n0;
    if (removed.has(n.id)) return { ...n, className: "diff-removed", selected: false };
    const u = updated.get(n.id);
    if (u) return { ...mergeChange(n, u), className: "diff-changed", selected: false };
    return n.selected ? { ...n, selected: false } : n;
  });
  for (const n of p.addedNodes) {
    // Preview-only nodes never get their measurements back from the
    // (controlled) store, so they carry an estimate or would stay hidden.
    outNodes.push({
      ...fromWireNode({ ...n, position: review.positions[n.id] ?? n.position }),
      className: "diff-added",
      measured: { width: NODE_WIDTH, height: estimatedHeight(n.kind) },
    });
  }
  const outEdges: FlowEdge[] = edges.map((e) => (goneEdges.has(e.id) ? { ...e, className: "diff-removed" } : e));
  for (const e of p.addedEdges) outEdges.push({ ...fromWireEdge(e), className: "diff-added" });
  return { nodes: outNodes, edges: outEdges };
}

// ── Validation issues ───────────────────────────────────────────────

interface IssuesState {
  list: Issue[];
  /** Issues by node id. */
  byNode: Record<string, string[]>;
}

export const useIssues = create<IssuesState>()(() => ({ list: [], byNode: {} }));

let validateTimer = 0;
let validateTicket = 0;
function scheduleValidation() {
  clearTimeout(validateTimer);
  validateTimer = window.setTimeout(async () => {
    const id = ++validateTicket;
    const wf = currentWorkflow();
    if (!wf.nodes.length) return useIssues.setState({ list: [], byNode: {} });
    try {
      const list = await api.copilotValidate(wf);
      if (id !== validateTicket) return;
      const byNode: Record<string, string[]> = {};
      for (const i of list) if (i.node) (byNode[i.node] ??= []).push(i.message);
      useIssues.setState({ list, byNode });
    } catch {
      // Validation is advisory; a failed check just shows nothing.
    }
  }, 250);
}
useGraph.subscribe((s, prev) => {
  if (s.revision !== prev.revision || s.nodes.length !== prev.nodes.length) scheduleValidation();
});
// Installing or removing a plugin changes which node kinds exist.
useCatalog.subscribe((s, prev) => {
  if (s.list !== prev.list) scheduleValidation();
});
useWorkflows.subscribe((s, prev) => {
  if (s.currentId !== prev.currentId) {
    // A request in flight belongs to the workflow it was asked about, so
    // switching away stops it rather than letting its reply land here.
    const copilot = useCopilot.getState();
    const stopped = !applying && copilot.busy !== null;
    if (stopped) copilot.cancel();
    // The prompt belongs to the workflow it was written on. A draft opening
    // its own workflow has sent it, and a stopped request is offered again
    // here (SWITCHED_AWAY), so those carry over; anything else waits for
    // its own workflow.
    const carry = applying || stopped;
    if (!carry && prev.currentId && copilot.text.trim()) unsent.set(prev.currentId, copilot.text);
    const text = carry ? copilot.text : (s.currentId && unsent.get(s.currentId)) || "";
    if (s.currentId) unsent.delete(s.currentId);
    useCopilot.setState({
      review: null,
      hover: null,
      setupHint: [],
      draftWarnings: [],
      templateHint: applying ? copilot.templateHint : null,
      text,
      error: stopped ? { kind: "badRequest", message: SWITCHED_AWAY } : null,
    });
    useAssist.setState({ inputs: null, applied: null });
    scheduleValidation();
  }
});

// ── Node assist: suggestions and explanations ───────────────────────

type Load<T> = { state: "loading" } | { state: "done"; value: T } | { state: "error"; error: CopilotError };

interface AssistState {
  suggestions: Record<string, Load<Suggestion[]>>;
  explanations: Record<string, Load<string>>;
  inputs: Load<InputSet[]> | null;
  /** Which generated input set the form holds. */
  applied: number | null;
}

export const useAssist = create<AssistState>()(() => ({ suggestions: {}, explanations: {}, inputs: null, applied: null }));

/** Cache key: a node's answers stay good until it or its wiring changes. */
export function assistKey(nodeId: string): string {
  const { nodes, edges } = useGraph.getState();
  const n = nodes.find((x) => x.id === nodeId);
  const wires = edges
    .filter((e) => e.source === nodeId || e.target === nodeId)
    .map((e) => `${e.source}.${e.sourceHandle}>${e.target}.${e.targetHandle}`)
    .sort()
    .join(",");
  return `${nodeId}|${n?.data.kind}|${n?.data.label ?? ""}|${JSON.stringify(n?.data.config)}|${wires}`;
}

export async function loadSuggestions(nodeId: string, force = false) {
  const key = assistKey(nodeId);
  const cur = useAssist.getState().suggestions[key];
  if (cur && !force && cur.state !== "error") return;
  useAssist.setState((s) => ({ suggestions: { ...s.suggestions, [key]: { state: "loading" } } }));
  let value: Load<Suggestion[]>;
  try {
    value = { state: "done", value: await api.copilotSuggest(currentWorkflow(), nodeId) };
  } catch (e) {
    value = { state: "error", error: copilotError(e) };
  }
  useAssist.setState((s) => ({ suggestions: { ...s.suggestions, [key]: value } }));
}

export async function loadExplanation(nodeId: string) {
  const key = assistKey(nodeId);
  if (useAssist.getState().explanations[key]?.state === "done") return;
  useAssist.setState((s) => ({ explanations: { ...s.explanations, [key]: { state: "loading" } } }));
  let value: Load<string>;
  try {
    value = { state: "done", value: await api.copilotExplain(currentWorkflow(), nodeId) };
  } catch (e) {
    value = { state: "error", error: copilotError(e) };
  }
  useAssist.setState((s) => ({ explanations: { ...s.explanations, [key]: value } }));
}

export async function loadTestInputs(): Promise<InputSet[] | null> {
  useAssist.setState({ inputs: { state: "loading" }, applied: null });
  try {
    const value = await api.copilotTestInputs(currentWorkflow());
    useAssist.setState({ inputs: { state: "done", value } });
    return value;
  } catch (e) {
    useAssist.setState({ inputs: { state: "error", error: copilotError(e) } });
    return null;
  }
}

/** Adds a suggested node after `from`, wired and configured, as one undo
 * step, and selects it. */
export function applySuggestion(from: string, s: Suggestion): string | null {
  const g = useGraph.getState();
  const src = g.nodes.find((n) => n.id === from);
  if (!src || !describeKind(s.kind)) return null;
  const id = newId("n");
  const edge = { source: from, target: id, sourcePort: s.sourcePort };
  const pos = placeNew(g.nodes, [{ id, kind: s.kind }], [edge]).positions[id];
  const node: FlowNode = {
    id,
    type: "flow",
    position: pos,
    data: { kind: s.kind, label: s.label ?? undefined, config: s.config as FlowNode["data"]["config"] },
  };
  const e: FlowEdge = { id: newId("e"), source: from, sourceHandle: s.sourcePort, target: id, targetHandle: s.targetPort };
  const diff = emptyDiff();
  diff.nodes[id] = [null, node];
  diff.edges[e.id] = [null, e];
  useCopilot.setState({ appear: { [id]: 0, [e.id]: 80 } });
  g.exec(`Add ${s.label ?? describeKind(s.kind)!.label}`, diff, { select: [id] });
  clearAppearSoon();
  return id;
}
