// Records as CSV, the way `flow-app` writes them (`mini_apps::records_csv`),
// for the browser simulator's **Export CSV**. Quoted where a spreadsheet
// app needs it, so commas, quotes and line breaks inside an answer survive.
import { formFields } from "./form-fields";
import type { JsonValue, MiniAppRecord, RecordColumn } from "./types";

/** One cell: quoted when it holds a comma, a quote or a line break (quotes
 * doubled). A cell a spreadsheet would run as a formula (`=…`, `@…`, or
 * `+`/`-` not starting a number) gets a leading `'`. */
export function csvCell(text: string): string {
  const first = text.charAt(0);
  const formula =
    first === "=" || first === "@" || first === "\t" || first === "\r" ||
    ((first === "+" || first === "-") && !/^[\d.(]/.test(text.slice(1).trimStart()));
  const t = formula ? `'${text}` : text;
  return /[",\n\r]/.test(t) ? `"${t.replace(/"/g, '""')}"` : t;
}

/** An answer as a cell: choices joined with `, `, ticks as Yes or No. */
export function cellText(v: JsonValue | undefined): string {
  if (v == null) return "";
  if (typeof v === "string") return v;
  if (typeof v === "boolean") return v ? "Yes" : "No";
  if (Array.isArray(v)) return v.map(cellText).join(", ");
  return typeof v === "object" ? JSON.stringify(v) : String(v);
}

const row = (cells: string[]) => `${cells.map(csvCell).join(",")}\r\n`;

/** `2026-12-07 09:05:00`, in UTC. */
export function utcStamp(ms: number): string {
  return new Date(ms).toISOString().slice(0, 19).replace("T", " ");
}

/** `confirmed`, `full (no seats)`, `full (closed)` or `waitlisted`; empty with no event. */
export function statusText(r: Pick<MiniAppRecord, "status" | "reason">): string {
  if (!r.status) return "";
  if (r.status === "confirmed") return "confirmed";
  if (r.status === "waitlisted") return "waitlisted";
  return r.reason ? `full (${r.reason === "no_seats" ? "no seats" : "closed"})` : "full";
}

/** Active fields use the current label; retired fields use their latest recorded label. */
export function recordColumns(fields: JsonValue, history: JsonValue[]): RecordColumn[] {
  const columns = new Map<string, RecordColumn>();
  for (const { name, label } of formFields(fields)) columns.set(name, { name, label });
  for (const revision of history) {
    for (const { name, label } of formFields(revision)) {
      if (!columns.has(name)) columns.set(name, { name, label: `${label} (retired)` });
    }
  }
  return [...columns.values()];
}

/** Records as CSV: Confirmation, one column per field (by label), Status
 * when any record names an event, Source and Received (UTC). Fields a
 * record's revision didn't have are empty. */
export function recordsCsv(fields: JsonValue, records: MiniAppRecord[], history: JsonValue[] = []): string {
  const list = recordColumns(fields, history);
  const status = records.some((r) => r.status);
  let out = row(["Confirmation", ...list.map((f) => f.label), ...(status ? ["Status"] : []), "Source", "Received (UTC)"]);
  for (const r of records) {
    const values = (r.values ?? {}) as Record<string, JsonValue>;
    out += row([r.confirmation, ...list.map((f) => cellText(values[f.name])), ...(status ? [statusText(r)] : []), r.source, utcStamp(r.createdAt)]);
  }
  return out;
}
