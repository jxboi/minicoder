import { create } from "zustand";
import { errorMessage, importErrorMessage } from "../lib/errors";
import { api, transport } from "../lib/ipc";
import type { Bundle, ImportReport, Template, WireEdge, WireNode } from "../lib/types";
import { importNeedsReview } from "../lib/template-review";
import { useAi } from "./ai";
import { useApp } from "./app";
import { useGraph } from "./graph";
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

/** An import's setup checklist kept after its summary closes, so the
 * workflow can offer **Continue setup** until it's done (#318). */
export interface PendingSetup {
  report: ImportReport;
  source: "file" | "template";
  templateId: string | null;
  /** Checklist items ticked off, by key. */
  done: string[];
}

const SETUP_KEY = "minicoder.pendingSetup";

function loadSetup(): Record<string, PendingSetup> {
  try {
    const raw = JSON.parse(localStorage.getItem(SETUP_KEY) ?? "{}");
    return raw && typeof raw === "object" && !Array.isArray(raw) ? raw : {};
  } catch {
    return {};
  }
}

function saveSetup(all: Record<string, PendingSetup>) {
  try {
    localStorage.setItem(SETUP_KEY, JSON.stringify(all));
  } catch {
    // Only a convenience.
  }
}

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
  /** Compact Preview notice for a no-setup template opened directly (#248). */
  templateNotice: { workflowId: string; name: string } | null;
  busy: boolean;
  openGallery: () => Promise<void>;
  loadTemplates: () => Promise<void>;
  closeGallery: () => void;
  exportReview: Bundle | null;
  reviewTests: (id: string) => Promise<void>;
  duplicateDraft: (id: string) => Promise<void>;
  exportWorkflow: (id: string) => Promise<void>;
  importFile: () => Promise<void>;
  useTemplate: (id: string) => Promise<void>;
  /** Opens a ready-to-run sample workflow directly without AI or an account (#233). */
  useSampleWorkflow: () => Promise<void>;
  closeReport: () => void;
  dismissTemplateNotice: () => void;
  /** Setup checklists still open, by workflow id (#318). */
  pendingSetup: Record<string, PendingSetup>;
  /** Reopens a workflow's Import summary where setup left off. */
  continueSetup: (workflowId: string) => void;
  /** Ticks a checklist item on or off for the open report's workflow. */
  toggleSetupItem: (key: string, done: boolean) => void;
  /** Setup is finished: drop the checklist and its Continue setup entry. */
  finishSetup: (workflowId: string) => void;
}

/** Saves the editor's pending edits, opens what was imported, and either
 * opens the Import summary checklist or lands straight on runnable Preview (#248). */
async function imported(report: ImportReport, source: "file" | "template", templateId: string | null = null) {
  if (source === "template" && !useAi.getState().loaded) {
    await useAi.getState().load();
  }
  await useWorkflows.getState().refresh();
  await useWorkflows.getState().open(report.workflowId);
  if (useWorkflows.getState().currentId !== report.workflowId) return;
  const ai = useAi.getState();
  const needsReview = importNeedsReview({
    report,
    source,
    templateId,
    nodes: useGraph.getState().nodes,
    aiSettings: ai.settings,
    providers: ai.providers,
    loaded: ai.loaded,
  });
  if (needsReview) {
    const pendingSetup = { ...useBundles.getState().pendingSetup, [report.workflowId]: { report, source, templateId, done: [] } };
    saveSetup(pendingSetup);
    useBundles.setState({ report, source, templateId, galleryOpen: false, templateNotice: null, pendingSetup });
    return;
  }
  useBundles.setState({
    report: null,
    source: null,
    templateId: null,
    galleryOpen: false,
    templateNotice: { workflowId: report.workflowId, name: report.name },
  });
  useApp.getState().setMode("preview");
}

let loadingTemplates: Promise<void> | null = null;

export const useBundles = create<BundlesState>()((set, get) => ({
  galleryOpen: false,
  templates: null,
  templateError: null,
  report: null,
  source: null,
  templateId: null,
  templateNotice: null,
  busy: false,
  pendingSetup: loadSetup(),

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

  exportReview: null,
  reviewTests: async (id) => {
    if (!(await useWorkflows.getState().flush())) return;
    try {
      const bundle = await api.reviewBundleTests(id);
      if (bundle.tests?.length) set({ exportReview: bundle });
      else toast("This workflow has no saved tests.");
    } catch (e) {
      toast(`Couldn't review export: ${e}`, 6000);
    }
  },
  duplicateDraft: async (id) => {
    if (get().busy) return;
    set({ busy: true });
    try {
      if (!(await useWorkflows.getState().flush())) return;
      const copy = await api.duplicateWorkflow(id);
      await useWorkflows.getState().refresh();
      await useWorkflows.getState().open(copy.id);
      if (useWorkflows.getState().currentId === copy.id) {
        useApp.getState().setMode("editor");
        toast(`Opened draft “${copy.name}”. Workflow references are kept. Saved tests, History, live state, and secret fields are excluded.`, 7000);
      }
    } catch (e) {
      toast(`Couldn't duplicate workflow: ${e}`, 6000);
    } finally {
      set({ busy: false });
    }
  },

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
      const { message, detail } = importErrorMessage(e);
      // The parse details stay available to support in the console.
      if (detail) console.info(`Import diagnostics: ${detail}`);
      toast(message, 6000);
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
      set({ templateNotice: null });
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
  dismissTemplateNotice: () => set({ templateNotice: null }),

  continueSetup: (workflowId) => {
    const pending = get().pendingSetup[workflowId];
    if (pending) set({ report: pending.report, source: pending.source, templateId: pending.templateId });
  },
  toggleSetupItem: (key, done) => {
    const id = get().report?.workflowId;
    const pending = id ? get().pendingSetup[id] : undefined;
    if (!id || !pending) return;
    const items = pending.done.filter((k) => k !== key);
    const pendingSetup = { ...get().pendingSetup, [id]: { ...pending, done: done ? [...items, key] : items } };
    saveSetup(pendingSetup);
    set({ pendingSetup });
  },
  finishSetup: (workflowId) => {
    const pendingSetup = { ...get().pendingSetup };
    delete pendingSetup[workflowId];
    saveSetup(pendingSetup);
    set({ pendingSetup, report: null, source: null, templateId: null });
  },
}));
