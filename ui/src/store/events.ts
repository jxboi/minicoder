// Events (docs/MINI-APPS-PLAN.md, Phase 1b): the list the Events section
// and a mini app's Event settings share. Seats change as records arrive,
// so both refresh it when they open and after a submission. Unsaved drafts
// stay in memory per event across switches (#153) without auto-saving.
import { create } from "zustand";
import { localTimeZone } from "../lib/events";
import { api } from "../lib/ipc";
import type { Event, EventDraft } from "../lib/types";
import { toast } from "./toast";

export const NEW_EVENT_KEY = "__new__";

const pad = (n: number) => String(n).padStart(2, "0");
const day = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** A new event: a week from now, 19:00 to 23:00, in this computer's zone. */
export function blankEventDraft(now = Date.now()): EventDraft {
  const d = new Date(now + 7 * 86_400_000);
  return {
    id: null,
    name: "",
    description: "",
    location: "",
    starts: `${day(d)}T19:00`,
    ends: `${day(d)}T23:00`,
    timeZone: localTimeZone(),
    allDay: false,
    quota: 100,
    seatsBy: null,
    opens: null,
    closes: null,
    closed: false,
  };
}

export const draftOf = (e: Event): EventDraft => ({
  id: e.id,
  name: e.name,
  description: e.description,
  location: e.location,
  starts: e.starts,
  ends: e.ends,
  timeZone: e.timeZone,
  allDay: e.allDay,
  quota: e.quota,
  seatsBy: e.seatsBy,
  opens: e.opens,
  closes: e.closes,
  closed: e.closed,
});

export function isEventDraftDirty(draft: EventDraft | null, saved: Event | null): boolean {
  if (!draft) return false;
  return !saved || JSON.stringify(draftOf(saved)) !== JSON.stringify(draft);
}

interface EventsState {
  list: Event[];
  loaded: boolean;
  selectedId: string | null;
  creatingNew: boolean;
  drafts: Record<string, EventDraft>;
  saving: boolean;
  changingRegistration: boolean;
  refresh: () => Promise<void>;
  open: (id: string) => void;
  startNew: () => void;
  edit: (patch: Partial<EventDraft>) => void;
  discard: () => void;
  save: () => Promise<Event | null>;
  setRegistration: (id: string, closed: boolean) => Promise<void>;
  remove: (id: string) => Promise<boolean>;
}

export const useEvents = create<EventsState>()((set, get) => ({
  list: [],
  loaded: false,
  selectedId: null,
  creatingNew: false,
  drafts: {},
  saving: false,
  changingRegistration: false,

  refresh: async () => {
    try {
      const list = await api.listEvents();
      set((s) => {
        const ids = new Set(list.map((e) => e.id));
        const drafts: Record<string, EventDraft> = {};
        for (const [k, d] of Object.entries(s.drafts)) {
          if (k === NEW_EVENT_KEY || ids.has(k)) drafts[k] = d;
        }
        const selectedId = s.selectedId && ids.has(s.selectedId) ? s.selectedId : !s.creatingNew && list.length ? list[0].id : null;
        return { list, loaded: true, drafts, selectedId };
      });
    } catch (e) {
      set({ loaded: true });
      toast(`Couldn't load events: ${e}`);
    }
  },

  open: (id) => set({ selectedId: id, creatingNew: false }),

  startNew: () =>
    set((s) => ({
      selectedId: null,
      creatingNew: true,
      drafts: s.drafts[NEW_EVENT_KEY] ? s.drafts : { ...s.drafts, [NEW_EVENT_KEY]: blankEventDraft() },
    })),

  edit: (patch) =>
    set((s) => {
      const key = s.creatingNew ? NEW_EVENT_KEY : s.selectedId;
      if (!key) return s;
      const saved = s.creatingNew ? null : (s.list.find((e) => e.id === key) ?? null);
      const base = s.drafts[key] ?? (saved ? draftOf(saved) : null);
      if (!base) return s;
      const next = { ...base, ...patch };
      const drafts = { ...s.drafts };
      if (saved && !isEventDraftDirty(next, saved)) delete drafts[key];
      else drafts[key] = next;
      return { drafts };
    }),

  discard: () =>
    set((s) => {
      const key = s.creatingNew ? NEW_EVENT_KEY : s.selectedId;
      if (!key) return s;
      const drafts = { ...s.drafts };
      if (key === NEW_EVENT_KEY) drafts[NEW_EVENT_KEY] = blankEventDraft();
      else delete drafts[key];
      return { drafts };
    }),

  save: async () => {
    const { creatingNew, selectedId, list, drafts } = get();
    const key = creatingNew ? NEW_EVENT_KEY : selectedId;
    if (!key) return null;
    const current = creatingNew ? null : (list.find((e) => e.id === key) ?? null);
    const active = drafts[key] ?? (current ? draftOf(current) : null);
    if (!active) return null;
    set({ saving: true });
    try {
      const saved = await api.saveEvent(active);
      set((s) => {
        const nextDrafts = { ...s.drafts };
        delete nextDrafts[key];
        delete nextDrafts[saved.id];
        return { drafts: nextDrafts, selectedId: saved.id, creatingNew: false };
      });
      await get().refresh();
      toast(active.id ? `Saved “${saved.name}”` : `Created “${saved.name}”`);
      return saved;
    } catch (e) {
      toast(`Couldn't save: ${e}`);
      return null;
    } finally {
      set({ saving: false });
    }
  },

  setRegistration: async (id, closed) => {
    const { saving, changingRegistration } = get();
    if (saving || changingRegistration) return;
    set({ changingRegistration: true });
    try {
      const saved = await api.setEventClosed(id, closed);
      set((s) => {
        const drafts = { ...s.drafts };
        if (drafts[saved.id]) drafts[saved.id] = { ...drafts[saved.id], closed: saved.closed };
        return {
          list: s.list.map((event) => (event.id === saved.id ? saved : event)),
          drafts,
        };
      });
      toast(saved.closed ? "Registration closed" : "Manual registration closure removed");
    } catch (e) {
      toast(`Couldn't change registration: ${e}`);
    } finally {
      set({ changingRegistration: false });
    }
  },

  remove: async (id) => {
    const name = get().list.find((e) => e.id === id)?.name ?? "Event";
    try {
      await api.deleteEvent(id);
      set((s) => {
        const drafts = { ...s.drafts };
        delete drafts[id];
        return {
          drafts,
          selectedId: s.selectedId === id ? null : s.selectedId,
        };
      });
      await get().refresh();
      toast(`Deleted “${name}”`);
      return true;
    } catch (e) {
      toast(`Couldn't delete: ${e}`);
      return false;
    }
  },
}));
