import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import type {
  AiSettings,
  JsonValue,
  NodeDescriptor,
  ProviderKind,
  ProviderStatus,
  RunEvent,
  Workflow,
  WorkflowSummary,
} from "./types";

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
  aiSettings(): Promise<AiSettings>;
  saveAiSettings(settings: AiSettings): Promise<void>;
  /** Which providers have a key. The keys themselves never reach the UI. */
  aiProviders(): Promise<ProviderStatus[]>;
  setAiKey(provider: ProviderKind, key: string): Promise<ProviderStatus[]>;
  clearAiKey(provider: ProviderKind): Promise<ProviderStatus[]>;
}

export const DEFAULT_AI_SETTINGS: AiSettings = {
  defaultProvider: "openrouter",
  openrouterModel: "anthropic/claude-sonnet-5.5",
  anthropicModel: "claude-sonnet-5-5",
  openaiModel: "gpt-5",
  ollamaModel: "llama3.2",
  ollamaUrl: "http://localhost:11434",
};

export const PROVIDER_LABELS: Record<ProviderKind, string> = {
  openrouter: "OpenRouter",
  anthropic: "Anthropic",
  openai: "OpenAI",
  ollama: "Ollama",
};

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
  aiSettings: () => invoke("ai_settings"),
  saveAiSettings: (settings) => invoke("ai_save_settings", { settings }),
  aiProviders: () => invoke("ai_providers"),
  setAiKey: (provider, key) => invoke("ai_set_key", { provider, key }),
  clearAiKey: (provider) => invoke("ai_clear_key", { provider }),
};

/** Browser dev build: settings in localStorage. Keys are never stored, only
 * whether one was "set", so the simulator can act on missing keys. */
function browserAi(): Pick<Api, "aiSettings" | "saveAiSettings" | "aiProviders" | "setAiKey" | "clearAiKey"> {
  const SETTINGS = "minicoder.dev.ai-settings";
  const KEYS = "minicoder.dev.ai-keys";
  const keys = (): Partial<Record<ProviderKind, boolean>> => {
    try {
      // A fresh dev build pretends OpenRouter is set up, so AI nodes stream.
      return JSON.parse(localStorage.getItem(KEYS) ?? '{"openrouter":true}');
    } catch {
      return {};
    }
  };
  const status = (): ProviderStatus[] =>
    (["openrouter", "anthropic", "openai", "ollama"] as const).map((p) => ({
      provider: p,
      label: PROVIDER_LABELS[p],
      needsKey: p !== "ollama",
      hasKey: p === "ollama" || !!keys()[p],
    }));
  const setFlag = (p: ProviderKind, on: boolean) => localStorage.setItem(KEYS, JSON.stringify({ ...keys(), [p]: on }));
  return {
    aiSettings: async () => {
      try {
        return { ...DEFAULT_AI_SETTINGS, ...JSON.parse(localStorage.getItem(SETTINGS) ?? "{}") };
      } catch {
        return DEFAULT_AI_SETTINGS;
      }
    },
    saveAiSettings: async (s) => localStorage.setItem(SETTINGS, JSON.stringify(s)),
    aiProviders: async () => status(),
    setAiKey: async (p, key) => {
      setFlag(p, key.trim().length > 0);
      return status();
    },
    clearAiKey: async (p) => {
      setFlag(p, false);
      return status();
    },
  };
}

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
    ...browserAi(),
  };
}

export const api: Api = inTauri ? tauriApi : browserApi();
