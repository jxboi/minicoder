import { create } from "zustand";
import { DEFAULT_AI_SETTINGS, api } from "../lib/ipc";
import type { AiSettings, ConnectionKind, JsonValue, ProviderKind, ProviderStatus } from "../lib/types";
import { toast } from "./toast";

/** Node kinds that call a model through a provider. */
export const MODEL_KINDS = new Set(["ai.prompt", "ai.agent", "ai.classify", "ai.extract", "ai.summarize"]);

export type SettingsSection = "ai" | "connections" | "mcp" | "plugins" | "triggers" | "routines" | "people" | "appearance";
export type SettingsFocus = "localNetwork" | "publishedWebhooks";

interface AiState {
  settings: AiSettings;
  providers: ProviderStatus[];
  loaded: boolean;
  /** The Settings dialog. */
  open: boolean;
  setOpen: (open: boolean) => void;
  /** The Settings page showing. */
  section: SettingsSection;
  /** A name to start a new connection or MCP server with (from an
   * import's "not set up here" list). */
  prefill: { name: string; kind?: ConnectionKind | null } | null;
  /** Optional control to scroll into view and focus when opening a section (#250). */
  focus: SettingsFocus | null;
  openSettings: (section: SettingsSection, prefill?: NonNullable<AiState["prefill"]>, focus?: SettingsFocus) => void;
  load: () => Promise<void>;
  update: (patch: Partial<AiSettings>) => void;
  setKey: (provider: ProviderKind, key: string) => Promise<boolean>;
  clearKey: (provider: ProviderKind) => Promise<void>;
}

let saveTimer = 0;

export const useAi = create<AiState>()((set, get) => ({
  settings: DEFAULT_AI_SETTINGS,
  providers: [],
  loaded: false,
  open: false,
  setOpen: (open) => {
    set(open ? { open } : { open, prefill: null, focus: null });
    if (open) void get().load();
  },
  section: "ai",
  prefill: null,
  focus: null,
  openSettings: (section, prefill, focus) => {
    set({ section, prefill: prefill ?? null, focus: focus ?? null });
    get().setOpen(true);
  },

  load: async () => {
    try {
      const [settings, providers] = await Promise.all([api.aiSettings(), api.aiProviders()]);
      set({ settings, providers, loaded: true });
    } catch (e) {
      toast(`Couldn't load AI settings: ${String(e)}`);
    }
  },

  // Fields save as you type, debounced.
  update: (patch) => {
    const settings = { ...get().settings, ...patch };
    set({ settings });
    clearTimeout(saveTimer);
    saveTimer = window.setTimeout(() => {
      api.saveAiSettings(get().settings).catch((e) => toast(`Couldn't save settings: ${String(e)}`));
    }, 300);
  },

  setKey: async (provider, key) => {
    try {
      set({ providers: await api.setAiKey(provider, key) });
      return true;
    } catch (e) {
      toast(`Couldn't save the key: ${String(e)}`);
      return false;
    }
  },

  clearKey: async (provider) => {
    try {
      set({ providers: await api.clearAiKey(provider) });
    } catch (e) {
      toast(`Couldn't remove the key: ${String(e)}`);
    }
  },
}));

/** Mirrors `flow_ai::ProviderKind::for_model`. */
function providerForModel(model: string): ProviderKind | null {
  const m = model.trim().toLowerCase();
  if (m.includes("/")) return "openrouter";
  if (m.startsWith("claude-")) return "anthropic";
  if (m.startsWith("gpt-") || m.startsWith("chatgpt-") || /^o\d/.test(m)) return "openai";
  return null;
}

/** The provider a node's config resolves to, as `flow_ai::Ai::resolve` picks it. */
export function nodeProvider(config: Record<string, JsonValue>, settings: AiSettings): ProviderKind {
  const chosen = config.provider;
  if (chosen === "openrouter" || chosen === "anthropic" || chosen === "openai" || chosen === "ollama") return chosen;
  return providerForModel(String(config.model ?? "")) ?? settings.defaultProvider;
}

/** The model a node will use: its own, else the provider's default. */
export function nodeModel(config: Record<string, JsonValue>, settings: AiSettings): string {
  const own = String(config.model ?? "").trim();
  if (own) return own;
  const models: Record<ProviderKind, string> = {
    openrouter: settings.openrouterModel,
    anthropic: settings.anthropicModel,
    openai: settings.openaiModel,
    ollama: settings.ollamaModel,
  };
  return models[nodeProvider(config, settings)];
}

/** The provider this node needs a key for, if that key is missing. */
export function useMissingKey(kind: string, config: Record<string, JsonValue>): ProviderKind | null {
  return useAi((s) => {
    if (!s.loaded || !MODEL_KINDS.has(kind)) return null;
    const p = nodeProvider(config, s.settings);
    const status = s.providers.find((x) => x.provider === p);
    return status && !status.hasKey ? p : null;
  });
}
