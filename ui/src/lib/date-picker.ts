// The date and time picker's arithmetic (#347). Values are wall-clock text,
// the same as the native inputs gave: `2027-01-12` for a day and
// `2027-01-12T19:00` for a day and time. They compare correctly as text, so
// limits are plain string comparisons. Nothing here knows a time zone.

export type PickerMode = "date" | "datetime";

export type PickerLimits = {
  /** Earliest allowed value, in the picker's own format or as a day. */
  min?: string | null;
  /** Latest allowed value. */
  max?: string | null;
  /** The value must be after `min`, not equal to it (Ends after Starts). */
  minExclusive?: boolean;
  /** The value must be before `max`, not equal to it (Opens before Closes). */
  maxExclusive?: boolean;
};

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
export const MONTH_NAMES = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const pad = (n: number) => String(n).padStart(2, "0");

export function dayText(year: number, month: number, date: number): string {
  return `${String(year).padStart(4, "0")}-${pad(month + 1)}-${pad(date)}`;
}

/** `{ year, month (0-11), date }` of a `YYYY-MM-DD…` value, or null. */
export function splitDay(value: string | null | undefined): { year: number; month: number; date: number } | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(value?.trim() ?? "");
  if (!m) return null;
  const year = Number(m[1]);
  const month = Number(m[2]) - 1;
  const date = Number(m[3]);
  const check = new Date(Date.UTC(year, month, date));
  if (check.getUTCFullYear() !== year || check.getUTCMonth() !== month || check.getUTCDate() !== date) return null;
  return { year, month, date };
}

export const dayOf = (value: string | null | undefined): string => (splitDay(value) ? value!.trim().slice(0, 10) : "");

export function timeOf(value: string | null | undefined): string {
  const m = /T(\d{2}):(\d{2})/.exec(value ?? "");
  return m ? `${m[1]}:${m[2]}` : "";
}

export function daysInMonth(year: number, month: number): number {
  return new Date(Date.UTC(year, month + 1, 0)).getUTCDate();
}

/** The day `n` days after `day`. */
export function addDays(day: string, n: number): string {
  const d = splitDay(day)!;
  const t = new Date(Date.UTC(d.year, d.month, d.date + n));
  return dayText(t.getUTCFullYear(), t.getUTCMonth(), t.getUTCDate());
}

/** The same day `n` months on, kept inside the month (31 Jan + 1 → 28 Feb). */
export function addMonths(day: string, n: number): string {
  const d = splitDay(day)!;
  const first = new Date(Date.UTC(d.year, d.month + n, 1));
  const year = first.getUTCFullYear();
  const month = first.getUTCMonth();
  return dayText(year, month, Math.min(d.date, daysInMonth(year, month)));
}

/** Weeks of the month as day strings, `null` for padding, starting on `weekStart` (0 Sunday … 6 Saturday). */
export function monthGrid(year: number, month: number, weekStart = 0): (string | null)[][] {
  const lead = (new Date(Date.UTC(year, month, 1)).getUTCDay() - weekStart + 7) % 7;
  const cells: (string | null)[] = Array.from({ length: lead }, () => null);
  for (let date = 1; date <= daysInMonth(year, month); date++) cells.push(dayText(year, month, date));
  while (cells.length % 7) cells.push(null);
  const weeks: (string | null)[][] = [];
  for (let i = 0; i < cells.length; i += 7) weeks.push(cells.slice(i, i + 7));
  return weeks;
}

export function weekdayNames(weekStart = 0): string[] {
  return Array.from({ length: 7 }, (_, i) => WEEKDAYS[(weekStart + i) % 7]);
}

/** First day of the week for the user's locale; Sunday when the browser can't say. */
export function localeWeekStart(locale?: string): number {
  try {
    const loc = new Intl.Locale(locale ?? navigator.language) as Intl.Locale & {
      getWeekInfo?: () => { firstDay: number };
      weekInfo?: { firstDay: number };
    };
    const first = loc.getWeekInfo?.().firstDay ?? loc.weekInfo?.firstDay;
    return first ? first % 7 : 0;
  } catch {
    return 0;
  }
}

/** Whether any time on `day` is allowed. */
export function dayAllowed(day: string, limits: PickerLimits, mode: PickerMode): boolean {
  const lo = dayOf(limits.min);
  const hi = dayOf(limits.max);
  if (lo && day < lo) return false;
  if (hi && day > hi) return false;
  if (lo && day === lo && limits.minExclusive) {
    // A whole day equal to an exclusive limit is out. With times, the day
    // stays open while a 5-minute slot after the limit is left on it.
    return mode === "datetime" && (timeOf(limits.min) || "00:00") < "23:55";
  }
  if (hi && day === hi && limits.maxExclusive) {
    return mode === "datetime" && (timeOf(limits.max) || "00:00") > "00:00";
  }
  return true;
}

/** Whether a full value is inside the limits. */
export function valueAllowed(value: string, limits: PickerLimits, mode: PickerMode): boolean {
  const day = dayOf(value);
  if (!day || !dayAllowed(day, limits, mode)) return false;
  const v = mode === "date" ? day : value;
  const lo = limits.min ? (mode === "date" ? dayOf(limits.min) : withTime(limits.min, "00:00")) : "";
  const hi = limits.max ? (mode === "date" ? dayOf(limits.max) : withTime(limits.max, "23:59")) : "";
  if (lo && (limits.minExclusive ? v <= lo : v < lo)) return false;
  if (hi && (limits.maxExclusive ? v >= hi : v > hi)) return false;
  return true;
}

/** A day-or-datetime limit as a datetime, using `fallback` when it has no time. */
function withTime(value: string, fallback: string): string {
  return `${dayOf(value)}T${timeOf(value) || fallback}`;
}

/** `day` at `time`, moved to the first allowed time on that day when `time` isn't allowed. */
export function clampTimeOnDay(day: string, time: string, limits: PickerLimits, step = 5): string {
  const candidate = `${day}T${time}`;
  if (valueAllowed(candidate, limits, "datetime")) return candidate;
  for (let minutes = 0; minutes < 24 * 60; minutes += step) {
    const t = `${day}T${pad(Math.floor(minutes / 60))}:${pad(minutes % 60)}`;
    if (valueAllowed(t, limits, "datetime")) return t;
  }
  return candidate;
}

/** "Tue 12 Jan 2027" or "Tue 12 Jan 2027, 19:00": what the field shows, and what typing parses back. */
export function formatPickerValue(value: string, mode: PickerMode): string {
  const d = splitDay(value);
  if (!d) return value;
  const weekday = WEEKDAYS[new Date(Date.UTC(d.year, d.month, d.date)).getUTCDay()];
  const text = `${weekday} ${d.date} ${MONTHS[d.month]} ${d.year}`;
  const time = timeOf(value);
  return mode === "datetime" && time ? `${text}, ${time}` : text;
}

const MONTH_WORD = /^(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?$/i;
const WEEKDAY_WORD = /^(sun|mon|tue|wed|thu|fri|sat)[a-z]*\.?,?$/i;

function parseTime(text: string): string | null {
  const m = /^(\d{1,2})(?:[:.](\d{2}))?\s*(am|pm|a\.m\.|p\.m\.)?$/i.exec(text.trim());
  if (!m) return null;
  let hour = Number(m[1]);
  const minute = m[2] ? Number(m[2]) : 0;
  const suffix = m[3]?.toLowerCase().replace(/\./g, "");
  if (!m[2] && !suffix) return null;
  if (suffix) {
    if (hour < 1 || hour > 12) return null;
    hour = (hour % 12) + (suffix === "pm" ? 12 : 0);
  }
  if (hour > 23 || minute > 59) return null;
  return `${pad(hour)}:${pad(minute)}`;
}

/**
 * Reads a typed date, or date and time, back into the picker's format.
 * Accepts ISO (`2027-01-12`, `2027-01-12 19:00`, `2027-01-12T19:00`) and
 * month-named days in either order (`12 Jan 2027`, `Jan 12, 2027 7pm`,
 * `Tue 12 Jan 2027, 19:00`). All-numeric days other than ISO are refused:
 * `03/04/2027` means a different day in different countries.
 * A time without a day, or a day without a time in datetime mode, uses
 * `fallbackTime` (or refuses when there isn't one).
 */
export function parsePickerText(text: string, mode: PickerMode, fallbackTime = ""): string | null {
  const raw = text.trim();
  if (!raw) return null;
  let day: string | null = null;
  let rest = "";
  const iso = /^(\d{4}-\d{2}-\d{2})(?:[T\s]+(.*))?$/.exec(raw);
  if (iso) {
    if (!splitDay(iso[1])) return null;
    day = iso[1];
    rest = iso[2] ?? "";
  } else {
    const words = raw.replace(/,/g, " ").split(/\s+/).filter(Boolean);
    while (words.length && WEEKDAY_WORD.test(words[0])) words.shift();
    let month = -1;
    let date = 0;
    let year = 0;
    let used = 0;
    for (let i = 0; i < Math.min(words.length, 3); i++) {
      const w = words[i];
      if (MONTH_WORD.test(w) && month < 0) month = MONTHS.findIndex((m) => w.toLowerCase().startsWith(m.toLowerCase()));
      else if (/^\d{4}$/.test(w) && !year) year = Number(w);
      else if (/^\d{1,2}(st|nd|rd|th)?$/i.test(w) && !date) date = parseInt(w, 10);
      else break;
      used = i + 1;
    }
    if (month < 0 || !date || !year) return null;
    day = dayText(year, month, date);
    if (!splitDay(day)) return null;
    rest = words.slice(used).join(" ").replace(/^at\s+/i, "");
  }
  if (mode === "date") return rest ? null : day;
  const time = rest ? parseTime(rest) : fallbackTime || null;
  return time ? `${day}T${time}` : null;
}

/**
 * Starts moved to `nextStart`: when Ends would no longer come after it,
 * move Ends by the same amount, so the event keeps its length (#347).
 * Returns `ends` unchanged when it is still after the new start.
 */
export function keepEndAfterStart(prevStart: string, nextStart: string, ends: string, allDay: boolean): string {
  const before = allDay ? ends < nextStart : ends <= nextStart;
  if (!ends || !nextStart || !before) return ends;
  const mode: PickerMode = allDay ? "date" : "datetime";
  const length = prevStart && ends > prevStart ? toMinutes(ends, mode) - toMinutes(prevStart, mode) : allDay ? 0 : 60;
  return fromMinutes(toMinutes(nextStart, mode) + length, mode);
}

function toMinutes(value: string, mode: PickerMode): number {
  const d = splitDay(value)!;
  const [h, m] = mode === "date" ? [0, 0] : (timeOf(value) || "00:00").split(":").map(Number);
  return Date.UTC(d.year, d.month, d.date, h, m) / 60_000;
}

function fromMinutes(minutes: number, mode: PickerMode): string {
  const t = new Date(minutes * 60_000);
  const day = dayText(t.getUTCFullYear(), t.getUTCMonth(), t.getUTCDate());
  return mode === "date" ? day : `${day}T${pad(t.getUTCHours())}:${pad(t.getUTCMinutes())}`;
}
