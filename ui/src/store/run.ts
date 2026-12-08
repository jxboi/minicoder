import { create } from "zustand";
import { executableDraft } from "../lib/draft-result";
import { api } from "../lib/ipc";
import type { JsonValue, NodeTrace, Origin, RunEvent, RunOptions, RunStatus, TokenUsage, Wait } from "../lib/types";
import { useGraph } from "./graph";
import { toast } from "./toast";
import { useWorkflows } from "./workflows";

export type Ports = { [port: string]: JsonValue };
export type NodeRunStatus = "queued" | "running" | "done" | "failed" | "skipped" | "cancelled" | "waiting";

export interface NodeRun {
  status: NodeRunStatus;
  inputs?: Ports;
  outputs?: Ports;
  error?: string;
  /** Why a node was skipped. */
  reason?: string;
  durationMs?: number;
  /** Loop branches: items run so far, and in total once finished. */
  itemsDone: number;
  iterations?: number;
  /** Failed attempts that were retried. */
  retries: number;
  logs: string[];
  /** Streamed text (LLM tokens, from M3). */
  tokens: string;
  /** Model tokens used, summed over the node's calls. */
  usage?: TokenUsage;
  /** Set when the node didn't execute: pinned mock data, or reused. */
  origin?: Origin;
  /** When it started, in ms after the run started. */
  startedMs?: number;
}

/** A recorded node trace in the live run's shape. */
export function fromTrace(t: NodeTrace): NodeRun {
  return {
    status: t.status,
    inputs: t.inputs,
    outputs: t.outputs,
    error: t.error,
    reason: t.reason,
    durationMs: t.durationMs,
    iterations: t.iterations,
    itemsDone: t.iterations ?? 0,
    retries: t.retries,
    logs: t.logs,
    tokens: t.tokens,
    usage: t.usage,
    origin: t.origin,
    startedMs: t.startedMs,
  };
}

export interface StartOptions {
  /** The run's input payload; null runs with the trigger's test values. */
  input?: JsonValue;
  /** True when launched via History/RunBar Replay (#215). */
  replayed?: boolean;
  /** Re-run from this node, reusing `reuse` for everything upstream. */
  from?: string;
  reuse?: RunOptions["reuse"];
}

/** `flowing` while the target works on the value, `done` once it has. */
export type EdgeRun = "flowing" | "done";

interface RunState {
  runId: string | null;
  draft: string | null;
  status: "idle" | "starting" | "running" | RunStatus;
  startedAt: number;
  durationMs: number;
  error: string | null;
  nodes: Record<string, NodeRun>;
  edges: Record<string, EdgeRun>;
  /** What the current (or last) run was started with. */
  input: JsonValue;
  /** True when the current/last run was launched by replaying a past run (#215). */
  replayed: boolean;
  fromNode: string | null;
  /** What the run is paused on (approvals, webhooks). */
  waits: Wait[];

  start: (opts?: StartOptions) => Promise<void>;
  cancel: () => Promise<void>;
  clear: () => void;
}

/** Bumps on every start and clear; events carry the ticket of their run. */
let current = 0;
let starting: { stopRequested: boolean } | null = null;

async function cancelRun(runId: string, ticket: number) {
  try {
    await api.cancelRun(runId);
  } catch (e) {
    if (ticket === current) toast(`Couldn't stop the run: ${e}`);
  }
}

const blank = (status: NodeRunStatus): NodeRun => ({ status, itemsDone: 0, retries: 0, logs: [], tokens: "" });

export const isActive = (s: RunState["status"]) => s === "starting" || s === "running" || s === "waiting";

export const useRun = create<RunState>()((set, get) => ({
  runId: null,
  draft: null,
  status: "idle",
  startedAt: 0,
  durationMs: 0,
  error: null,
  nodes: {},
  edges: {},
  input: null,
  replayed: false,
  fromNode: null,
  waits: [],

  start: async (opts = {}) => {
    if (isActive(get().status)) return;
    const { currentId, list } = useWorkflows.getState();
    if (!currentId) return;
    const name = list.find((w) => w.id === currentId)?.name ?? "";
    const graph = useGraph.getState().toWire();
    const input = opts.input ?? null;
    queue.length = 0;
    const ticket = ++current;
    const launch = { stopRequested: false };
    starting = launch;
    set({
      runId: null,
      status: "starting",
      draft: executableDraft(graph),
      startedAt: performance.now(),
      durationMs: 0,
      error: null,
      nodes: {},
      edges: {},
      input,
      replayed: Boolean(opts.replayed),
      fromNode: opts.from ?? null,
      waits: [],
    });
    // Events from a run that was cleared (another workflow opened) are dropped.
    const onEvent = (e: RunEvent) => ticket === current && push(e);
    const options: RunOptions | undefined = opts.from ? { from: opts.from, reuse: opts.reuse ?? {} } : undefined;
    try {
      const runId = await api.runWorkflow({ id: currentId, name, ...graph }, input, onEvent, options);
      if (ticket === current) {
        starting = null;
        set({ runId });
      }
      if (launch.stopRequested) await cancelRun(runId, ticket);
    } catch (e) {
      if (ticket !== current) return;
      starting = null;
      const error = String(e).split("\n").join(" · ");
      set({ status: "failed", error, durationMs: Math.round(performance.now() - get().startedAt) });
      toast(`Can't run: ${error}`, 6000);
    }
  },

  cancel: async () => {
    const { runId, status } = get();
    if (!isActive(status)) return;
    if (starting) {
      starting.stopRequested = true;
    } else if (runId) {
      await cancelRun(runId, current);
    }
  },

  clear: () => {
    current++;
    starting = null;
    queue.length = 0;
    set({ runId: null, draft: null, status: "idle", error: null, nodes: {}, edges: {}, input: null, replayed: false, fromNode: null, waits: [] });
  },
}));

// Events arrive in bursts (a fast node starts and finishes within a frame).
// Apply them once per animation frame, in one store update.
const queue: RunEvent[] = [];
let frame = 0;

function push(e: RunEvent) {
  queue.push(e);
  if (!frame) frame = requestAnimationFrame(flush);
}

function flush() {
  frame = 0;
  if (!queue.length) return;
  const events = queue.splice(0);
  useRun.setState((s) => reduce(s, events));
}

function reduce(s: RunState, events: RunEvent[]): Partial<RunState> {
  const edgesByTarget = new Map<string, { id: string; source: string; port: string }[]>();
  for (const e of useGraph.getState().edges) {
    const list = edgesByTarget.get(e.target) ?? [];
    list.push({ id: e.id, source: e.source, port: e.sourceHandle ?? "out" });
    edgesByTarget.set(e.target, list);
  }
  const nodes = { ...s.nodes };
  const edges = { ...s.edges };
  const patch: Partial<RunState> = {};
  let waits = s.waits;
  const touch = (id: string) => (nodes[id] = { ...(nodes[id] ?? blank("queued")) });

  for (const e of events) {
    switch (e.type) {
      case "runStarted":
        patch.runId = e.runId;
        patch.status = "running";
        for (const id of e.nodes) nodes[id] = blank("queued");
        break;
      case "nodeStarted": {
        const n = touch(e.node);
        n.startedMs ??= Math.round(performance.now() - s.startedAt);
        if (n.status === "queued" || e.iteration === undefined) {
          n.status = "running";
          n.inputs = e.inputs;
        }
        // Values travel along every edge whose source has produced them.
        for (const edge of edgesByTarget.get(e.node) ?? []) {
          const src = nodes[edge.source];
          const sent = src?.status === "running" || (src?.status === "done" && src.outputs && edge.port in src.outputs);
          if (sent && edges[edge.id] !== "done") edges[edge.id] = "flowing";
        }
        break;
      }
      case "nodeToken":
        touch(e.node).tokens += e.text;
        break;
      case "nodeLog": {
        const n = touch(e.node);
        n.logs = [...n.logs, e.line].slice(-200);
        break;
      }
      case "nodeUsage": {
        const n = touch(e.node);
        const u = n.usage ?? { model: "", inputTokens: 0, outputTokens: 0, calls: 0 };
        n.usage = {
          model: e.model,
          inputTokens: u.inputTokens + e.inputTokens,
          outputTokens: u.outputTokens + e.outputTokens,
          calls: u.calls + 1,
        };
        break;
      }
      case "nodeOutput":
        if (e.iteration === undefined) touch(e.node).outputs = e.outputs;
        break;
      case "nodeError": {
        const n = touch(e.node);
        if (e.willRetry) n.retries += 1;
        else n.error = e.message;
        break;
      }
      case "nodeFinished": {
        const n = touch(e.node);
        if (e.iteration !== undefined && e.iterations === undefined) {
          n.itemsDone += 1;
          break;
        }
        n.status = e.status;
        n.durationMs = e.durationMs;
        n.reason = e.reason;
        n.iterations = e.iterations;
        n.origin = e.origin;
        for (const edge of edgesByTarget.get(e.node) ?? []) {
          if (edges[edge.id] === "flowing") edges[edge.id] = "done";
        }
        break;
      }
      case "nodeWaiting":
        touch(e.node).status = "waiting";
        waits = [...waits.filter((w) => w.key !== e.wait.key), e.wait];
        patch.status = "waiting";
        break;
      case "nodeResumed": {
        waits = waits.filter((w) => w.key !== e.key);
        const n = touch(e.node);
        if (n.status === "waiting" && !waits.some((w) => w.node === e.node)) n.status = "running";
        if (!waits.length) patch.status = "running";
        break;
      }
      case "runFinished":
        waits = [];
        patch.status = e.status;
        patch.durationMs = e.durationMs;
        patch.error = e.error ?? null;
        for (const [id, n] of Object.entries(nodes)) {
          if (n.status === "running" || n.status === "queued" || n.status === "waiting") {
            const cut = n.status !== "queued" || e.status === "cancelled";
            nodes[id] = { ...n, status: cut ? "cancelled" : "skipped" };
          }
        }
        for (const [id, state] of Object.entries(edges)) if (state === "flowing") edges[id] = "done";
        break;
    }
  }
  return { ...patch, nodes, edges, waits };
}

// A run belongs to the workflow it started in.
useWorkflows.subscribe((s, prev) => {
  if (s.currentId !== prev.currentId) {
    void useRun.getState().cancel();
    useRun.getState().clear();
  }
});

/** The latest editor result belongs to a different executable draft. */
export function useStaleResult(): boolean {
  const draft = useRun((s) => isActive(s.status) || s.status === "idle" ? null : s.draft);
  return useGraph((s) => draft !== null && draft !== executableDraft(s.toWire()));
}
