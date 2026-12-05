import { create } from "zustand";
import { api } from "../lib/ipc";
import type { McpServer, McpServerStatus, McpToolInfo } from "../lib/types";
import { toast } from "./toast";

/** MCP servers (Settings → MCP servers) and, per server, its tools once
 * something asked for them. */
interface McpState {
  list: McpServerStatus[];
  loaded: boolean;
  /** Tools by server name: the list, or why it couldn't be had. */
  tools: Record<string, McpToolInfo[] | { error: string }>;
  load: () => Promise<void>;
  /** Each resolves true when it worked; failures toast. */
  save: (server: McpServer, previous: string | null) => Promise<boolean>;
  remove: (name: string) => Promise<boolean>;
  /** Fetches (or with `fresh`, refetches) a server's tools. */
  loadTools: (name: string, fresh?: boolean) => Promise<McpToolInfo[] | { error: string }>;
}

export const useMcp = create<McpState>()((set, get) => {
  const attempt = async (what: string, f: () => Promise<McpServerStatus[]>, forget?: string[]) => {
    try {
      const list = await f();
      const tools = { ...get().tools };
      for (const name of forget ?? []) delete tools[name];
      set({ list, loaded: true, tools });
      return true;
    } catch (e) {
      toast(`Couldn't ${what}: ${String(e)}`);
      return false;
    }
  };
  return {
    list: [],
    loaded: false,
    tools: {},
    load: async () => {
      await attempt("load MCP servers", () => api.listMcpServers());
    },
    save: (server, previous) =>
      attempt("save the server", () => api.saveMcpServer(server, previous), [server.name, ...(previous ? [previous] : [])]),
    remove: (name) => attempt("remove the server", () => api.deleteMcpServer(name), [name]),
    loadTools: async (name, fresh) => {
      const known = get().tools[name];
      if (known && !fresh) return known;
      let result: McpToolInfo[] | { error: string };
      try {
        result = await api.mcpTools(name);
      } catch (e) {
        result = { error: String(e) };
      }
      set({ tools: { ...get().tools, [name]: result } });
      // Listing tools starts the server; refresh the running dots.
      void api.listMcpServers().then((list) => set({ list, loaded: true }), () => {});
      return result;
    },
  };
});
