import { create } from "zustand";
import { api } from "../lib/ipc";
import type { RoutineRun, RoutineStatus } from "../lib/types";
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
  /** A control in flight ("publish", "pause", …), by workflow id. */
  busy: Record<string, string | undefined>;
  repairing: boolean;

  load: (workflowId: string, withHistory?: boolean) => Promise<void>;
  publish: (workflowId: string) => Promise<void>;
  pause: (workflowId: string) => Promise<void>;
  resume: (workflowId: string) => Promise<void>;
  unpublish: (workflowId: string) => Promise<void>;
  rerun: (workflowId: string, runId: string) => Promise<void>;
  repair: (workflowId: string) => Promise<void>;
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
    busy: {},
    repairing: false,

    load: async (workflowId, withHistory = false) => {
      try {
        const [status, history] = await Promise.all([
          api.routineStatus(workflowId),
          withHistory ? api.routineHistory(workflowId) : Promise.resolve(null),
        ]);
        set((s) => ({
          byWorkflow: { ...s.byWorkflow, [workflowId]: status },
          history: history ? { ...s.history, [workflowId]: history } : s.history,
        }));
      } catch {
        // A workflow that was just deleted, or the server going away: the
        // next poll tries again.
      }
    },

    publish: (id) =>
      control(
        id,
        "publish",
        async () => {
          // The runner runs what's saved: write pending edits first.
          await useWorkflows.getState().flush();
          return api.publishRoutine(id);
        },
        (s) =>
          `Published revision ${s.revision?.number}. ${
            s.runner.online || s.runner.agent.state === "running"
              ? "The runner keeps it going with Minicoder closed."
              : "The runner isn't going yet: see Live."
          }`,
      ),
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
