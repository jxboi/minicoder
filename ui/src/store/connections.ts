import { create } from "zustand";
import { api, type ConnectionDraft } from "../lib/ipc";
import type { Connection, ConnectionStatus } from "../lib/types";
import { toast } from "./toast";

/** Connections (Settings → Connections). Only metadata and `hasValue`
 * live here; values go straight to the keychain and never come back. */
interface ConnectionsState {
  list: ConnectionStatus[];
  loaded: boolean;
  load: () => Promise<void>;
  /** Each resolves true when it worked; failures toast. */
  create: (draft: ConnectionDraft, value: string) => Promise<boolean>;
  update: (connection: Connection, value: string | null) => Promise<boolean>;
  remove: (id: string) => Promise<boolean>;
}

async function attempt(what: string, f: () => Promise<ConnectionStatus[]>, set: (list: ConnectionStatus[]) => void) {
  try {
    set(await f());
    return true;
  } catch (e) {
    toast(`Couldn't ${what}: ${String(e)}`);
    return false;
  }
}

export const useConnections = create<ConnectionsState>()((set) => {
  const setList = (list: ConnectionStatus[]) => set({ list, loaded: true });
  return {
    list: [],
    loaded: false,
    load: async () => {
      await attempt("load connections", () => api.listConnections(), setList);
    },
    create: (draft, value) => attempt("add the connection", () => api.createConnection(draft, value), setList),
    update: (connection, value) => attempt("save the connection", () => api.updateConnection(connection, value), setList),
    remove: (id) => attempt("remove the connection", () => api.deleteConnection(id), setList),
  };
});
