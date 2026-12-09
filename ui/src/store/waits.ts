import { create } from "zustand";
import type { FieldValue } from "../lib/form-fields";
import { api } from "../lib/ipc";
import type { JsonValue, OpenWait } from "../lib/types";
import { toast } from "./toast";
import { useWorkflows } from "./workflows";

/** What Inbox keeps after a decision there: the decision, and the exact run
 * to see what happened next. The run's own outcome is separate (#263). */
export interface DecisionReceipt {
  id: string;
  runId: string;
  workflow?: string;
  /** "Approved", "Rejected" or "Chose “X”". */
  decision: string;
  at: number;
}

/** How Inbox words a decision it recorded (#263). */
export function decisionWord(choice: string, options: string[]): string {
  if (/^reject/i.test(choice)) return "Rejected";
  if (/^approve/i.test(choice) || (options[0] === choice && options.length <= 2)) return "Approved";
  return `Chose “${choice}”`;
}

interface WaitsState {
  /** Every open wait, oldest first, across workflows. */
  list: OpenWait[];
  /** Waits being answered, by `run\nkey`. */
  busy: Record<string, boolean>;
  drafts: Record<string, Record<string, FieldValue>>;
  editDraft: (id: string, field: string, value: FieldValue) => void;
  refresh: () => Promise<void>;
  /** True when the answer was taken. */
  answer: (w: OpenWait, choice: string, comment?: string) => Promise<boolean>;
  /** Decisions made in Inbox, newest first (#263). */
  receipts: DecisionReceipt[];
  addReceipt: (r: Omit<DecisionReceipt, "id" | "at">) => void;
  dismissReceipt: (id: string) => void;
  /** Sends a Wait for answers node its answers; false (with a toast) if
   * they weren't taken. */
  submit: (w: OpenWait, data: Record<string, JsonValue>) => Promise<boolean>;
}

export const waitId = (w: OpenWait) => `${w.runId}\n${w.wait.key}`;

let refreshTicket = 0;

export const useWaits = create<WaitsState>()((set) => ({
  list: [],
  busy: {},
  drafts: {},
  receipts: [],
  addReceipt: (r) =>
    set((s) => ({
      receipts: [{ ...r, id: `${r.runId}:${Date.now()}`, at: Date.now() }, ...s.receipts.filter((x) => x.runId !== r.runId)].slice(0, 3),
    })),
  dismissReceipt: (id) => set((s) => ({ receipts: s.receipts.filter((r) => r.id !== id) })),
  editDraft: (id, field, value) => set((s) => ({ drafts: { ...s.drafts, [id]: { ...s.drafts[id], [field]: value } } })),

  refresh: async () => {
    try {
      const ticket = ++refreshTicket;
      const list = await api.listWaits();
      if (ticket !== refreshTicket) return;
      const open = new Set(list.map(waitId));
      set((s) => ({ list, drafts: Object.fromEntries(Object.entries(s.drafts).filter(([id]) => open.has(id))) }));
    } catch {
      // The run list still shows paused runs; this only adds the answers.
    }
  },

  answer: async (w, choice, comment) => {
    const id = waitId(w);
    set((s) => ({ busy: { ...s.busy, [id]: true } }));
    try {
      const key = w.wait.key.split("/").at(-1);
      if (choice !== "Reject" && choice !== "Cancel" && key?.startsWith("notion-write:") && !key.startsWith("notion-write:destination:") && !(await useWorkflows.getState().flush()))
        throw new Error("Save the draft before approving this Notion write.");
      await api.answerWait(w.runId, w.wait.key, { choice, comment });
      return true;
    } catch (e) {
      toast(`Couldn't answer: ${e}`, 6000);
      return false;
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
      set((s) => {
        const { [id]: _, ...drafts } = s.drafts;
        return { drafts };
      });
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
