// Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): the list, the open app and
// its unsaved edits. Records are paged by the Records tab itself.
import { create } from "zustand";
import { api } from "../lib/ipc";
import type { JsonValue, MiniApp, MiniAppDeleteResult, MiniAppDeleteState, MiniAppDraft, MiniAppSettings, MiniAppSummary } from "../lib/types";
import { asFields, emptyHistory, isEventField, record, redo, undo, validateMiniAppFields, type Field, type History } from "../lib/builder";
import { toast } from "./toast";
import { DEFAULT_SETTINGS } from "../lib/mini-app-templates";

export type MiniAppTab = "overview" | "fields" | "settings" | "records";

export { DEFAULT_SETTINGS };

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
  /** Makes a new app, blank or from a template's fields and settings, and
   * opens it on Fields. */
  create: (from?: { name: string; fields: JsonValue; settings: MiniAppSettings }) => Promise<boolean>;
  /** The builder's undo history, per app, kept while the page is open. */
  history: Record<string, History>;
  /** A builder edit: new fields, undoable. `group` merges a run of typing
   * into one step. */
  editFields: (fields: Field[], group?: string | null) => void;
  undoFields: () => boolean;
  redoFields: () => boolean;
  edit: (patch: Partial<MiniAppDraft>) => void;
  setTab: (tab: MiniAppTab) => void;
  /** Saves unsaved edits; resolves with the saved app, or null on failure. */
  save: () => Promise<MiniApp | null>;
  remove: (id: string, confirmed: MiniAppDeleteState) => Promise<MiniAppDeleteResult | null>;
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
  history: {},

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

  create: async (from) => {
    if (!(await flushDraft(get))) return false;
    const taken = new Set(get().list.map((a) => a.name));
    const base = from?.name.trim() || "Untitled mini app";
    let name = base;
    for (let n = 2; taken.has(name); n++) name = `${base} ${n}`;
    try {
      const app = await api.saveMiniApp({
        id: null,
        name,
        slug: "",
        fields: from?.fields ?? STARTER_FIELDS,
        settings: from?.settings ?? DEFAULT_SETTINGS,
      });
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

  editFields: (fields, group = null) => {
    const { draft, history } = get();
    if (!draft) return;
    const h = history[draft.id ?? ""] ?? emptyHistory();
    set({
      draft: withEventMode({ ...draft, fields: fields as JsonValue }),
      history: { ...history, [draft.id ?? ""]: record(h, asFields(draft.fields), group) },
    });
  },

  undoFields: () => step(get, set, undo),
  redoFields: () => step(get, set, redo),

  setTab: (tab) => set({ tab }),

  save: async () => {
    const { draft, saved } = get();
    if (!draft || !saved) return null;
    if (!isDirty(draft, saved)) return saved;
    const issue = validateMiniAppDraftIssue(draft);
    if (issue) {
      set({ tab: issue.tab });
      toast(issue.message);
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

  remove: async (id, confirmed) => {
    try {
      const result = await api.deleteMiniApp(id, confirmed);
      if (result.status === "changed") {
        get().recordsChanged();
        return result;
      }
      const { records } = result;
      const name = get().list.find((a) => a.id === id)?.name ?? "Mini app";
      toast(`Deleted “${name}”${records ? ` and ${records === 1 ? "its record" : `its ${records} records`}` : ""}`);
      if (get().currentId === id) set({ currentId: null, saved: null, draft: null });
      await get().refresh();
      return result;
    } catch (e) {
      toast(`Couldn't delete: ${e}`);
      return null;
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

/** Undo or redo one builder step. */
function step(
  get: () => MiniAppsState,
  set: (patch: Partial<MiniAppsState>) => void,
  op: typeof undo,
): boolean {
  const { draft, history } = get();
  if (!draft) return false;
  const key = draft.id ?? "";
  const done = op(history[key] ?? emptyHistory(), asFields(draft.fields));
  if (!done) return false;
  set({ draft: withEventMode({ ...draft, fields: done.fields as JsonValue }), history: { ...history, [key]: done.history } });
  return true;
}

/** Keeps **Event** in step with the fields: a form with an Event field
 * lets the guest pick, and one without it can't. */
export function withEventMode(draft: MiniAppDraft): MiniAppDraft {
  const has = asFields(draft.fields).some(isEventField);
  const mode = draft.settings.event?.mode ?? "none";
  if (has && mode !== "guest_picks") return { ...draft, settings: { ...draft.settings, event: { ...draft.settings.event, mode: "guest_picks" } } };
  if (!has && mode === "guest_picks") return { ...draft, settings: { ...draft.settings, event: { ...draft.settings.event, mode: "none" } } };
  return draft;
}

/** Saves unsaved edits before replacing `draft` with another app; keeps
 * the open draft if saving fails. */
async function flushDraft(get: () => MiniAppsState): Promise<boolean> {
  while (isDirty(get().draft, get().saved)) {
    if (!(await get().save())) return false;
  }
  return true;
}

/** Checks fields and settings before saving so invalid inputs stay editable (#154, #172). */
export function validateMiniAppDraftIssue(draft: MiniAppDraft): { tab: MiniAppTab; message: string } | null {
  const fieldProblem = validateMiniAppFields(draft.fields);
  if (fieldProblem) return { tab: "fields", message: fieldProblem };
  if (draft.settings.event?.mode === "one" && !draft.settings.event.eventId?.trim()) {
    return { tab: "settings", message: "Pick an event in Settings, or set Event to None" };
  }
  return null;
}

/** Checks settings/fields before saving; returns the validation message or null. */
export function validateMiniAppDraft(draft: MiniAppDraft): string | null {
  return validateMiniAppDraftIssue(draft)?.message ?? null;
}

/** Whether `draft` has edits `saved` doesn't. */
export function isDirty(draft: MiniAppDraft | null, saved: MiniApp | null): boolean {
  if (!draft || !saved) return false;
  return JSON.stringify(draft) !== JSON.stringify(asDraft(saved));
}
