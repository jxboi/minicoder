import { create } from "zustand";
import { errorMessage } from "../lib/errors";
import { api } from "../lib/ipc";
import type { ImportReport, Template } from "../lib/types";
import { toast } from "./toast";
import { useWorkflows } from "./workflows";

interface BundlesState {
  /** The "New from template" gallery. */
  galleryOpen: boolean;
  templates: Template[] | null;
  templateError: string | null;
  /** The last import, shown until dismissed. */
  report: ImportReport | null;
  /** Where the report came from: a file or a template. */
  source: "file" | "template" | null;
  templateId: string | null;
  busy: boolean;
  openGallery: () => Promise<void>;
  loadTemplates: () => Promise<void>;
  closeGallery: () => void;
  exportWorkflow: (id: string) => Promise<void>;
  importFile: () => Promise<void>;
  useTemplate: (id: string) => Promise<void>;
  closeReport: () => void;
}

/** Saves the editor's pending edits, opens what was imported and shows
 * the report. */
async function imported(report: ImportReport, source: "file" | "template", templateId: string | null = null) {
  await useWorkflows.getState().refresh();
  await useWorkflows.getState().open(report.workflowId);
  if (useWorkflows.getState().currentId !== report.workflowId) return;
  useBundles.setState({ report, source, templateId, galleryOpen: false });
}

let loadingTemplates: Promise<void> | null = null;

export const useBundles = create<BundlesState>()((set, get) => ({
  galleryOpen: false,
  templates: null,
  templateError: null,
  report: null,
  source: null,
  templateId: null,
  busy: false,

  openGallery: async () => {
    set({ galleryOpen: true });
    await get().loadTemplates();
  },
  loadTemplates: async () => {
    if (get().templates) return;
    if (!loadingTemplates) {
      set({ templateError: null });
      loadingTemplates = api.listTemplates()
        .then((templates) => set({ templates }))
        .catch((e) => set({ templateError: errorMessage(e) }))
        .finally(() => { loadingTemplates = null; });
    }
    await loadingTemplates;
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
      await imported(await api.useTemplate(id), "template", id);
    } catch (e) {
      toast(`Couldn't use the template: ${e}`, 6000);
    } finally {
      set({ busy: false });
    }
  },

  closeReport: () => set({ report: null, source: null, templateId: null }),
}));
