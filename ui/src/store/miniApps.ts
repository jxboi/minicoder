// Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): the list, the open app and
// its unsaved edits. Records are paged by the Records tab itself.
import { create } from "zustand";
import { api } from "../lib/ipc";
import type { MiniApp, MiniAppDraft, MiniAppSettings, MiniAppSummary } from "../lib/types";
import { toast } from "./toast";

export type MiniAppTab = "overview" | "fields" | "settings" | "records";

/** A new app's settings, as the Rust side defaults them. */
export const DEFAULT_SETTINGS: MiniAppSettings = {
  description: "",
  submitLabel: "Submit",
  thanks: "Thanks, your answers were sent. Your confirmation number is {{confirmation}}.",
  respond: "right away",
  accessCode: "",
  maxPerMinute: 0,
  confirmation: { prefix: "", style: "random" },
  event: { mode: "none", eventId: null, eventIds: [], whenFull: "tell" },
  countBy: null,
};

/** A new app's starting fields. */
const STARTER_FIELDS = [
  { label: "Name", name: "name", type: "text", required: true },
  { label: "Email", name: "email", type: "email", required: true },
];

const asDraft = (a: MiniApp): MiniAppDraft => ({ id: a.id, name: a.name, slug: a.slug, fields: a.fields, settings: a.settings });

interface MiniAppsState {
  list: MiniAppSummary[];
  loaded: boolean;
  currentId: string | null;
  /** The open app as last loaded or saved. */
  saved: MiniApp | null;
  /** Its working copy, with unsaved edits. */
  draft: MiniAppDraft | null;
  tab: MiniAppTab;
  saving: boolean;
  /** Bumped whenever records change, so the Records tab reloads. */
  recordsVersion: number;
  /** What the Records tab searches for when it opens: a record picked
   * on Overview. */
  recordSearch: string | null;
  refresh: () => Promise<void>;
  open: (id: string) => Promise<boolean>;
  create: () => Promise<boolean>;
  edit: (patch: Partial<MiniAppDraft>) => void;
  setTab: (tab: MiniAppTab) => void;
  /** Saves unsaved edits; resolves with the saved app, or null on failure. */
  save: () => Promise<MiniApp | null>;
  remove: (id: string) => Promise<boolean>;
  recordsChanged: () => void;
  /** Opens Records on one record, by its confirmation number. */
  showRecord: (confirmation: string) => void;
}

export const useMiniApps = create<MiniAppsState>()((set, get) => ({
  list: [],
  loaded: false,
  currentId: null,
  saved: null,
  draft: null,
  tab: "overview",
  saving: false,
  recordsVersion: 0,
  recordSearch: null,

  refresh: async () => {
    try {
      const list = await api.listMiniApps();
      set({ list, loaded: true });
      const { currentId } = get();
      if (currentId && !list.some((a) => a.id === currentId)) set({ currentId: null, saved: null, draft: null });
      if (!get().currentId && list.length) await get().open(list[0].id);
    } catch (e) {
      set({ loaded: true });
      toast(`Couldn't load mini apps: ${e}`);
    }
  },

  open: async (id) => {
    if (id === get().currentId && get().saved) return true;
    if (!(await flushDraft(get))) return false;
    try {
      const app = await api.getMiniApp(id);
      set({ currentId: id, saved: app, draft: asDraft(app), tab: get().currentId === id ? get().tab : "overview" });
      return true;
    } catch (e) {
      toast(`Couldn't open mini app: ${e}`);
      return false;
    }
  },

  create: async () => {
    if (!(await flushDraft(get))) return false;
    const taken = new Set(get().list.map((a) => a.name));
    let name = "Untitled mini app";
    for (let n = 2; taken.has(name); n++) name = `Untitled mini app ${n}`;
    try {
      const app = await api.saveMiniApp({ id: null, name, slug: "", fields: STARTER_FIELDS, settings: DEFAULT_SETTINGS });
      set({ currentId: app.id, saved: app, draft: asDraft(app), tab: "fields" });
      await get().refresh();
      return true;
    } catch (e) {
      toast(`Couldn't create mini app: ${e}`);
      return false;
    }
  },

  edit: (patch) => {
    const draft = get().draft;
    if (draft) set({ draft: { ...draft, ...patch } });
  },

  setTab: (tab) => set({ tab }),

  save: async () => {
    const { draft, saved } = get();
    if (!draft || !saved) return null;
    if (!isDirty(draft, saved)) return saved;
    const problem = validateMiniAppDraft(draft);
    if (problem) {
      set({ tab: "settings" });
      toast(problem);
      return null;
    }
    set({ saving: true });
    try {
      const app = await api.saveMiniApp(draft);
      // Keep edits typed while the save was in flight.
      const now = get().draft;
      set((s) => ({
        saved: app,
        draft: now && JSON.stringify(now) !== JSON.stringify(draft) ? { ...now, slug: app.slug } : asDraft(app),
        list: s.list.map((a) =>
          a.id === app.id
            ? { ...a, name: app.name, slug: app.slug, revision: app.revision, records: app.records, updatedAt: app.updatedAt }
            : a,
        ),
      }));
      void api.listMiniApps().then((list) => set({ list }));
      return app;
    } catch (e) {
      toast(`Couldn't save: ${e}`);
      return null;
    } finally {
      set({ saving: false });
    }
  },

  remove: async (id) => {
    try {
      const { records } = await api.deleteMiniApp(id);
      const name = get().list.find((a) => a.id === id)?.name ?? "Mini app";
      toast(`Deleted “${name}”${records ? ` and ${records === 1 ? "its record" : `its ${records} records`}` : ""}`);
      if (get().currentId === id) set({ currentId: null, saved: null, draft: null });
      await get().refresh();
      return true;
    } catch (e) {
      toast(`Couldn't delete: ${e}`);
      return false;
    }
  },

  showRecord: (confirmation) => set({ tab: "records", recordSearch: confirmation }),

  recordsChanged: () => {
    set((s) => ({ recordsVersion: s.recordsVersion + 1 }));
    const id = get().currentId;
    void api.listMiniApps().then((list) => set({ list }));
    if (id)
      void api.getMiniApp(id).then((app) => {
        if (get().currentId === id) set({ saved: { ...get().saved!, records: app.records } });
      });
  },
}));

/** Saves unsaved edits before replacing `draft` with another app; keeps
 * the open draft if saving fails. */
async function flushDraft(get: () => MiniAppsState): Promise<boolean> {
  while (isDirty(get().draft, get().saved)) {
    if (!(await get().save())) return false;
  }
  return true;
}

/** Checks settings before saving so an incomplete event link stays editable. */
export function validateMiniAppDraft(draft: MiniAppDraft): string | null {
  if (draft.settings.event?.mode === "one" && !draft.settings.event.eventId?.trim()) {
    return "Pick an event in Settings, or set Event to None";
  }
  return null;
}

/** Whether `draft` has edits `saved` doesn't. */
export function isDirty(draft: MiniAppDraft | null, saved: MiniApp | null): boolean {
  if (!draft || !saved) return false;
  return JSON.stringify(draft) !== JSON.stringify(asDraft(saved));
}
