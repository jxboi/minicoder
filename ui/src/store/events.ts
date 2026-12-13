// Events (docs/MINI-APPS-PLAN.md, Phase 1b): the list the Events section
// and a mini app's Event settings share. Seats change as records arrive,
// so both refresh it when they open and after a submission. Unsaved drafts
// stay in memory per event across switches (#153) without auto-saving.
import { create } from "zustand";
import { eventDraftProblem, localTimeZone } from "../lib/events";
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
    overflowList: null,
    strictOrder: false,
    carryOver: [],
    priorityList: null,
    reservedSeats: 0,
    reserveUntil: null,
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
  overflowList: e.overflowList,
  strictOrder: e.strictOrder,
  carryOver: e.carryOver,
  priorityList: e.priorityList,
  reservedSeats: e.reservedSeats,
  reserveUntil: e.reserveUntil,
});

/** **Duplicate event**: the reusable details of a saved event as a new,
 * unsaved draft. Never copies sign-ups, seats used, share links or
 * closure state, and leaves the source as it is (#261). */
export function duplicateEventDraft(e: Event): EventDraft {
  return {
    ...draftOf(e),
    id: null,
    name: `${e.name} (copy)`,
    closed: false,
    // Its own waitlist, if any: never the original's line.
    overflowList: null,
    carryOver: [],
    priorityList: null,
    reservedSeats: 0,
    reserveUntil: null,
  };
}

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
  listError: boolean;
  selectedId: string | null;
  creatingNew: boolean;
  /** The saved event the new draft was copied from, if any (#261). */
  duplicatedFrom: { id: string; name: string } | null;
  drafts: Record<string, EventDraft>;
  /** Last timed values per draft key so toggling All day on and back off preserves them (#180). */
  lastTimes: Record<string, EventTimes>;
  /** Last limited seat quota per draft key so toggling No limit on and back off preserves it (#181). */
  lastQuota: Record<string, number>;
  saving: string | null;
  changingRegistration: boolean;
  refresh: () => Promise<void>;
  open: (id: string) => void;
  startNew: () => void;
  /** Copies a saved event into the new, unsaved draft (#261). */
  duplicate: (id: string) => void;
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
  if (key !== s.saving && saved && !isEventDraftDirty(next, saved)) delete drafts[key];
  else drafts[key] = next;
  return drafts;
}

let listRequest = 0;

export const useEvents = create<EventsState>()((set, get) => ({
  list: [],
  loaded: false,
  listError: false,
  selectedId: null,
  creatingNew: false,
  duplicatedFrom: null,
  drafts: {},
  lastTimes: {},
  lastQuota: {},
  saving: null,
  changingRegistration: false,

  refresh: async () => {
    const request = ++listRequest;
    try {
      const list = await api.listEvents();
      if (request !== listRequest) return;
      set((s) => {
        const ids = new Set(list.map((e) => e.id));
        const keep = <T,>(rec: Record<string, T>) =>
          Object.fromEntries(Object.entries(rec).filter(([k]) => k === NEW_EVENT_KEY || ids.has(k)));
        const selectedId = s.selectedId && ids.has(s.selectedId) ? s.selectedId : !s.creatingNew && list.length ? list[0].id : null;
        return { list, loaded: true, listError: false, drafts: keep(s.drafts), lastTimes: keep(s.lastTimes), lastQuota: keep(s.lastQuota), selectedId };
      });
    } catch {
      if (request === listRequest) set({ listError: true });
    }
  },

  open: (id) => set({ selectedId: id, creatingNew: false }),

  duplicate: (id) =>
    set((s) => {
      const source = s.list.find((e) => e.id === id);
      if (!source) return s;
      const lastTimes = { ...s.lastTimes };
      const lastQuota = { ...s.lastQuota };
      delete lastTimes[NEW_EVENT_KEY];
      delete lastQuota[NEW_EVENT_KEY];
      if (source.quota != null) lastQuota[NEW_EVENT_KEY] = source.quota;
      return {
        selectedId: null,
        creatingNew: true,
        duplicatedFrom: { id: source.id, name: source.name },
        drafts: { ...s.drafts, [NEW_EVENT_KEY]: duplicateEventDraft(source) },
        lastTimes,
        lastQuota,
      };
    }),

  startNew: () =>
    set((s) => ({
      selectedId: null,
      creatingNew: true,
      duplicatedFrom: s.drafts[NEW_EVENT_KEY] ? s.duplicatedFrom : null,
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
      if (!key || s.saving === key) return s;
      const drafts = { ...s.drafts };
      const lastTimes = { ...s.lastTimes };
      const lastQuota = { ...s.lastQuota };
      delete drafts[key];
      delete lastTimes[key];
      delete lastQuota[key];
      return { drafts, lastTimes, lastQuota, creatingNew: false, duplicatedFrom: key === NEW_EVENT_KEY ? null : s.duplicatedFrom, selectedId: key === NEW_EVENT_KEY ? s.list[0]?.id ?? null : s.selectedId };
    }),

  save: async () => {
    const state = get();
    if (state.saving || state.changingRegistration) return null;
    const pending = activeDraft(state);
    if (!pending) return null;
    const { key, base: active } = pending;
    const problem = eventDraftProblem(active);
    if (problem) {
      toast(`Couldn't save: ${problem}`);
      return null;
    }
    set({ saving: key });
    try {
      const saved = await api.saveEvent(active);
      set((s) => {
        const nextDrafts = { ...s.drafts };
        const nextTimes = { ...s.lastTimes };
        const nextQuota = { ...s.lastQuota };
        delete nextDrafts[key];
        delete nextTimes[key];
        delete nextQuota[key];
        const latest = s.drafts[key];
        if (latest && latest !== active) {
          const savedDraft = draftOf(saved);
          for (const field of Object.keys(active) as (keyof EventDraft)[]) {
            if (active[field] !== latest[field]) Object.assign(savedDraft, { [field]: latest[field] });
          }
          if (isEventDraftDirty(savedDraft, saved)) nextDrafts[saved.id] = savedDraft;
          if (s.lastTimes[key]) nextTimes[saved.id] = s.lastTimes[key];
          if (s.lastQuota[key] !== undefined) nextQuota[saved.id] = s.lastQuota[key];
        }
        const list = active.id
          ? s.list.map((event) => event.id === saved.id ? saved : event)
          : [...s.list, saved];
        const stillSelected = (s.creatingNew ? NEW_EVENT_KEY : s.selectedId) === key;
        return {
          list, drafts: nextDrafts, lastTimes: nextTimes, lastQuota: nextQuota,
          ...(stillSelected ? { selectedId: saved.id, creatingNew: false } : {}),
          ...(key === NEW_EVENT_KEY ? { duplicatedFrom: null } : {}),
        };
      });
      await get().refresh();
      toast(active.id ? `Saved “${saved.name}”` : `Created “${saved.name}”`);
      return saved;
    } catch (e) {
      toast(`Couldn't save: ${e}`);
      return null;
    } finally {
      set({ saving: null });
    }
  },

  setRegistration: async (id, closed) => {
    const { saving, changingRegistration } = get();
    if (saving || changingRegistration) return;
    set({ changingRegistration: true });
    try {
      const saved = await api.setEventClosed(id, closed);
      listRequest++;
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
          list: s.list.filter((event) => event.id !== id),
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
