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

interface EventTimes {
  startsTime: string;
  endsTime: string;
}

const timePart = (value: string, fallback: string) => {
  const i = value.indexOf("T");
  return i === -1 ? fallback : value.slice(i + 1) || fallback;
};

const combineDateAndTime = (dateStr: string, time: string) => {
  const date = dateStr.slice(0, 10);
  return date ? `${date}T${time}` : "";
};

interface EventsState {
  list: Event[];
  loaded: boolean;
  selectedId: string | null;
  creatingNew: boolean;
  drafts: Record<string, EventDraft>;
  /** Last timed values per draft key so toggling All day on and back off preserves them (#180). */
  lastTimes: Record<string, EventTimes>;
  /** Last limited seat quota per draft key so toggling No limit on and back off preserves it (#181). */
  lastQuota: Record<string, number>;
  saving: boolean;
  changingRegistration: boolean;
  refresh: () => Promise<void>;
  open: (id: string) => void;
  startNew: () => void;
  edit: (patch: Partial<EventDraft>) => void;
  setAllDay: (allDay: boolean) => void;
  setNoLimit: (noLimit: boolean) => void;
  discard: () => void;
  save: () => Promise<Event | null>;
  setRegistration: (id: string, closed: boolean) => Promise<void>;
  remove: (id: string) => Promise<boolean>;
}

function activeDraft(s: EventsState): { key: string; saved: Event | null; base: EventDraft } | null {
  const key = s.creatingNew ? NEW_EVENT_KEY : s.selectedId;
  if (!key) return null;
  const saved = s.creatingNew ? null : (s.list.find((e) => e.id === key) ?? null);
  const base = s.drafts[key] ?? (saved ? draftOf(saved) : null);
  return base ? { key, saved, base } : null;
}

function applyDraft(s: EventsState, key: string, saved: Event | null, next: EventDraft): Record<string, EventDraft> {
  const drafts = { ...s.drafts };
  if (saved && !isEventDraftDirty(next, saved)) delete drafts[key];
  else drafts[key] = next;
  return drafts;
}

export const useEvents = create<EventsState>()((set, get) => ({
  list: [],
  loaded: false,
  selectedId: null,
  creatingNew: false,
  drafts: {},
  lastTimes: {},
  lastQuota: {},
  saving: false,
  changingRegistration: false,

  refresh: async () => {
    try {
      const list = await api.listEvents();
      set((s) => {
        const ids = new Set(list.map((e) => e.id));
        const keep = <T,>(rec: Record<string, T>) =>
          Object.fromEntries(Object.entries(rec).filter(([k]) => k === NEW_EVENT_KEY || ids.has(k)));
        const selectedId = s.selectedId && ids.has(s.selectedId) ? s.selectedId : !s.creatingNew && list.length ? list[0].id : null;
        return { list, loaded: true, drafts: keep(s.drafts), lastTimes: keep(s.lastTimes), lastQuota: keep(s.lastQuota), selectedId };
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
      const active = activeDraft(s);
      if (!active) return s;
      const next = { ...active.base, ...patch };
      return { drafts: applyDraft(s, active.key, active.saved, next) };
    }),

  setAllDay: (allDay) =>
    set((s) => {
      const active = activeDraft(s);
      if (!active) return s;
      const { key, saved, base } = active;
      if (allDay === base.allDay) return s;
      if (allDay) {
        const lastTimes = {
          ...s.lastTimes,
          [key]: {
            startsTime: timePart(base.starts, "19:00"),
            endsTime: timePart(base.ends, "23:00"),
          },
        };
        const next: EventDraft = {
          ...base,
          allDay: true,
          starts: base.starts.slice(0, 10),
          ends: base.ends.slice(0, 10),
        };
        return { lastTimes, drafts: applyDraft(s, key, saved, next) };
      }
      const remembered = s.lastTimes[key];
      const next: EventDraft = {
        ...base,
        allDay: false,
        starts: combineDateAndTime(base.starts, remembered?.startsTime ?? "19:00"),
        ends: combineDateAndTime(base.ends || base.starts, remembered?.endsTime ?? "23:00"),
      };
      return { drafts: applyDraft(s, key, saved, next) };
    }),

  setNoLimit: (noLimit) =>
    set((s) => {
      const active = activeDraft(s);
      if (!active) return s;
      const { key, saved, base } = active;
      if (noLimit === (base.quota == null)) return s;
      if (noLimit) {
        const lastQuota = base.quota != null ? { ...s.lastQuota, [key]: base.quota } : s.lastQuota;
        const next: EventDraft = { ...base, quota: null };
        return { lastQuota, drafts: applyDraft(s, key, saved, next) };
      }
      const next: EventDraft = { ...base, quota: s.lastQuota[key] ?? 100 };
      return { drafts: applyDraft(s, key, saved, next) };
    }),

  discard: () =>
    set((s) => {
      const key = s.creatingNew ? NEW_EVENT_KEY : s.selectedId;
      if (!key) return s;
      const drafts = { ...s.drafts };
      const lastTimes = { ...s.lastTimes };
      const lastQuota = { ...s.lastQuota };
      if (key === NEW_EVENT_KEY) drafts[NEW_EVENT_KEY] = blankEventDraft();
      else delete drafts[key];
      delete lastTimes[key];
      delete lastQuota[key];
      return { drafts, lastTimes, lastQuota };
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
        const nextTimes = { ...s.lastTimes };
        const nextQuota = { ...s.lastQuota };
        for (const k of [key, saved.id]) {
          delete nextDrafts[k];
          delete nextTimes[k];
          delete nextQuota[k];
        }
        return { drafts: nextDrafts, lastTimes: nextTimes, lastQuota: nextQuota, selectedId: saved.id, creatingNew: false };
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
        const lastTimes = { ...s.lastTimes };
        const lastQuota = { ...s.lastQuota };
        delete drafts[id];
        delete lastTimes[id];
        delete lastQuota[id];
        return {
          drafts,
          lastTimes,
          lastQuota,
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
