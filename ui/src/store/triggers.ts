import { create } from "zustand";
import { api } from "../lib/ipc";
import type { RunSummary, WorkflowTriggers } from "../lib/types";
import { useApp } from "./app";
import { usePreview } from "./preview";
import { toast } from "./toast";
import { useWorkflows } from "./workflows";

interface TriggersState {
  /** Enabled workflows' trigger states, by workflow id. */
  byWorkflow: Record<string, WorkflowTriggers>;
  /** Workflow ids switching on or off right now. */
  busy: Record<string, boolean>;
  /** When each workflow's triggers last started a run (for a pulse). */
  pulse: Record<string, number>;

  init: () => Promise<void>;
  retry: (workflowId: string) => Promise<void>;
  toggle: (workflowId: string) => Promise<void>;
}

const KIND_LABEL: Record<string, string> = {
  "trigger.schedule": "Schedule",
  "trigger.webhook": "Webhook",
  "trigger.form": "Form",
  "trigger.file_watch": "File watcher",
  "logic.call_workflow": "Sub-workflow",
};
export const triggerKindLabel = (kind: string) => KIND_LABEL[kind] ?? "Trigger";

let started = false;

export const useTriggers = create<TriggersState>()((set, get) => ({
  byWorkflow: {},
  busy: {},
  pulse: {},

  init: async () => {
    if (started) return;
    started = true;
    try {
      const all = await api.triggerStatuses();
      set({ byWorkflow: Object.fromEntries(all.map((s) => [s.workflowId, s])) });
    } catch (e) {
      toast(`Couldn't load triggers: ${e}`);
    }
    await api.onTriggers({ status: applyStatus, run: onRun });
  },

  retry: (id) => setEnabled(id, true),
  toggle: (id) => setEnabled(id, !get().byWorkflow[id]?.enabled),
}));

async function setEnabled(id: string, enable: boolean) {
  const { setState: set, getState: get } = useTriggers;
  if (get().busy[id]) return;
  set((s) => ({ busy: { ...s.busy, [id]: true } }));
  try {
    // Triggers run the saved graph: write pending edits first.
    const workflows = useWorkflows.getState();
    if (enable && workflows.currentId === id && !(await workflows.flush())) return;
    applyStatus(enable ? await api.enableTriggers(id) : await api.disableTriggers(id));
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), 6000);
  } finally {
    set((s) => ({ busy: { ...s.busy, [id]: false } }));
  }
}

function applyStatus(status: WorkflowTriggers) {
  useTriggers.setState((s) => {
    const prev = s.byWorkflow[status.workflowId];
    const byWorkflow = { ...s.byWorkflow };
    if (status.enabled) byWorkflow[status.workflowId] = status;
    else delete byWorkflow[status.workflowId];
    const fired = status.triggers.reduce((n, t) => n + t.fired, 0);
    const before = prev?.triggers.reduce((n, t) => n + t.fired, 0) ?? fired;
    return {
      byWorkflow,
      pulse: fired > before ? { ...s.pulse, [status.workflowId]: Date.now() } : s.pulse,
    };
  });
  useWorkflows.setState((s) => ({
    list: s.list.map((w) => (w.id === status.workflowId ? { ...w, triggersEnabled: status.enabled } : w)),
  }));
}

/** A trigger-started run finished: refresh the Preview history if it's this
 * workflow's, and say so if the user is elsewhere. */
function onRun(run: RunSummary) {
  const { currentId, list } = useWorkflows.getState();
  if (run.workflowId === currentId) void usePreview.getState().refresh();
  const watching = run.workflowId === currentId && useApp.getState().mode === "preview";
  if (run.status === "failed" || !watching) {
    const name = list.find((w) => w.id === run.workflowId)?.name ?? "A workflow";
    const what = run.trigger ? triggerKindLabel(run.trigger.kind).toLowerCase() : "trigger";
    toast(run.status === "failed" ? `${name}: ${what} run failed${run.error ? ` (${run.error})` : ""}` : `${name} ran from its ${what}`);
  }
}

/** Overall state for a workflow's indicator dot. */
export type TriggerHealth = "off" | "active" | "running" | "error";
export function healthOf(s: WorkflowTriggers | undefined): TriggerHealth {
  if (!s?.enabled) return "off";
  if (s.running > 0) return "running";
  if (s.triggers.some((t) => t.state === "error")) return "error";
  return "active";
}

/** "in 3 h", "in 12 min", "in 40 s". */
export function untilText(at: number, now = Date.now()): string {
  const s = Math.round((at - now) / 1000);
  if (s < 60) return `in ${Math.max(0, s)} s`;
  if (s < 3600) return `in ${Math.round(s / 60)} min`;
  if (s < 86_400 * 2) return `in ${Math.round(s / 3600)} h`;
  return `in ${Math.round(s / 86_400)} days`;
}

/** "Mon 09:00", or a date further out. */
export function whenText(at: number): string {
  const d = new Date(at);
  const days = (at - Date.now()) / 86_400_000;
  const time = d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  if (days < 6) return `${d.toLocaleDateString(undefined, { weekday: "short" })} ${time}`;
  return `${d.toLocaleDateString(undefined, { month: "short", day: "numeric" })} ${time}`;
}
