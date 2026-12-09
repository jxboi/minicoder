import { create } from "zustand";
import { errorMessage } from "../lib/errors";
import { api, transport } from "../lib/ipc";
import type { ImportReport, Template, WireEdge, WireNode } from "../lib/types";
import { useApp } from "./app";
import { toast } from "./toast";
import { useWorkflows } from "./workflows";

export const SAMPLE_TEMPLATE_ID = "shift-brief";

const SAMPLE_WORKFLOW: { name: string; nodes: WireNode[]; edges: WireEdge[] } = {
  name: "Singapore Shift Brief",
  nodes: [
    {
      id: "clock",
      kind: "trigger.schedule",
      label: "Singapore minute tick",
      position: { x: 60, y: 80 },
      config: { cron: "* * * * *", timezone: "Asia/Singapore" },
    },
    {
      id: "brief",
      kind: "data.transform",
      label: "Format scheduled brief",
      position: { x: 380, y: 80 },
      config: { template: "Shift pulse at {{ input.time }} ({{ input.timezone }})" },
    },
    {
      id: "scheduled",
      kind: "output.display",
      label: "Scheduled shift pulse",
      position: { x: 700, y: 80 },
      config: { title: "Scheduled shift pulse" },
    },
    {
      id: "desk",
      kind: "trigger.manual",
      label: "Handover form",
      position: { x: 60, y: 260 },
      config: { fields: [{ name: "note", type: "text", value: "Night shift handed over" }] },
    },
    {
      id: "handover",
      kind: "data.transform",
      label: "Format desk handover",
      position: { x: 380, y: 260 },
      config: { template: "Desk handover: {{ input.note }}" },
    },
    {
      id: "manual",
      kind: "output.display",
      label: "Manual handover",
      position: { x: 700, y: 260 },
      config: { title: "Manual handover" },
    },
  ],
  edges: [
    { id: "clock.out-brief", source: "clock", sourcePort: "out", target: "brief", targetPort: "in" },
    { id: "brief.out-scheduled", source: "brief", sourcePort: "out", target: "scheduled", targetPort: "in" },
    { id: "desk.out-handover", source: "desk", sourcePort: "out", target: "handover", targetPort: "in" },
    { id: "handover.out-manual", source: "handover", sourcePort: "out", target: "manual", targetPort: "in" },
  ],
};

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
  /** Opens a ready-to-run sample workflow directly without AI or an account (#233). */
  useSampleWorkflow: () => Promise<void>;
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

  useSampleWorkflow: async () => {
    if (get().busy) return;
    set({ busy: true });
    try {
      if (!(await useWorkflows.getState().flush())) return;
      let workflowId: string;
      let workflowName = SAMPLE_WORKFLOW.name;
      if (transport === "simulator") {
        const wf = await api.createWorkflow(SAMPLE_WORKFLOW.name);
        await api.saveWorkflow({ id: wf.id, name: wf.name, nodes: SAMPLE_WORKFLOW.nodes, edges: SAMPLE_WORKFLOW.edges });
        workflowId = wf.id;
        workflowName = wf.name;
      } else {
        const report = await api.useTemplate(SAMPLE_TEMPLATE_ID);
        workflowId = report.workflowId;
        workflowName = report.name;
      }
      await useWorkflows.getState().refresh();
      await useWorkflows.getState().open(workflowId);
      if (useWorkflows.getState().currentId !== workflowId) return;
      toast(
        useApp.getState().mode === "preview"
          ? `Opened sample workflow “${workflowName}” — click Run to try it.`
          : `Opened sample workflow “${workflowName}”.`,
      );
    } catch (e) {
      toast(`Couldn't open sample workflow: ${e}`, 6000);
    } finally {
      set({ busy: false });
    }
  },

  closeReport: () => set({ report: null, source: null, templateId: null }),
}));
