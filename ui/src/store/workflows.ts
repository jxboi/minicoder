import { create } from "zustand";
import { api } from "../lib/ipc";
import { errorMessage } from "../lib/errors";
import type { Workflow, WorkflowSummary } from "../lib/types";
import { toast } from "./toast";
import { useApp } from "./app";
import { onWorkflowRename, useGraph } from "./graph";

const LAST_KEY = "minicoder.lastWorkflow";
const SAVE_DELAY_MS = 400;
export const DEFAULT_NAME = "Untitled workflow";

export type SaveState = "saved" | "pending" | "saving" | "error";

interface WorkflowsState {
  list: WorkflowSummary[];
  currentId: string | null;
  saveState: SaveState;
  startup: { status: "loading" | "loaded" } | { status: "failed"; message: string };
  retryStartup: () => Promise<void>;

  init: () => Promise<void>;
  refresh: () => Promise<void>;
  /** Opens a workflow (leaving Inbox for it, unless `keepInbox`). */
  open: (id: string, keepInbox?: boolean) => Promise<void>;
  create: (name?: string) => Promise<string | null>;
  rename: (id: string, name: string) => Promise<void>;
  remove: (id: string) => Promise<void>;
  /** Write any pending change now (before switching or quitting). */
  flush: () => Promise<boolean>;
}

let timer: ReturnType<typeof setTimeout> | null = null;
let saving: Promise<boolean> | null = null;
let navigation = 0;
let starting: Promise<void> | null = null;
const deleting = new Set<string>();

function uniqueName(base: string, list: WorkflowSummary[]) {
  const taken = new Set(list.map((w) => w.name));
  if (!taken.has(base)) return base;
  for (let i = 2; ; i++) if (!taken.has(`${base} ${i}`)) return `${base} ${i}`;
}

function cancelTimer() {
  if (timer !== null) clearTimeout(timer);
  timer = null;
}

async function save(id: string) {
  const current = useWorkflows.getState().list.find((w) => w.id === id);
  if (!current) return false;
  const { revision, toWire } = useGraph.getState();
  const graph = toWire();
  useWorkflows.setState({ saveState: "saving" });
  try {
    await api.saveWorkflow({ id, name: current.name, ...graph });
    useWorkflows.setState((s) => ({
      saveState: revision === useGraph.getState().revision ? "saved" : "pending",
      list: s.list.map((w) => w.id === id ? { ...w, nodeCount: graph.nodes.length, updatedAt: Date.now() } : w)
        .sort((a, b) => b.updatedAt - a.updatedAt),
    }));
    return true;
  } catch (e) {
    useWorkflows.setState({ saveState: "error" });
    toast(`Couldn't save: ${e}`);
    return false;
  }
}

/** Share an in-flight write and drain any edits made while it was pending. */
async function flushSaves() {
  const { currentId } = useWorkflows.getState();
  while (currentId && useWorkflows.getState().currentId === currentId) {
    cancelTimer();
    if (deleting.has(currentId)) return false;
    if (useWorkflows.getState().saveState === "saved") break;
    saving ??= save(currentId).finally(() => { saving = null; });
    if (!(await saving)) return false;
  }
  return true;
}

async function activate(workflow: Workflow, request: number, created?: WorkflowSummary) {
  // Loading the destination leaves the old canvas editable. Recheck at the
  // point of replacement so even edits made during the load are included.
  while (request === navigation && !deleting.has(workflow.id)) {
    const { list, saveState } = useWorkflows.getState();
    if (!created && !list.some((w) => w.id === workflow.id)) return false;
    if (saveState === "saved") {
      useGraph.getState().load(workflow);
      useWorkflows.setState({ currentId: workflow.id, list: created ? [created, ...list] : list });
      try {
        localStorage.setItem(LAST_KEY, workflow.id);
      } catch {
        // Remembering the last selection is optional when storage is full.
      }
      return true;
    }
    if (!(await flushSaves())) return false;
  }
  return false;
}

export const useWorkflows = create<WorkflowsState>()((set, get) => {
  return {
    list: [],
    currentId: null,
    saveState: "saved",
    startup: { status: "loading" },

    retryStartup: async () => {
      if (get().startup.status !== "failed") return;
      await get().init();
    },

    init: () => {
      starting ??= (async () => {
        const request = navigation;
        set({ startup: { status: "loading" } });
        try {
          const list = await api.listWorkflows();
          const navigated = request !== navigation;
          set((s) => ({
            list: navigated ? [...s.list, ...list.filter((w) => !s.list.some((known) => known.id === w.id))] : list,
          }));
          if (!navigated && !get().currentId) {
            const last = localStorage.getItem(LAST_KEY);
            const target = list.find((w) => w.id === last) ?? list[0];
            if (target) await get().open(target.id, true);
            // An empty workspace starts in Chat. Create a graph only on demand.
          }
          set({ startup: { status: "loaded" } });
        } catch (e) {
          set({ startup: { status: "failed", message: errorMessage(e) } });
        }
      })().finally(() => { starting = null; });
      return starting;
    },

    refresh: async () => set({ list: await api.listWorkflows() }),

    open: async (id, keepInbox = false) => {
      const request = ++navigation;
      if (!keepInbox) useApp.getState().setInbox(false);
      if (id === get().currentId || deleting.has(id)) return;
      try {
        if (!(await flushSaves()) || request !== navigation) return;
        const wf = await api.loadWorkflow(id);
        await activate(wf, request);
      } catch (e) {
        toast(`Couldn't open workflow: ${e}`);
      }
    },

    create: async (name) => {
      const request = ++navigation;
      try {
        if (!(await flushSaves()) || request !== navigation) return null;
        const wf = await api.createWorkflow(name ?? uniqueName(DEFAULT_NAME, get().list));
        const summary = { id: wf.id, name: wf.name, updatedAt: Date.now(), nodeCount: 0, triggersEnabled: false };
        if (!(await activate(wf, request, summary))) {
          await api.deleteWorkflow(wf.id);
          return null;
        }
        // A new workflow starts empty, and Preview has nothing to show until
        // the first node is added, so open it where that can happen.
        useApp.getState().setInbox(false);
        useApp.getState().setMode("editor");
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
      if (deleting.has(id)) return;
      deleting.add(id);
      if (id === get().currentId) {
        ++navigation;
        cancelTimer();
      }
      try {
        if (id === get().currentId) await saving;
        await api.deleteWorkflow(id);
      } catch (e) {
        toast(`Couldn't delete: ${e}`);
        if (id === get().currentId && get().saveState !== "saved") set({ saveState: "error" });
        return;
      } finally {
        deleting.delete(id);
      }
      const list = get().list.filter((w) => w.id !== id);
      set({ list });
      if (id === get().currentId) {
        cancelTimer();
        useGraph.getState().load({ id: "", name: "", nodes: [], edges: [] });
        set({ currentId: null, saveState: "saved" });
        if (list[0]) await get().open(list[0].id, true);
        else await get().create();
      }
    },

    flush: flushSaves,
  };
});

// Debounced autosave: every undoable change bumps `revision`.
useGraph.subscribe((s, prev) => {
  const { currentId } = useWorkflows.getState();
  if (s.revision === prev.revision || !currentId) return;
  useWorkflows.setState({ saveState: "pending" });
  cancelTimer();
  if (deleting.has(currentId)) return;
  timer = setTimeout(() => void flushSaves(), SAVE_DELAY_MS);
});

// Leaving the app (or just the window) writes immediately.
window.addEventListener("blur", () => void useWorkflows.getState().flush());
document.addEventListener("visibilitychange", () => void useWorkflows.getState().flush());
window.addEventListener("pagehide", () => void useWorkflows.getState().flush());

// Undo and Redo of a step that renamed the workflow (a generated draft)
// rename it back and forth too.
onWorkflowRename((name) => {
  const { currentId, rename } = useWorkflows.getState();
  if (currentId) void rename(currentId, name);
});
