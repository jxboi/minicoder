import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import type { JsonValue, NodeDescriptor, RunEvent, Workflow, WorkflowSummary } from "./types";

export const inTauri = isTauri();

export interface Api {
  nodeCatalog(): Promise<NodeDescriptor[]>;
  listWorkflows(): Promise<WorkflowSummary[]>;
  createWorkflow(name: string): Promise<Workflow>;
  loadWorkflow(id: string): Promise<Workflow>;
  saveWorkflow(workflow: Workflow): Promise<void>;
  renameWorkflow(id: string, name: string): Promise<void>;
  deleteWorkflow(id: string): Promise<void>;
  /** Starts a run and resolves with its id; events stream to `onEvent`.
   * Rejects with one validation problem per line if it can't run. */
  runWorkflow(workflow: Workflow, input: JsonValue, onEvent: (e: RunEvent) => void): Promise<string>;
  cancelRun(runId: string): Promise<boolean>;
}

const tauriApi: Api = {
  nodeCatalog: () => invoke("node_catalog"),
  listWorkflows: () => invoke("workflow_list"),
  createWorkflow: (name) => invoke("workflow_create", { name }),
  loadWorkflow: (id) => invoke("workflow_load", { id }),
  saveWorkflow: (workflow) => invoke("workflow_save", { workflow }),
  renameWorkflow: (id, name) => invoke("workflow_rename", { id, name }),
  deleteWorkflow: (id) => invoke("workflow_delete", { id }),
  runWorkflow: (workflow, input, onEvent) => {
    const onEventChannel = new Channel<RunEvent>();
    onEventChannel.onmessage = onEvent;
    return invoke("run_workflow", { workflow, input, onEvent: onEventChannel });
  },
  cancelRun: (runId) => invoke("cancel_run", { runId }),
};

/** `pnpm dev:ui` in a plain browser: the catalog snapshot plus localStorage. */
function browserApi(): Api {
  const KEY = "minicoder.dev.workflows";
  type Row = Workflow & { updatedAt: number };
  const read = (): Row[] => {
    try {
      return JSON.parse(localStorage.getItem(KEY) ?? "[]");
    } catch {
      return [];
    }
  };
  const write = (rows: Row[]) => localStorage.setItem(KEY, JSON.stringify(rows));
  const find = (id: string) => {
    const row = read().find((r) => r.id === id);
    if (!row) throw new Error(`workflow \`${id}\` not found`);
    return row;
  };
  const update = (id: string, patch: Partial<Row>) => {
    find(id);
    write(read().map((r) => (r.id === id ? { ...r, ...patch, updatedAt: Date.now() } : r)));
  };
  return {
    nodeCatalog: async () => (await import("./bindings/catalog.json")).default as unknown as NodeDescriptor[],
    listWorkflows: async () =>
      read()
        .sort((a, b) => b.updatedAt - a.updatedAt)
        .map((r) => ({ id: r.id, name: r.name, updatedAt: r.updatedAt, nodeCount: r.nodes.length })),
    createWorkflow: async (name) => {
      const wf: Workflow = { id: crypto.randomUUID(), name, nodes: [], edges: [] };
      write([...read(), { ...wf, updatedAt: Date.now() }]);
      return wf;
    },
    loadWorkflow: async (id) => {
      const { updatedAt: _, ...wf } = find(id);
      return wf;
    },
    saveWorkflow: async (wf) => update(wf.id, wf),
    renameWorkflow: async (id, name) => update(id, { name }),
    deleteWorkflow: async (id) => {
      find(id);
      write(read().filter((r) => r.id !== id));
    },
    runWorkflow: async (wf, input, onEvent) => (await import("./simulate")).simulateRun(wf, input, onEvent),
    cancelRun: async (runId) => (await import("./simulate")).cancelSimulatedRun(runId),
  };
}

export const api: Api = inTauri ? tauriApi : browserApi();
