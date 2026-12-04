import { create } from "zustand";
import { api } from "../lib/ipc";
import type { WorkflowSummary } from "../lib/types";
import { toast } from "./toast";
import { useApp } from "./app";
import { useGraph } from "./graph";

const LAST_KEY = "minicoder.lastWorkflow";
const SAVE_DELAY_MS = 400;
export const DEFAULT_NAME = "Untitled workflow";

export type SaveState = "saved" | "pending" | "saving" | "error";

interface WorkflowsState {
  list: WorkflowSummary[];
  currentId: string | null;
  saveState: SaveState;
  ready: boolean;

  init: () => Promise<void>;
  refresh: () => Promise<void>;
  /** Opens a workflow (leaving Inbox for it, unless `keepInbox`). */
  open: (id: string, keepInbox?: boolean) => Promise<void>;
  create: (name?: string) => Promise<string | null>;
  rename: (id: string, name: string) => Promise<void>;
  remove: (id: string) => Promise<void>;
  /** Write any pending change now (before switching or quitting). */
  flush: () => Promise<void>;
}

let timer: ReturnType<typeof setTimeout> | null = null;
let saving: Promise<void> = Promise.resolve();

function uniqueName(base: string, list: WorkflowSummary[]) {
  const taken = new Set(list.map((w) => w.name));
  if (!taken.has(base)) return base;
  for (let i = 2; ; i++) if (!taken.has(`${base} ${i}`)) return `${base} ${i}`;
}

async function save() {
  const { currentId: id, list } = useWorkflows.getState();
  const current = list.find((w) => w.id === id);
  if (!id || !current) return;
  useWorkflows.setState({ saveState: "saving" });
  const graph = useGraph.getState().toWire();
  try {
    await api.saveWorkflow({ id, name: current.name, ...graph });
    useWorkflows.setState((s) => ({
      saveState: s.saveState === "saving" ? "saved" : s.saveState,
      list: [
        { ...current, nodeCount: graph.nodes.length, updatedAt: Date.now() },
        ...s.list.filter((w) => w.id !== id),
      ],
    }));
  } catch (e) {
    useWorkflows.setState({ saveState: "error" });
    toast(`Couldn't save: ${e}`);
  }
}

/** Runs a pending save now; resolves once every save has finished. */
async function flushSaves() {
  if (timer) {
    clearTimeout(timer);
    timer = null;
    saving = saving.then(save);
  }
  await saving;
}

export const useWorkflows = create<WorkflowsState>()((set, get) => {
  return {
    list: [],
    currentId: null,
    saveState: "saved",
    ready: false,

    init: async () => {
      try {
        const list = await api.listWorkflows();
        set({ list });
        const last = localStorage.getItem(LAST_KEY);
        const target = list.find((w) => w.id === last) ?? list[0];
        if (target) await get().open(target.id, true);
        else await get().create();
      } catch (e) {
        toast(`Couldn't load workflows: ${e}`);
      }
      set({ ready: true });
    },

    refresh: async () => set({ list: await api.listWorkflows() }),

    open: async (id, keepInbox = false) => {
      if (!keepInbox) useApp.getState().setInbox(false);
      if (id === get().currentId) return;
      await get().flush();
      try {
        const wf = await api.loadWorkflow(id);
        useGraph.getState().load(wf);
        set({ currentId: id, saveState: "saved" });
        localStorage.setItem(LAST_KEY, id);
      } catch (e) {
        toast(`Couldn't open workflow: ${e}`);
      }
    },

    create: async (name) => {
      try {
        const wf = await api.createWorkflow(name ?? uniqueName(DEFAULT_NAME, get().list));
        set((s) => ({ list: [{ id: wf.id, name: wf.name, updatedAt: Date.now(), nodeCount: 0, triggersEnabled: false }, ...s.list] }));
        await get().open(wf.id);
        return wf.id;
      } catch (e) {
        toast(`Couldn't create workflow: ${e}`);
        return null;
      }
    },

    rename: async (id, raw) => {
      const name = raw.trim() || DEFAULT_NAME;
      const prev = get().list;
      set({ list: prev.map((w) => (w.id === id ? { ...w, name } : w)) });
      try {
        await api.renameWorkflow(id, name);
      } catch (e) {
        set({ list: prev });
        toast(`Couldn't rename: ${e}`);
      }
    },

    remove: async (id) => {
      if (id === get().currentId && timer) {
        clearTimeout(timer);
        timer = null;
      }
      try {
        await saving;
        await api.deleteWorkflow(id);
      } catch (e) {
        toast(`Couldn't delete: ${e}`);
        return;
      }
      const list = get().list.filter((w) => w.id !== id);
      set({ list });
      if (id === get().currentId) {
        set({ currentId: null });
        // Deleting from the sidebar doesn't leave Inbox.
        if (list[0]) await get().open(list[0].id, true);
        else await get().create();
      }
    },

    flush: flushSaves,
  };
});

// Debounced autosave: every undoable change bumps `revision`.
useGraph.subscribe((s, prev) => {
  if (s.revision === prev.revision) return;
  useWorkflows.setState({ saveState: "pending" });
  if (timer) clearTimeout(timer);
  timer = setTimeout(() => void flushSaves(), SAVE_DELAY_MS);
});

// Leaving the app (or just the window) writes immediately.
window.addEventListener("blur", () => void useWorkflows.getState().flush());
document.addEventListener("visibilitychange", () => void useWorkflows.getState().flush());
window.addEventListener("pagehide", () => void useWorkflows.getState().flush());
