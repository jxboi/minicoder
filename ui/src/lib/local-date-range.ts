const CALENDAR_DAY = /^(\d{4})-(\d{2})-(\d{2})$/;

/** An inclusive range of local calendar dates as [from, to) timestamps. */
export function localDateRange(from: string, to: string) {
  const start = (day: string) => new Date(`${day}T00:00:00`).getTime();
  let next: number | null = null;
  if (to) {
    // Calculate the next calendar date before interpreting its local midnight.
    const calendar = new Date(`${to}T00:00:00Z`);
    calendar.setUTCDate(calendar.getUTCDate() + 1);
    next = start(calendar.toISOString().slice(0, 10));
  }
  return { from: from ? start(from) : null, to: next };
}

/** True when both YYYY-MM-DD dates are set and From comes after To (#218). */
export function isInvalidDateRange(from: string, to: string): boolean {
  return Boolean(from && to && from > to);
}

/** Formats a YYYY-MM-DD calendar date with a spelled-out month name (#219). */
export function formatFilterDate(day: string, locale?: string): string {
  const match = CALENDAR_DAY.exec(day.trim());
  if (!match) return day;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const date = Number(match[3]);
  const local = new Date(year, month - 1, date);
  if (local.getFullYear() !== year || local.getMonth() !== month - 1 || local.getDate() !== date) return day;
  return new Intl.DateTimeFormat(locale, { day: "numeric", month: "short", year: "numeric" }).format(local);
}

/** Localized month-named summary for valid date filters (#219). */
export function formatDateFilterSummary(from: string, to: string, locale?: string): string | null {
  if (!from && !to) return null;
  if (isInvalidDateRange(from, to)) return null;
  if (from && to) {
    const start = formatFilterDate(from, locale);
    return from === to ? `Date: ${start}` : `From ${start} to ${formatFilterDate(to, locale)}`;
  }
  return from ? `From ${formatFilterDate(from, locale)}` : `Through ${formatFilterDate(to, locale)}`;
}

/** Actionable error message when From is later than To (#218). */
export function invalidDateRangeMessage(from: string, to: string, locale?: string): string | null {
  if (!isInvalidDateRange(from, to)) return null;
  const start = formatFilterDate(from, locale);
  const end = formatFilterDate(to, locale);
  return `Invalid date range: From (${start}) is after To (${end}). Move From to ${end} or earlier, or move To to ${start} or later.`;
}

export type DatePreset = "any" | "today" | "last7" | "custom";

/** A Date's local calendar day as YYYY-MM-DD. */
export function localDay(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** The From/To local calendar days of a quick date preset (#264). */
export function datePresetRange(preset: "today" | "last7", now: Date = new Date()): { from: string; to: string } {
  const to = localDay(now);
  if (preset === "today") return { from: to, to };
  const start = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 6);
  return { from: localDay(start), to };
}

/** Which quick preset, if any, a From/To pair matches today (#264). */
export function datePresetOf(from: string, to: string, now: Date = new Date()): DatePreset {
  if (!from && !to) return "any";
  for (const preset of ["today", "last7"] as const) {
    const range = datePresetRange(preset, now);
    if (range.from === from && range.to === to) return preset;
  }
  return "custom";
}
