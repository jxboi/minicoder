import { create } from "zustand";
import { api } from "../lib/ipc";
import type { JsonValue, OpenWait } from "../lib/types";
import { toast } from "./toast";
import { useWorkflows } from "./workflows";

interface WaitsState {
  /** Every open wait, oldest first, across workflows. */
  list: OpenWait[];
  /** Waits being answered, by `run\nkey`. */
  busy: Record<string, boolean>;
  refresh: () => Promise<void>;
  answer: (w: OpenWait, choice: string, comment?: string) => Promise<void>;
  /** Sends a Wait for answers node its answers; false (with a toast) if
   * they weren't taken. */
  submit: (w: OpenWait, data: Record<string, JsonValue>) => Promise<boolean>;
}

export const waitId = (w: OpenWait) => `${w.runId}\n${w.wait.key}`;

export const useWaits = create<WaitsState>()((set) => ({
  list: [],
  busy: {},

  refresh: async () => {
    try {
      set({ list: await api.listWaits() });
    } catch {
      // The run list still shows paused runs; this only adds the answers.
    }
  },

  answer: async (w, choice, comment) => {
    const id = waitId(w);
    set((s) => ({ busy: { ...s.busy, [id]: true } }));
    try {
      if (choice === "Approve" && w.wait.key.split("/").at(-1)?.startsWith("notion-write:") && !(await useWorkflows.getState().flush()))
        throw new Error("Save the draft before approving this Notion write.");
      await api.answerWait(w.runId, w.wait.key, { choice, comment });
    } catch (e) {
      toast(`Couldn't answer: ${e}`, 6000);
    } finally {
      set((s) => {
        const { [id]: _, ...busy } = s.busy;
        return { busy };
      });
      void useWaits.getState().refresh();
    }
  },

  submit: async (w, data) => {
    const id = waitId(w);
    set((s) => ({ busy: { ...s.busy, [id]: true } }));
    try {
      await api.answerWait(w.runId, w.wait.key, { data });
      return true;
    } catch (e) {
      toast(`Couldn't send the answers: ${e}`, 6000);
      return false;
    } finally {
      set((s) => {
        const { [id]: _, ...busy } = s.busy;
        return { busy };
      });
      void useWaits.getState().refresh();
    }
  },
}));

type Listener = () => void;
const listeners = new Set<Listener>();
let started = false;
let timer: ReturnType<typeof setTimeout> | null = null;

/** Calls `on` (debounced) whenever a run is saved or a wait opens or
 * closes; the waits list refreshes first. */
export function onRunsChanged(on: Listener): () => void {
  listeners.add(on);
  if (!started) {
    started = true;
    void useWaits.getState().refresh();
    void api.onRunsChanged(() => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        void useWaits.getState().refresh();
        listeners.forEach((l) => l());
      }, 120);
    });
  }
  return () => void listeners.delete(on);
}
