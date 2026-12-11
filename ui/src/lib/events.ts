// Events and quotas (docs/MINI-APPS-PLAN.md, Phase 1b): what the Events
// section, a mini app's Event field and the browser simulator share. The
// Rust side (`crates/flow-app/src/events.rs`) is the authority on times
// and seats; these helpers only show them, and let the simulator agree.
import type { Event, EventDraft, EventLink, JsonValue, MiniAppRecord } from "./types";

export type EventPhase = "upcoming" | "running" | "past";

/** Upcoming until it starts, running until it ends, then past. */
export function eventPhase(e: Pick<Event, "startsAt" | "endsAt">, now = Date.now()): EventPhase {
  return now < e.startsAt ? "upcoming" : now < e.endsAt ? "running" : "past";
}

/** Whether it takes registrations at `now`: not closed by hand, and
 * between opening (or always) and closing (or the start). */
export function registrationOpen(e: Pick<Event, "closed" | "opensAt" | "closesAt" | "startsAt">, now = Date.now()): boolean {
  return !e.closed && (e.opensAt == null || now >= e.opensAt) && now < (e.closesAt ?? e.startsAt);
}

/** A registration window that closes at or before it opens (#281).
 * Typed times (`2027-01-12T19:00`) compare correctly as text. */
export function registrationWindowProblem(opens: string | null, closes: string | null): string | null {
  const o = opens?.trim();
  const c = closes?.trim();
  return o && c && c <= o ? "Closes is before Opens, so sign-ups would never open." : null;
}

/** Ends at or before Starts. The server refuses it too; this lets the
 * editor stop it before Save. An all-day event may end on its first day. */
export function eventTimesProblem(d: Pick<EventDraft, "starts" | "ends" | "allDay">): string | null {
  const s = d.starts.trim();
  const e = d.ends.trim();
  if (!s || !e) return null;
  return (d.allDay ? e < s : e <= s) ? "Ends must be after Starts." : null;
}

/** What stops a draft from saving, checked before it goes to the server. */
export function eventDraftProblem(d: Pick<EventDraft, "starts" | "ends" | "allDay" | "opens" | "closes">): string | null {
  return eventTimesProblem(d) ?? registrationWindowProblem(d.opens, d.closes);
}

/** "112 of 150 seats", "3 seats taken · no limit", "4 of 3 seats · over quota". */
export function seatsText(e: Pick<Event, "quota" | "seatsTaken">): string {
  if (e.quota == null) return `${e.seatsTaken} ${e.seatsTaken === 1 ? "seat" : "seats"} taken · no limit`;
  const base = `${e.seatsTaken} of ${e.quota} ${e.quota === 1 ? "seat" : "seats"}`;
  return e.seatsTaken > e.quota ? `${base} · over quota` : base;
}

/** Few enough seats left to tell the guest: 10 or fewer, or a fifth of the quota. */
export function seatsLow(e: Pick<Event, "quota" | "seatsLeft">): boolean {
  return e.quota != null && e.seatsLeft != null && e.seatsLeft > 0 && e.seatsLeft <= Math.max(10, Math.ceil(e.quota * 0.2));
}

export interface EventOption {
  id: string;
  name: string;
  /** Its name, date, and "N seats left" when few are, or "Full". */
  label: string;
  full: boolean;
}

/** The events a guest may pick on a **Guest picks** form: the ticked ones
 * still open for registration, soonest first. One that filled up stays
 * listed as "Full" so the guest sees why. */
export function pickOptions(events: Event[], link: EventLink, now = Date.now()): EventOption[] {
  return events
    .filter((e) => link.eventIds.includes(e.id) && registrationOpen(e, now))
    .sort((a, b) => a.startsAt - b.startsAt)
    .map((e) => {
      const full = e.seatsLeft === 0;
      // The day alone keeps the seats left in view in a narrow select.
      const when = formatEventTime(e.startsAt, e.timeZone, true);
      const extra = full ? " · Full" : seatsLow(e) ? ` · ${e.seatsLeft} ${e.seatsLeft === 1 ? "seat" : "seats"} left` : "";
      return { id: e.id, name: e.name, label: `${e.name} · ${when}${extra}`, full };
    });
}

/** The computer's time zone, as a new event's default. */
export function localTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

/** A time zone's wall clock at `ms`, as if it were UTC, in ms. */
function wallMs(ms: number, timeZone: string): number {
  const parts = new Intl.DateTimeFormat("en-US", {
    timeZone,
    hourCycle: "h23",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  }).formatToParts(new Date(ms));
  const n = (t: string) => Number(parts.find((p) => p.type === t)?.value ?? 0);
  return Date.UTC(n("year"), n("month") - 1, n("day"), n("hour"), n("minute"), n("second"));
}

const LOCAL = /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2}))?)?$/;

/** `2026-03-08T01:30` in `timeZone` as UTC ms, as the Rust side works it
 * out: a time the clocks skip is an error, one they pass twice is the
 * first. A bare date is its midnight. */
export function localToUtc(text: string, timeZone: string): number {
  const m = LOCAL.exec(text.trim());
  if (!m) throw "enter a date and time";
  const target = Date.UTC(+m[1], +m[2] - 1, +m[3], +(m[4] ?? 0), +(m[5] ?? 0), +(m[6] ?? 0));
  const tz = timeZone || "UTC";
  const offsets = new Set([-12, 0, 12].map((h) => wallMs(target + h * 3_600_000, tz) - (target + h * 3_600_000)));
  const fits = [...offsets].map((o) => target - o).filter((t) => wallMs(t, tz) === target);
  if (!fits.length) throw `${text.trim().replace("T", " ")} doesn't exist in ${tz}: the clocks go forward then`;
  return Math.min(...fits);
}

/** "Sat 31 Oct 2026, 19:00 EDT" in the event's own time zone; the day
 * alone for an all-day event. */
export function formatEventTime(ms: number, timeZone: string, allDay: boolean): string {
  const opts: Intl.DateTimeFormatOptions = { timeZone: timeZone || "UTC", weekday: "short", day: "numeric", month: "short", year: "numeric" };
  try {
    if (allDay) return new Intl.DateTimeFormat("en-GB", opts).format(new Date(ms)).replace(",", "");
    const day = new Intl.DateTimeFormat("en-GB", opts).format(new Date(ms)).replace(",", "");
    const time = new Intl.DateTimeFormat("en-US", { timeZone: timeZone || "UTC", hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZoneName: "short" }).format(new Date(ms));
    return `${day}, ${time}`;
  } catch {
    return new Date(ms).toISOString();
  }
}

/** An event's dates for a heading: "Sat 31 Oct 2026, 19:00 EDT – 23:00". */
export function eventWhen(e: Pick<Event, "startsAt" | "endsAt" | "timeZone" | "allDay">): string {
  if (e.allDay) {
    const first = formatEventTime(e.startsAt, e.timeZone, true);
    const last = formatEventTime(e.endsAt - 1, e.timeZone, true);
    return first === last ? first : `${first} – ${last}`;
  }
  return `${formatEventTime(e.startsAt, e.timeZone, false)} – ${formatEventTime(e.endsAt, e.timeZone, false)}`;
}

/** Above this many events, choosing one gets a search box (#330). */
export const EVENT_SEARCH_AT = 8;

/** An event's name, start and status as a picker lists it. */
export function eventChoiceLabel(e: Pick<Event, "name" | "startsAt" | "endsAt" | "timeZone" | "allDay" | "closed" | "open" | "seatsLeft">): string {
  const status = e.closed ? " · Closed" : e.seatsLeft === 0 ? " · Full" : !e.open ? " · Not taking sign-ups" : "";
  return `${e.name} · ${eventWhen(e).split(" – ")[0]}${status}`;
}

/** Whether every word of `query` is in its listed name, date or status,
 * ignoring case: "24 feb" finds the 24 February session (#330). */
export function eventMatches(e: Parameters<typeof eventChoiceLabel>[0], query: string): boolean {
  const text = eventChoiceLabel(e).toLowerCase().replace(/,/g, "");
  return query.toLowerCase().replace(/,/g, "").split(/\s+/).filter(Boolean).every((w) => text.includes(w));
}

/** `{{confirmation}}`, `{{status}}` and `{{event.*}}` in a thank-you
 * message, as `fill_thanks` fills them. */
export function fillThanks(template: string, record: Pick<MiniAppRecord, "confirmation" | "status">, event: Event | null): string {
  const values: Record<string, JsonValue> = event
    ? {
        name: event.name,
        starts: formatEventTime(event.startsAt, event.timeZone, event.allDay),
        ends: formatEventTime(event.allDay ? event.endsAt - 1 : event.endsAt, event.timeZone, event.allDay),
        location: event.location,
        seats_left: event.seatsLeft ?? "No limit",
      }
    : {};
  let out = template.replaceAll("{{confirmation}}", record.confirmation).replaceAll("{{status}}", record.status ?? "");
  for (const key of ["name", "starts", "ends", "location", "seats_left"]) out = out.replaceAll(`{{event.${key}}}`, String(values[key] ?? ""));
  return out;
}

/** "Sorry, Gala Night is full", or that its registration is closed. */
export function fullMessage(name: string, reason: string | null): string {
  return reason === "closed" ? `Sorry, registration for ${name} is closed` : `Sorry, ${name} is full`;
}

/** The type of the field a **Guest picks** form uses to pick an event. */
export const EVENT_FIELD_TYPE = "event";

/** The form's Event field, as `event_field` finds it: the first of its type. */
export function eventField(fields: JsonValue): { name: string; label: string } | null {
  if (!Array.isArray(fields)) return null;
  for (const f of fields) {
    if (f && typeof f === "object" && !Array.isArray(f) && f.type === EVENT_FIELD_TYPE) {
      const label = String(f.label ?? "").trim();
      const name = String(f.name ?? "").trim() || label.toLowerCase().replaceAll(" ", "_");
      return { name, label: label || name };
    }
  }
  return null;
}

/** The seats a record takes: its `seatsBy` answer, at least one, rounded up. */
export function seatsFor(seatsBy: string | null, values: Record<string, JsonValue>): number {
  const v = seatsBy ? values[seatsBy] : null;
  const n = typeof v === "number" ? v : typeof v === "string" && v.trim() ? Number(v) : NaN;
  return Number.isFinite(n) ? Math.max(1, Math.ceil(n)) : 1;
}

/** Finds the picked event among `allowed` by id, else exact name with case
 * ignored; refuses an unknown or ambiguous name. */
export function matchEvent(answer: string, allowed: Event[]): Event {
  const a = answer.trim();
  const byId = allowed.find((e) => e.id === a);
  if (byId) return byId;
  const named = allowed.filter((e) => e.name.trim().toLowerCase() === a.toLowerCase());
  if (named.length === 1) return named[0];
  if (!named.length) throw `No open event called “${a}”`;
  throw `${named.length} events are called “${a}”; pick one by its id`;
}
