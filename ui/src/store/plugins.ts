import { create } from "zustand";
import { api } from "../lib/ipc";
import type { PluginInfo } from "../lib/types";
import { useCatalog } from "./catalog";
import { toast } from "./toast";

/** Installed plugins (Settings → Plugins). Installing or removing one
 * changes the node catalog, so the palette reloads it. */
interface PluginsState {
  list: PluginInfo[];
  loaded: boolean;
  busy: boolean;
  load: () => Promise<void>;
  /** Installs a `.wasm` file. Resolves with the plugin's id, or null after
   * toasting why it couldn't. */
  install: (file: File) => Promise<string | null>;
  remove: (id: string) => Promise<boolean>;
}

/** A file's bytes as base64, for the `plugin_install` command. */
async function base64(file: File): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(text);
}

export const usePlugins = create<PluginsState>()((set, get) => ({
  list: [],
  loaded: false,
  busy: false,
  load: async () => {
    try {
      set({ list: await api.listPlugins(), loaded: true });
    } catch (e) {
      set({ loaded: true });
      toast(`Couldn't load plugins: ${String(e)}`);
    }
  },
  install: async (file) => {
    set({ busy: true });
    try {
      const before = new Set(get().list.map((p) => `${p.id}@${p.version}`));
      const list = await api.installPlugin(await base64(file));
      set({ list });
      await useCatalog.getState().load();
      const added = list.find((p) => !p.error && !before.has(`${p.id}@${p.version}`)) ?? list.find((p) => !p.error);
      toast(`Installed ${added?.name ?? file.name}`);
      return added?.id ?? null;
    } catch (e) {
      toast(`Couldn't install ${file.name}: ${String(e)}`);
      return null;
    } finally {
      set({ busy: false });
    }
  },
  remove: async (id) => {
    try {
      set({ list: await api.removePlugin(id) });
      await useCatalog.getState().load();
      return true;
    } catch (e) {
      toast(`Couldn't remove the plugin: ${String(e)}`);
      return false;
    }
  },
}));
