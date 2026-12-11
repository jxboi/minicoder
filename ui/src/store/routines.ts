import { create } from "zustand";
import { api } from "../lib/ipc";
import type { LabelProposal, PublishCheck, RoutineRun, RoutineStatus } from "../lib/types";
import { decideLabel, useInbox } from "./inbox";
import { useTests } from "./tests";
import { toast } from "./toast";
import { useWorkflows } from "./workflows";

/** Published routines (docs/PUBLISHED-ROUTINES-PLAN.md): Publish, Pause,
 * Resume, Live and History for the open workflow. The background runner
 * is another process, so nothing is pushed: the status is polled. */
interface RoutinesState {
  /** Live status by workflow id. */
  byWorkflow: Record<string, RoutineStatus>;
  /** History by workflow id, newest first. */
  history: Record<string, RoutineRun[]>;
  /** Label suggestions by workflow id, newest first (digest Phase 4). */
  labels: Record<string, LabelProposal[]>;
  /** The suggestion being decided, by id. */
  deciding: Record<string, boolean | undefined>;
  /** A control in flight ("publish", "pause", …), by workflow id. */
  busy: Record<string, string | undefined>;
  repairing: boolean;
  /** While Publish runs a workflow's saved tests: how many (Phase 7). */
  testing: Record<string, number | undefined>;
  /** The last publish check that stopped a publish, by workflow id: which
   * test failed, or what changed while they ran. Cleared by the next
   * publish that goes through, or dismissed. */
  checks: Record<string, PublishCheck | undefined>;

  load: (workflowId: string, withHistory?: boolean) => Promise<void>;
  /** Publishes the draft; with saved tests, only once they pass on it. */
  publish: (workflowId: string) => Promise<void>;
  dismissCheck: (workflowId: string) => void;
  pause: (workflowId: string) => Promise<void>;
  resume: (workflowId: string) => Promise<void>;
  unpublish: (workflowId: string) => Promise<void>;
  rerun: (workflowId: string, runId: string) => Promise<void>;
  repair: (workflowId: string) => Promise<void>;
  /** Approves or skips a suggested label, then reloads Live and History. */
  decideLabel: (workflowId: string, id: string, approve: boolean) => Promise<void>;
  /** The Routine popover's last tab per workflow, kept across closing it (#329). */
  panelTab: Record<string, "live" | "history">;
  setPanelTab: (workflowId: string, tab: "live" | "history") => void;
  /** The workflow whose published History is docked beside the canvas or
   * Preview, or null (#329). */
  docked: string | null;
  setDocked: (workflowId: string | null) => void;
}

export const useRoutines = create<RoutinesState>()((set, get) => {
  const control = async (workflowId: string, what: string, call: () => Promise<RoutineStatus>, done?: (s: RoutineStatus) => string) => {
    if (get().busy[workflowId]) return;
    set((s) => ({ busy: { ...s.busy, [workflowId]: what } }));
    try {
      const status = await call();
      set((s) => ({ byWorkflow: { ...s.byWorkflow, [workflowId]: status } }));
      if (done) toast(done(status));
      void get().load(workflowId, true);
    } catch (e) {
      toast(String(e), 7000);
    } finally {
      set((s) => ({ busy: { ...s.busy, [workflowId]: undefined } }));
    }
  };

  return {
    byWorkflow: {},
    history: {},
    labels: {},
    deciding: {},
    busy: {},
    repairing: false,
    testing: {},
    checks: {},
    panelTab: {},
    setPanelTab: (workflowId, tab) => set((s) => ({ panelTab: { ...s.panelTab, [workflowId]: tab } })),
    docked: null,
    setDocked: (docked) => set({ docked }),

    load: async (workflowId, withHistory = false) => {
      try {
        const [status, history] = await Promise.all([
          api.routineStatus(workflowId),
          withHistory ? api.routineHistory(workflowId) : Promise.resolve(null),
        ]);
        // Only a published routine's digests save suggestions.
        const labels = status.revision ? await api.labelProposals(workflowId).catch(() => null) : [];
        set((s) => ({
          byWorkflow: { ...s.byWorkflow, [workflowId]: status },
          history: history ? { ...s.history, [workflowId]: history } : s.history,
          labels: labels ? { ...s.labels, [workflowId]: labels } : s.labels,
        }));
      } catch {
        // A workflow that was just deleted, or the server going away: the
        // next poll tries again.
      }
    },

    publish: async (id) => {
      if (get().busy[id]) return;
      set((s) => ({ busy: { ...s.busy, [id]: "publish" } }));
      try {
        // The runner runs what's saved: write pending edits first.
        if (!(await useWorkflows.getState().flush())) return;
        await useTests.getState().load(id);
        const tests = useTests.getState().byWorkflow[id]?.length ?? 0;
        if (tests > 0) set((s) => ({ testing: { ...s.testing, [id]: tests } }));
        const result = await api.publishRoutine(id);
        set((s) => ({
          byWorkflow: { ...s.byWorkflow, [id]: result.status },
          checks: { ...s.checks, [id]: result.published ? undefined : result.check },
        }));
        if (result.published) {
          const s = result.status;
          toast(
            `Published revision ${s.revision?.number}${result.check ? ` after ${result.check.message}` : ""}. ${
              s.runner.online || s.runner.agent.state === "running"
                ? "The runner keeps it going with Minicoder closed."
                : "The runner isn't going yet: see Live."
            }`,
          );
        }
        void get().load(id, true);
      } catch (e) {
        toast(String(e), 7000);
      } finally {
        set((s) => ({ busy: { ...s.busy, [id]: undefined }, testing: { ...s.testing, [id]: undefined } }));
      }
    },
    dismissCheck: (id) => set((s) => ({ checks: { ...s.checks, [id]: undefined } })),
    pause: (id) => control(id, "pause", () => api.pauseRoutine(id), () => "Paused: no new runs until you resume it."),
    resume: (id) => control(id, "resume", () => api.resumeRoutine(id), () => "Resumed from now."),
    unpublish: (id) =>
      control(id, "unpublish", () => api.unpublishRoutine(id), () => "Unpublished: its History and revisions stay."),
    rerun: async (workflowId, runId) => {
      try {
        const queued = await api.rerunRoutine(runId);
        toast(`Queued a rerun on revision ${queued.revision}.`);
        await get().load(workflowId, true);
      } catch (e) {
        toast(String(e), 7000);
      }
    },
    repair: async (workflowId) => {
      if (get().repairing) return;
      set({ repairing: true });
      try {
        const runner = await api.repairRunner();
        toast(runner.agent.detail);
        await get().load(workflowId, true);
      } catch (e) {
        toast(String(e), 7000);
      } finally {
        set({ repairing: false });
      }
    },

    decideLabel: async (workflowId, id, approve) => {
      if (get().deciding[id]) return;
      set((s) => ({ deciding: { ...s.deciding, [id]: true } }));
      const p = await decideLabel({ id }, approve);
      if (p) {
        set((s) => ({
          labels: {
            ...s.labels,
            [workflowId]: (s.labels[workflowId] ?? []).map((x) => (x.id === id ? p : x)),
          },
        }));
      }
      await get().load(workflowId, true);
      // Inbox and its count show the same suggestion.
      void useInbox.getState().refresh();
      set((s) => ({ deciding: { ...s.deciding, [id]: undefined } }));
    },
  };
});

/** The dot and word for a routine in the top bar. */
export type RoutineHealth = "draft" | "live" | "paused" | "offline";
export function routineHealth(s: RoutineStatus | undefined): RoutineHealth {
  if (!s?.revision) return "draft";
  if (s.pausedAt != null) return "paused";
  if (!s.runner.online) return "offline";
  return "live";
}
