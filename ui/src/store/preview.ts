import { create } from "zustand";
import { errorMessage } from "../lib/errors";
import { api } from "../lib/ipc";
import type { JsonValue, RunRecord, RunSummary } from "../lib/types";
import { fieldError, formFields, initialValue, manualFields, typedValue, type FieldValue, type FormField } from "../lib/form-fields";
import { useApp } from "./app";
import { useGraph, type FlowNode, type Ports } from "./graph";
import { fromTrace, isActive, useRun, type EdgeRun, type NodeRun } from "./run";
import { toast } from "./toast";
import { onRunsChanged } from "./waits";
import { useWorkflows } from "./workflows";

export type { FormField } from "../lib/form-fields";
export { fieldError } from "../lib/form-fields";

/** A past run opened from the history, with its traces in live-run shape. */
export interface OpenedRun {
  record: RunRecord;
  nodes: Record<string, NodeRun>;
  edges: Record<string, EdgeRun>;
}

interface PreviewState {
  runs: RunSummary[];
  loaded: boolean;
  historyError: string | null;
  /** A past run being looked at; null shows the live (or last) run. */
  opened: OpenedRun | null;
  /** The node whose trace shows on the right. */
  selected: string | null;
  /** Run ids ticked for comparison (at most two). */
  picked: string[];
  /** Two runs side by side. */
  comparing: [RunRecord, RunRecord] | null;
  /** Form values by workflow, then by field name (as typed). */
  values: Record<string, Record<string, FieldValue>>;

  refresh: () => Promise<void>;
  open: (id: string) => Promise<void>;
  close: () => void;
  remove: (id: string) => Promise<void>;
  select: (id: string | null) => void;
  togglePick: (id: string) => void;
  compare: () => Promise<void>;
  closeCompare: () => void;
  setValue: (name: string, value: FieldValue) => void;
  resetValues: () => void;
}

const VALUES_KEY = "minicoder.preview.values";
const readValues = () => {
  try {
    return JSON.parse(localStorage.getItem(VALUES_KEY) ?? "{}");
  } catch {
    return {};
  }
};

const isFinished = (s: RunRecord["status"]) => s !== "running" && s !== "waiting";

function openedFrom(record: RunRecord): OpenedRun {
  const nodes = Object.fromEntries(Object.entries(record.nodes).map(([id, trace]) => {
    const node = fromTrace(trace);
    if (!isFinished(record.status) && trace.status === "skipped" && trace.durationMs === undefined) {
      node.status = trace.startedMs === undefined ? "queued" : "running";
    }
    return [id, node];
  }));
  const edges: Record<string, EdgeRun> = {};
  for (const e of record.workflow.edges) {
    const src = nodes[e.source];
    const dst = nodes[e.target];
    if (src?.status === "done" && dst && dst.status !== "skipped" && dst.status !== "queued") edges[e.id] = "done";
  }
  return { record, nodes, edges };
}

let historyRequest = 0;

export const usePreview = create<PreviewState>()((set, get) => ({
  runs: [],
  loaded: false,
  historyError: null,
  opened: null,
  selected: null,
  picked: [],
  comparing: null,
  values: readValues(),

  refresh: async () => {
    const id = useWorkflows.getState().currentId;
    if (!id) return;
    const request = ++historyRequest;
    set({ historyError: null });
    try {
      const runs = await api.listRuns(id);
      if (request === historyRequest) set({ runs, loaded: true });
    } catch (e) {
      if (request === historyRequest) set({ historyError: errorMessage(e) });
    }
  },

  open: async (id) => {
    if (get().opened?.record.id === id) return;
    try {
      const record = await api.loadRun(id);
      set({ opened: openedFrom(record), comparing: null });
    } catch (e) {
      toast(`Couldn't open that run: ${e}`);
    }
  },

  close: () => set({ opened: null }),

  remove: async (id) => {
    try {
      await api.deleteRun(id);
    } catch (e) {
      toast(`Couldn't delete the run: ${e}`);
      return;
    }
    set((s) => ({
      runs: s.runs.filter((r) => r.id !== id),
      picked: s.picked.filter((p) => p !== id),
      opened: s.opened?.record.id === id ? null : s.opened,
    }));
  },

  select: (selected) => set({ selected }),

  togglePick: (id) =>
    set((s) => ({
      picked: s.picked.includes(id) ? s.picked.filter((p) => p !== id) : [...s.picked, id].slice(-2),
    })),

  compare: async () => {
    const [a, b] = get().picked;
    if (!a || !b) return;
    try {
      const [ra, rb] = await Promise.all([api.loadRun(a), api.loadRun(b)]);
      // Older on the left.
      set({ comparing: ra.startedAt <= rb.startedAt ? [ra, rb] : [rb, ra] });
    } catch (e) {
      toast(`Couldn't compare: ${e}`);
    }
  },

  closeCompare: () => set({ comparing: null }),

  setValue: (name, value) => {
    const wf = useWorkflows.getState().currentId;
    if (!wf) return;
    set((s) => ({ values: { ...s.values, [wf]: { ...s.values[wf], [name]: value } } }));
    persistValues();
  },

  resetValues: () => {
    const wf = useWorkflows.getState().currentId;
    if (!wf) return;
    set((s) => {
      const { [wf]: _, ...rest } = s.values;
      return { values: rest };
    });
    persistValues();
  },
}));

let persistTimer: ReturnType<typeof setTimeout> | null = null;
function persistValues() {
  if (persistTimer) clearTimeout(persistTimer);
  persistTimer = setTimeout(() => localStorage.setItem(VALUES_KEY, JSON.stringify(usePreview.getState().values)), 300);
}

/** The workflow's first Form or Manual trigger: its fields are the Preview form. */
export function triggerOf(nodes: FlowNode[]): FlowNode | undefined {
  return nodes.find((n) => n.data.kind === "trigger.form" || n.data.kind === "trigger.manual");
}

export function fieldsOf(trigger: FlowNode | undefined): FormField[] {
  if (!trigger) return [];
  const raw = trigger.data.config.fields;
  return trigger.data.kind === "trigger.form" ? formFields(raw) : manualFields(raw);
}

/** The value a field shows: what was typed, else its test value. */
export function fieldValue(f: FormField, typed: Record<string, FieldValue> | undefined): FieldValue {
  return initialValue(f, typed && Object.hasOwn(typed, f.name) ? typed[f.name] : f.value);
}

/** The run payload: every field, typed. Null if any field is invalid. */
export function buildInput(fields: FormField[], typed: Record<string, FieldValue> | undefined): Ports | null {
  const out: Ports = Object.create(null);
  for (const f of fields) {
    const v = fieldValue(f, typed);
    if (fieldError(f, v)) return null;
    out[f.name] = typedValue(f, v);
  }
  return out;
}

/** Run uses the current Preview inputs from either screen. */
export function runFromForm() {
  const run = useRun.getState();
  if (isActive(run.status)) return void run.cancel();
  const wf = useWorkflows.getState().currentId;
  const fields = fieldsOf(triggerOf(useGraph.getState().nodes));
  const input = buildInput(fields, wf ? usePreview.getState().values[wf] : undefined);
  if (!input) {
    toast("Fix the highlighted inputs first");
    return;
  }
  usePreview.setState({ opened: null, comparing: null });
  void run.start({ input: fields.length ? input : null });
}

/** Opens a saved run on the Preview page, switching to its workflow: a
 * Call workflow node's child run, or the run that called this one. */
export async function openRun(runId: string) {
  let record: RunRecord;
  try {
    record = await api.loadRun(runId);
  } catch (e) {
    toast(`Couldn't open that run: ${e}`);
    return;
  }
  await useWorkflows.getState().open(record.workflowId);
  if (useWorkflows.getState().currentId !== record.workflowId) return;
  useApp.getState().setMode("preview");
  usePreview.setState({ opened: openedFrom(record), comparing: null });
}

/** The child run a Call workflow node's outputs point at. */
export function childRunOf(outputs: Ports | undefined | null): string | null {
  const run = outputs?.run as { runId?: unknown } | undefined;
  return typeof run?.runId === "string" ? run.runId : null;
}

/** Current Preview form values in run-input shape (or null with no fields). */
export function snapshotFormInput(fields: FormField[], typed: Record<string, FieldValue> | undefined): Ports | null {
  if (fields.length === 0) return null;
  const out: Ports = Object.create(null);
  for (const f of fields) out[f.name] = typedValue(f, fieldValue(f, typed));
  return out;
}

function asFieldValue(f: FormField, raw: JsonValue | undefined): FieldValue {
  if (raw == null) return f.type === "checkbox" ? false : f.type === "multiple" ? [] : "";
  if (typeof raw === "boolean") return initialValue(f, raw);
  if (Array.isArray(raw)) return initialValue(f, raw.map((x) => String(x ?? "")));
  return initialValue(f, String(raw));
}

/** Copies a past run's inputs into Preview's editable Inputs form (#215). */
export function applyRunInputToForm(input: JsonValue) {
  if (!input || typeof input !== "object" || Array.isArray(input)) return;
  const fields = fieldsOf(triggerOf(useGraph.getState().nodes));
  const p = usePreview.getState();
  for (const f of fields) {
    if (!Object.hasOwn(input, f.name)) continue;
    p.setValue(f.name, asFieldValue(f, (input as Record<string, JsonValue>)[f.name]));
  }
}

/** Runs again with a past run's input. */
export async function replay(id: string) {
  try {
    const record = usePreview.getState().opened?.record.id === id ? usePreview.getState().opened!.record : await api.loadRun(id);
    usePreview.setState({ opened: null, comparing: null });
    void useRun.getState().start({ input: record.input, replayed: true });
  } catch (e) {
    toast(`Couldn't replay: ${e}`);
  }
}

/** Runs `nodeId` and everything after it again, reusing the shown run's
 * outputs for the rest. */
export function rerunFrom(nodeId: string) {
  const opened = usePreview.getState().opened;
  const run = useRun.getState();
  if (isActive(run.status)) return;
  const nodes = opened?.nodes ?? run.nodes;
  const reuse: Record<string, Ports> = {};
  for (const [id, n] of Object.entries(nodes)) if (n.status === "done" && n.outputs) reuse[id] = n.outputs;
  const input = opened ? opened.record.input : run.input;
  usePreview.setState({ opened: null, comparing: null });
  void run.start({ input, from: nodeId, reuse });
}

// History follows the open workflow, and gains each run as it ends.
useWorkflows.subscribe((s, prev) => {
  if (s.currentId !== prev.currentId) {
    historyRequest++;
    usePreview.setState({ runs: [], loaded: false, historyError: null, opened: null, selected: null, picked: [], comparing: null });
    if (useApp.getState().mode === "preview") void usePreview.getState().refresh();
  }
});
useRun.subscribe((s, prev) => {
  if (isActive(prev.status) && !isActive(s.status)) void usePreview.getState().refresh();
});
useApp.subscribe((s, prev) => {
  if (s.mode === "preview" && prev.mode !== "preview") void usePreview.getState().refresh();
});
// Paused runs show in history as they pause, and an opened run that is
// still going (picked up after a restart, say) follows along.
onRunsChanged(() => {
  const p = usePreview.getState();
  if (useApp.getState().mode === "preview") void p.refresh();
  const opened = p.opened?.record;
  if (opened && !isFinished(opened.status)) {
    void api
      .loadRun(opened.id)
      .then((record) => {
        if (usePreview.getState().opened?.record.id === record.id) usePreview.setState({ opened: openedFrom(record) });
      })
      .catch(() => {});
  }
});
