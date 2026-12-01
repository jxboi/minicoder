import { invoke, isTauri } from "@tauri-apps/api/core";
import type { NodeDescriptor } from "./types";

export const inTauri = isTauri();

export function getNodeCatalog(): Promise<NodeDescriptor[]> {
  if (!inTauri) {
    return Promise.reject(new Error("Open the desktop app to load nodes."));
  }
  return invoke<NodeDescriptor[]>("node_catalog");
}
