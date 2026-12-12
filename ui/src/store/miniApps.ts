// Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): the list, the open app and
// its unsaved edits. Records are paged by the Records tab itself.
import { create } from "zustand";
import { api } from "../lib/ipc";
import { slugify } from "../lib/mini-app-slug";
import type { JsonValue, MiniApp, MiniAppDeleteResult, MiniAppDeleteState, MiniAppDraft, MiniAppSettings, MiniAppSummary, RecordQuery } from "../lib/types";
import { asFields, emptyHistory, isEventField, record, redo, undo, validateMiniAppFields, type Field, type History } from "../lib/builder";
import { toast } from "./toast";
import { DEFAULT_SETTINGS } from "../lib/mini-app-templates";

export type MiniAppTab = "overview" | "fields" | "settings" | "share" | "records";

export interface RecordFilters {
  typed: string;
  search: string;
  from: string;
  to: string;
  source: RecordQuery["source"];
  /** Only one event's records, e.g. a session picked on Overview (#319). */
  eventId: string | null;
}

export const EMPTY_RECORD_FILTERS: RecordFilters = {
  typed: "",
  search: "",
  from: "",
  to: "",
  source: null,
  eventId: null,
};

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
  listError: boolean;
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
  /** A submission to open in Records' drawer once it loads, and the tab Close returns to (#394). */
  openRecord: { confirmation: string; returnTo: MiniAppTab | null } | null;
  /** Records search and filter values keyed by mini app id (#244). */
  recordFilters: Record<string, RecordFilters>;
  setRecordFilters: (appId: string, patch: Partial<RecordFilters>) => void;
  clearRecordFilters: (appId: string) => void;
  /** Preselected template and event when opening New mini app from an Event (#235). */
  galleryPreset: { picked: string; eventId: string } | null;
  openGalleryForEvent: (eventId: string) => void;
  clearGalleryPreset: () => void;
  refresh: (selectFirst?: boolean) => Promise<void>;
  open: (id: string) => Promise<boolean>;
  /** Makes a new app, blank or from a template's fields and settings, and
   * opens it on Fields. */
  /** `tab` is where the new app opens: Fields unless the caller has a reason (#392). */
  create: (from?: { name: string; fields: JsonValue; settings: MiniAppSettings }, opts?: { tab?: MiniAppTab }) => Promise<boolean>;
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
  /** Opens Records filtered to one event's records (#319). */
  showEventRecords: (eventId: string) => void;
  /** The **Published** switch changed (Phase 5): it's kept outside
   * revisions, so it changes no draft. */
  setPublished: (id: string, published: boolean) => void;
}

let selection = 0;
let listRequest = 0;
let saving: Promise<MiniApp | null> | null = null;

export const useMiniApps = create<MiniAppsState>()((set, get) => ({
  list: [],
  loaded: false,
  listError: false,
  currentId: null,
  saved: null,
  draft: null,
  tab: "overview",
  saving: false,
  recordsVersion: 0,
  recordSearch: null,
  openRecord: null,
  recordFilters: {},
  galleryPreset: null,
  history: {},

  setRecordFilters: (appId, patch) =>
    set((s) => ({
      recordFilters: {
        ...s.recordFilters,
        [appId]: { ...(s.recordFilters[appId] ?? EMPTY_RECORD_FILTERS), ...patch },
      },
    })),

  clearRecordFilters: (appId) =>
    set((s) => {
      if (!(appId in s.recordFilters)) return s;
      const next = { ...s.recordFilters };
      delete next[appId];
      return { recordFilters: next };
    }),

  openGalleryForEvent: (eventId) => set({ galleryPreset: { picked: "event_signup", eventId } }),
  clearGalleryPreset: () => set({ galleryPreset: null }),

  refresh: async (selectFirst = true) => {
    const request = ++listRequest;
    const previousSelection = selection;
    try {
      const list = await api.listMiniApps();
      if (request !== listRequest) return;
      set({ list, loaded: true, listError: false });
      if (!selectFirst || previousSelection !== selection) return;
      const { currentId, draft, saved } = get();
      if (currentId && !list.some((a) => a.id === currentId) && !isDirty(draft, saved)) {
        set({ currentId: null, saved: null, draft: null });
      }
      if (!get().currentId && list.length) await get().open(list[0].id);
    } catch {
      if (request === listRequest) set({ listError: true });
    }
  },

  open: async (id) => {
    const request = ++selection;
    if (id === get().currentId && get().saved) return true;
    if (!(await flushDraft(get, request))) return false;
    try {
      const app = await api.getMiniApp(id);
      while (request === selection) {
        if (!isDirty(get().draft, get().saved) && !saving) {
          set({ currentId: id, saved: app, draft: asDraft(app), tab: "overview", recordSearch: null });
          return true;
        }
        if (!(await flushDraft(get, request))) break;
      }
      return false;
    } catch (e) {
      if (request === selection) toast(`Couldn't open mini app: ${e}`);
      return false;
    }
  },

  create: async (from, opts) => {
    const request = ++selection;
    if (!(await flushDraft(get, request))) return false;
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
      if (await flushDraft(get, request) && request === selection && !isDirty(get().draft, get().saved)) {
        set({ currentId: app.id, saved: app, draft: asDraft(app), tab: opts?.tab ?? "fields", recordSearch: null });
      }
      await get().refresh(false);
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

  setTab: (tab) =>
    set((s) => {
      if (s.tab === "records" && tab !== "records" && s.currentId) {
        const current = s.recordFilters[s.currentId];
        if (current && current.typed.trim() !== current.search) {
          return {
            tab,
            recordFilters: {
              ...s.recordFilters,
              [s.currentId]: { ...current, search: current.typed.trim() },
            },
          };
        }
      }
      return { tab };
    }),

  save: async () => {
    if (saving) return saving;
    const { draft, saved } = get();
    if (!draft || !saved) return null;
    if (!isDirty(draft, saved)) return saved;
    const issue = validateMiniAppDraftIssue(draft);
    if (issue) {
      set({ tab: issue.tab });
      toast(issue.message);
      return null;
    }
    const slug = slugify(draft.slug);
    if (saved.published && slug && slug !== saved.slug && !window.confirm(
      'Change the published URL to /apps/' + slug + '? Existing links and printed QR codes will stop working.',
    )) return null;
    set({ saving: true });
    saving = api.saveMiniApp(draft).then((app) => {
      set((s) => {
        const now = s.draft;
        return {
          ...(s.currentId === app.id && now ? {
            saved: app,
            draft: now === draft ? asDraft(app) : { ...now, slug: now.slug === draft.slug ? app.slug : now.slug },
          } : {}),
          list: s.list.map((a) =>
            a.id === app.id
              ? { ...a, name: app.name, slug: app.slug, revision: app.revision, records: app.records, updatedAt: app.updatedAt }
              : a,
          ),
        };
      });
      void get().refresh(false);
      return app;
    }).catch((e) => {
      toast(`Couldn't save: ${e}`);
      return null;
    }).finally(() => {
      saving = null;
      set({ saving: false });
    });
    return saving;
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
      set((s) => {
        const nextFilters = { ...s.recordFilters };
        delete nextFilters[id];
        return s.currentId === id
          ? { currentId: null, saved: null, draft: null, recordFilters: nextFilters }
          : { recordFilters: nextFilters };
      });
      await get().refresh();
      return result;
    } catch (e) {
      toast(`Couldn't delete: ${e}`);
      return null;
    }
  },

  showEventRecords: (eventId) =>
    set((s) => ({
      tab: "records",
      recordSearch: null,
      ...(s.currentId
        ? { recordFilters: { ...s.recordFilters, [s.currentId]: { ...EMPTY_RECORD_FILTERS, eventId } } }
        : {}),
    })),
  showRecord: (confirmation) =>
    set((s) => ({
      tab: "records",
      recordSearch: confirmation,
      openRecord: { confirmation, returnTo: s.tab === "records" ? null : s.tab },
      ...(s.currentId
        ? {
            recordFilters: {
              ...s.recordFilters,
              [s.currentId]: { ...EMPTY_RECORD_FILTERS, typed: confirmation, search: confirmation },
            },
          }
        : {}),
    })),

  setPublished: (id, published) =>
    set((s) => ({
      saved: s.saved?.id === id ? { ...s.saved, published } : s.saved,
      list: s.list.map((a) => (a.id === id ? { ...a, published } : a)),
    })),

  recordsChanged: () => {
    set((s) => ({ recordsVersion: s.recordsVersion + 1 }));
    const id = get().currentId;
    void get().refresh(false);
    if (id) {
      const saved = get().saved;
      void api.getMiniApp(id).then((app) => {
        if (saved && get().saved === saved) set({ saved: { ...saved, records: app.records } });
      }).catch(() => {});
    }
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
async function flushDraft(get: () => MiniAppsState, request: number): Promise<boolean> {
  while (request === selection && (saving || isDirty(get().draft, get().saved))) {
    if (!(await get().save())) return false;
  }
  return request === selection;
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

/** **Duplicate** (#400): a new, unpublished form from `source`'s questions
 * and guest wording. Never copies records, the link (a new slug is made),
 * publication or the access code. The event link is kept only when asked:
 * without it the copy keeps its event mode with no event picked, so Share
 * asks for one before guests can sign up. */
export function duplicateFrom(
  source: { name: string; fields: JsonValue; settings: MiniAppSettings },
  opts: { name?: string; keepEvents: boolean },
): { name: string; fields: JsonValue; settings: MiniAppSettings } {
  const event = opts.keepEvents
    ? { ...source.settings.event, eventIds: [...source.settings.event.eventIds] }
    : { ...source.settings.event, eventId: null, eventIds: [] };
  return {
    name: opts.name?.trim() || `${source.name} (copy)`,
    fields: structuredClone(source.fields),
    settings: { ...structuredClone(source.settings), accessCode: "", event },
  };
}

/** Whether `settings` links any event, so Duplicate asks about keeping it. */
export function linksEvents(settings: MiniAppSettings): boolean {
  const e = settings.event;
  return (e.mode === "one" && !!e.eventId) || (e.mode === "guest_picks" && e.eventIds.length > 0);
}
