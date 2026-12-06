import { create } from "zustand";
import { api } from "../lib/ipc";
import type { ImportReport, Template } from "../lib/types";
import { toast } from "./toast";
import { useWorkflows } from "./workflows";

interface BundlesState {
  /** The "New from template" gallery. */
  galleryOpen: boolean;
  templates: Template[] | null;
  /** The last import, shown until dismissed. */
  report: ImportReport | null;
  /** Where the report came from: a file or a template. */
  source: "file" | "template" | null;
  busy: boolean;
  openGallery: () => Promise<void>;
  /** Loads the templates once. */
  loadTemplates: () => Promise<Template[]>;
  closeGallery: () => void;
  exportWorkflow: (id: string) => Promise<void>;
  importFile: () => Promise<void>;
  useTemplate: (id: string) => Promise<void>;
  closeReport: () => void;
}

/** Saves the editor's pending edits, opens what was imported and shows
 * the report. */
async function imported(report: ImportReport, source: "file" | "template") {
  await useWorkflows.getState().refresh();
  await useWorkflows.getState().open(report.workflowId);
  if (useWorkflows.getState().currentId !== report.workflowId) return;
  useBundles.setState({ report, source, galleryOpen: false });
}

export const useBundles = create<BundlesState>()((set, get) => ({
  galleryOpen: false,
  templates: null,
  report: null,
  source: null,
  busy: false,

  openGallery: async () => {
    set({ galleryOpen: true });
    await get().loadTemplates();
  },
  loadTemplates: async () => {
    const have = get().templates;
    if (have) return have;
    try {
      const templates = await api.listTemplates();
      set({ templates });
      return templates;
    } catch (e) {
      toast(`Couldn't load templates: ${e}`);
      set({ templates: [] });
      return [];
    }
  },
  closeGallery: () => set({ galleryOpen: false }),

  exportWorkflow: async (id) => {
    if (!(await useWorkflows.getState().flush())) return;
    const name = useWorkflows.getState().list.find((w) => w.id === id)?.name ?? "workflow";
    try {
      const where = await api.exportWorkflow(id, name);
      if (where) toast(`Exported “${name}” to ${where}. Saved tests stay on this machine.`);
    } catch (e) {
      toast(`Couldn't export: ${e}`, 6000);
    }
  },

  importFile: async () => {
    if (!(await useWorkflows.getState().flush())) return;
    try {
      const report = await api.importWorkflow();
      if (report) await imported(report, "file");
    } catch (e) {
      toast(`Couldn't import: ${e}`, 6000);
    }
  },

  useTemplate: async (id) => {
    if (get().busy) return;
    set({ busy: true });
    try {
      if (!(await useWorkflows.getState().flush())) return;
      await imported(await api.useTemplate(id), "template");
    } catch (e) {
      toast(`Couldn't use the template: ${e}`, 6000);
    } finally {
      set({ busy: false });
    }
  },

  closeReport: () => set({ report: null, source: null }),
}));
