// A mini app's Overview (docs/MINI-APPS-PLAN.md, Phase 1c), UI side: its
// **Export CSV** and the browser simulator's count. The real numbers come
// from SQL in `flow-store` (`record_summary`); `summarize` here follows the
// same rules over the simulator's records, so `pnpm dev:ui:sim` shows the
// same Overview the app does.
import { csvCell } from "./csv";
import { formFields } from "./form-fields";
import type {
  AnswerCount,
  Breakdown,
  ChartUnit,
  Counted,
  Event,
  EventSeats,
  GroupRow,
  JsonValue,
  MiniApp,
  MiniAppOverview,
  MiniAppRecord,
  SummaryBucket,
  SummaryQuery,
} from "./types";

/** **Group by**'s value for the event a record is for. */
export const GROUP_EVENT = "@event";
const COUNTED = ["select", "multiple", "checkbox", "date"];
const DAY = 86_400_000;

/** Local midnight `n` days after the day holding `ms`. */
function midnight(ms: number, n = 0): number {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + n).getTime();
}

/** The chart's bars for `[from, to)` in this computer's time zone: local
 * days (weeks from Monday past 90 days), the last 30 days by default. As
 * `overview::chart_buckets` in `flow-app`. */
export function chartBuckets(from: number | null, to: number | null, now = Date.now()): { unit: ChartUnit; buckets: number[] } {
  const last = midnight(to == null ? now : to - 1);
  let first = Math.min(from == null ? midnight(last, -29) : midnight(from), last);
  const days = Math.round((last - first) / DAY) + 1;
  let step = 1;
  let unit: ChartUnit = "day";
  if (days > 90) {
    unit = "week";
    step = 7;
    first = midnight(first, -((new Date(first).getDay() + 6) % 7));
  }
  const buckets: number[] = [];
  for (let d = first; d <= last; d = midnight(d, step)) buckets.push(d);
  buckets.push(midnight(buckets[buckets.length - 1], step));
  return { unit, buckets: buckets.slice(-401) };
}

/** A record's answer as Overview counts it: `""` for none. */
function answers(r: MiniAppRecord, key: string, type: string): string[] {
  if (key === GROUP_EVENT) return [r.eventId ?? ""];
  const v = ((r.values ?? {}) as Record<string, JsonValue>)[key];
  if (type === "multiple") return Array.isArray(v) && v.length ? v.map(String) : [""];
  if (type === "checkbox") return [v === true ? "Yes" : v === false ? "No" : ""];
  return [v == null ? "" : String(v)];
}

/** Highest first, "No answer" last. */
function ranked<T extends { value: string }>(rows: T[], count: (r: T) => number): T[] {
  return rows.sort((a, b) => Number(a.value === "") - Number(b.value === "") || count(b) - count(a) || (a.value < b.value ? -1 : 1));
}

/** The Overview of `app` over the simulator's records, as `MiniApps::summary`. */
export function summarize(app: MiniApp, all: MiniAppRecord[], events: Event[], q: SummaryQuery, now = Date.now()): MiniAppOverview {
  const fields = formFields(app.fields);
  const link = app.settings.event;
  const linked = link.mode === "one" ? (link.eventId ? [link.eventId] : []) : link.mode === "guest_picks" ? link.eventIds : [];
  const options: { key: string; label: string; type: string }[] = [];
  if (linked.length) options.push({ key: GROUP_EVENT, label: "Event", type: "event" });
  for (const f of fields) if (COUNTED.includes(f.type)) options.push({ key: f.name, label: f.label, type: f.type });
  const group =
    q.groupBy === "" ? null : q.groupBy != null ? (options.find((o) => o.key === q.groupBy) ?? null) : (options.find((o) => ["event", "select", "date"].includes(o.type)) ?? null);
  const groupValue = group ? q.groupValue : null;

  const number = (key: string | null | undefined): Counted | null => {
    const f = fields.find((x) => x.name === key && x.type === "number");
    return f ? { key: f.name, label: f.label } : null;
  };
  const countBy = app.settings.countBy
    ? number(app.settings.countBy)
    : (events.filter((e) => linked.includes(e.id)).map((e) => number(e.seatsBy)).find(Boolean) ?? null);
  const sumOf = (rs: MiniAppRecord[]) =>
    countBy ? rs.reduce((n, r) => n + (typeof (r.values as Record<string, JsonValue>)?.[countBy.key] === "number" ? ((r.values as Record<string, number>)[countBy.key] ?? 0) : 0), 0) : null;

  const inRange = all.filter((r) => r.appId === app.id && (q.from == null || r.createdAt >= q.from) && (q.to == null || r.createdAt < q.to));
  const records = group && groupValue != null ? inRange.filter((r) => answers(r, group.key, group.type).includes(groupValue)) : inRange;
  const today = midnight(now);
  const week = midnight(now, -6);

  const { unit, buckets } = chartBuckets(q.from, q.to, now);
  const series: SummaryBucket[] = buckets.slice(0, -1).map((start, i) => ({ start, end: buckets[i + 1], page: 0, practice: 0, workflow: 0, import: 0 }));
  for (const r of records) {
    const bar = series.find((b) => r.createdAt >= b.start && r.createdAt < b.end);
    if (bar) bar[r.source] += 1;
  }

  const eventName = (id: string) => events.find((e) => e.id === id)?.name ?? "Deleted event";
  const label = (key: string, value: string) => (value === "" ? "No answer" : key === GROUP_EVENT ? eventName(value) : value);
  const breakdowns: Breakdown[] = options.map((o) => {
    const counts = new Map<string, number>();
    for (const r of records) for (const v of answers(r, o.key, o.type)) counts.set(v, (counts.get(v) ?? 0) + 1);
    const values: AnswerCount[] = ranked(
      [...counts].map(([value, count]) => ({ value, label: label(o.key, value), count })),
      (v) => v.count,
    );
    return { key: o.key, label: o.label, type: o.type, multiple: o.type === "multiple", values };
  });

  const groups: GroupRow[] = [];
  if (group) {
    const by = new Map<string, MiniAppRecord[]>();
    for (const r of inRange) for (const v of answers(r, group.key, group.type)) by.set(v, [...(by.get(v) ?? []), r]);
    for (const [value, rs] of by)
      groups.push({
        value,
        label: label(group.key, value),
        records: rs.length,
        countSum: sumOf(rs),
        confirmed: rs.filter((r) => r.status === "confirmed").length,
        full: rs.filter((r) => r.status === "full").length,
      });
    ranked(groups, (g) => g.records);
  }

  const ids = [...linked];
  for (const r of records) if (r.eventId && !ids.includes(r.eventId)) ids.push(r.eventId);
  const picked = group?.key === GROUP_EVENT ? groupValue : null;
  const seats: EventSeats[] = ids
    .filter((id) => picked == null || picked === id)
    .flatMap((id) => {
      const event = events.find((e) => e.id === id);
      if (!event) return [];
      const rs = records.filter((r) => r.eventId === id);
      return [
        {
          event,
          records: rs.length,
          confirmed: rs.filter((r) => r.status === "confirmed").length,
          noSeats: rs.filter((r) => r.reason === "no_seats").length,
          closed: rs.filter((r) => r.reason === "closed").length,
          waitlisted: rs.filter((r) => r.status === "waitlisted").length,
          countSum: rs.length ? sumOf(rs) : null,
        },
      ];
    });

  const newest = [...records].sort((a, b) => b.createdAt - a.createdAt);
  return {
    totals: {
      records: records.length,
      today: records.filter((r) => r.createdAt >= today).length,
      week: records.filter((r) => r.createdAt >= week).length,
      latestAt: newest[0]?.createdAt ?? null,
      countSum: sumOf(records),
      confirmed: records.filter((r) => r.status === "confirmed").length,
      full: records.filter((r) => r.status === "full").length,
      waitlisted: records.filter((r) => r.status === "waitlisted").length,
    },
    countBy,
    series,
    unit,
    breakdowns,
    groupOptions: options.map(({ key, label }) => ({ key, label })),
    groupBy: group ? { key: group.key, label: group.label } : null,
    groupValue,
    groups,
    events: seats,
    latest: newest.slice(0, 10),
  };
}

/** `48 RSVPs, 112 guests`-style numbers: whole numbers without decimals. */
export function amount(n: number): string {
  return Number.isInteger(n) ? n.toLocaleString() : n.toLocaleString(undefined, { maximumFractionDigits: 2 });
}

/** Overview's **Export CSV**: the breakdown table (Field, Answer, Records),
 * one row per answer, with the totals, the filters it was counted with and
 * the per-group numbers on top. Lines end in CRLF. */
export function overviewCsv(o: MiniAppOverview, filters: string): string {
  const row = (cells: (string | number)[]) => `${cells.map((c) => csvCell(String(c))).join(",")}\r\n`;
  let out = row(["Field", "Answer", "Records"]);
  out += row(["All records", filters, o.totals.records]);
  if (o.countBy && o.totals.countSum != null) out += row([`${o.countBy.label} (sum)`, filters, o.totals.countSum]);
  for (const b of o.breakdowns) for (const v of b.values) out += row([b.label, v.label, v.count]);
  return out;
}
