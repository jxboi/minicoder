// The browser simulator's events (docs/MINI-APPS-PLAN.md, Phase 1b): the
// same commands as `flow-app`'s `Events`, kept in localStorage under
// `minicoder.dev.events`. Seats are taken by the mini apps simulator's
// submit, through `takeSeats` here.
import { localTimeZone, localToUtc, registrationOpen } from "./events";
import type { Event, EventDraft } from "./types";

export const EVENTS_KEY = "minicoder.dev.events";

type Stored = Omit<Event, "seatsLeft" | "open" | "records" | "waitlisted" | "reservedUsed" | "reserving" | "reserveUntilAt">;

function load(): Stored[] {
  try {
    const list = JSON.parse(localStorage.getItem(EVENTS_KEY) ?? "null");
    if (Array.isArray(list)) return list;
  } catch {
    // A broken entry starts over.
  }
  return [];
}
const store = (list: Stored[]) => localStorage.setItem(EVENTS_KEY, JSON.stringify(list));

/** Records per event, from the mini apps simulator, so this file needn't load it. */
function recordCounts(): Map<string, number> {
  return countRecords(() => true);
}

function countRecords(keep: (r: { status?: string | null }) => boolean): Map<string, number> {
  const counts = new Map<string, number>();
  try {
    const db = JSON.parse(localStorage.getItem("minicoder.dev.miniApps") ?? "null");
    for (const r of db?.records ?? []) if (r.eventId && keep(r)) counts.set(r.eventId, (counts.get(r.eventId) ?? 0) + 1);
  } catch {
    // No records yet.
  }
  return counts;
}

function view(e: Stored, counts: Map<string, number>, now = Date.now()): Event {
  return {
    ...e,
    seatsLeft: e.quota == null ? null : Math.max(0, e.quota - e.seatsTaken),
    open: registrationOpen(e, now),
    records: counts.get(e.id) ?? 0,
    overflowList: e.overflowList ?? null,
    strictOrder: e.strictOrder ?? false,
    carryOver: e.carryOver ?? [],
    waitlisted: countRecords((r) => r.status === "waitlisted").get(e.id) ?? 0,
    // The simulator doesn't hold reserved seats back (Phase 5 needs the real backend).
    priorityList: e.priorityList ?? null,
    reservedSeats: e.reservedSeats ?? 0,
    reserveUntil: e.reserveUntil ?? null,
    reserveUntilAt: null,
    reservedUsed: 0,
    reserving: false,
  };
}

export async function list(): Promise<Event[]> {
  const counts = recordCounts();
  return load()
    .sort((a, b) => a.startsAt - b.startsAt || a.name.localeCompare(b.name))
    .map((e) => view(e, counts));
}

export function get(id: string): Event {
  const e = load().find((x) => x.id === id);
  if (!e) throw `event \`${id}\` not found`;
  return view(e, recordCounts());
}

const when = (what: string, text: string, tz: string) => {
  try {
    return localToUtc(text, tz);
  } catch (e) {
    throw `${what}: ${e}`;
  }
};

export async function save(d: EventDraft): Promise<Event> {
  const name = d.name.trim();
  if (!name) throw "Give the event a name";
  const tz = d.timeZone.trim() || localTimeZone();
  let startsAt: number;
  let endsAt: number;
  const ends = d.allDay && !d.ends.trim() ? d.starts.trim() : d.ends.trim();
  if (d.allDay) {
    if (!/^\d{4}-\d{2}-\d{2}$/.test(d.starts.trim())) throw "Starts: enter a date";
    startsAt = when("Starts", d.starts, tz);
    const next = new Date(`${ends}T00:00:00Z`);
    next.setUTCDate(next.getUTCDate() + 1);
    endsAt = when("Ends", next.toISOString().slice(0, 10), tz);
  } else {
    startsAt = when("Starts", d.starts, tz);
    endsAt = when("Ends", d.ends, tz);
  }
  if (endsAt <= startsAt) throw "Ends must be after Starts";
  if (d.quota != null && d.quota < 0) throw "A quota can't be below 0";
  const opt = (what: string, t: string | null) => (t && t.trim() ? [t.trim(), when(what, t, tz)] as const : [null, null] as const);
  const [opens, opensAt] = opt("Registration opens", d.opens);
  const [closes, closesAt] = opt("Registration closes", d.closes);
  if (opensAt != null && closesAt != null && closesAt <= opensAt) throw "Registration must close after it opens";
  const all = load();
  const now = Date.now();
  const fields = {
    name,
    description: d.description.trim(),
    location: d.location.trim(),
    starts: d.starts.trim(),
    ends,
    timeZone: tz,
    allDay: d.allDay,
    startsAt,
    endsAt,
    quota: d.quota,
    seatsBy: d.seatsBy?.trim() || null,
    opens,
    closes,
    opensAt,
    closesAt,
    closed: d.closed,
    overflowList: d.overflowList ?? null,
    strictOrder: d.strictOrder ?? false,
    carryOver: d.carryOver ?? [],
    priorityList: d.priorityList ?? null,
    reservedSeats: d.reservedSeats ?? 0,
    reserveUntil: d.reserveUntil ?? null,
    updatedAt: now,
  };
  let saved: Stored;
  if (d.id) {
    const i = all.findIndex((e) => e.id === d.id);
    if (i < 0) throw `event \`${d.id}\` not found`;
    saved = all[i] = { ...all[i], ...fields };
  } else {
    saved = { id: crypto.randomUUID(), seatsTaken: 0, createdAt: now, ...fields };
    all.push(saved);
  }
  store(all);
  return view(saved, recordCounts());
}

export function setClosed(id: string, closed: boolean): Event {
  const all = load();
  const event = all.find((item) => item.id === id);
  if (!event) throw `event \`${id}\` not found`;
  event.closed = closed;
  event.updatedAt = Date.now();
  store(all);
  return view(event, recordCounts());
}

export async function remove(id: string, linkedApp: (id: string) => string | null): Promise<void> {
  const e = get(id);
  if (e.records > 0) throw `“${e.name}” has ${e.records} ${e.records === 1 ? "record" : "records"}, so it can't be deleted. Close it instead.`;
  const app = linkedApp(id);
  if (app) throw `“${app}” links “${e.name}”. Unlink it in the mini app's Settings first.`;
  store(load().filter((x) => x.id !== id));
}

/** Adds `seats` to an event's count (negative gives them back). */
export function takeSeats(id: string, seats: number) {
  const all = load();
  const e = all.find((x) => x.id === id);
  if (!e) return;
  e.seatsTaken = Math.max(0, e.seatsTaken + seats);
  store(all);
}
