import { useMemo, useState } from "react";
import { ArrowDown, ArrowUp, Download, Search } from "lucide-react";
import { CopyButton } from "../inspector/RunPanel";
import type { JsonValue } from "../lib/types";

type Row = Record<string, JsonValue>;

/** Rows and columns from a Display value: a list of objects (columns are
 * their keys, in first-seen order) or a list of lists (columns 1…n).
 * Anything else isn't a table. */
export function toTable(value: JsonValue): { columns: string[]; rows: Row[] } | null {
  if (!Array.isArray(value)) return null;
  const columns: string[] = [];
  const seen = new Set<string>();
  const add = (c: string) => {
    if (!seen.has(c)) {
      seen.add(c);
      columns.push(c);
    }
  };
  const rows: Row[] = [];
  for (const item of value) {
    if (Array.isArray(item)) {
      const row: Row = {};
      item.forEach((cell, i) => {
        add(String(i + 1));
        row[String(i + 1)] = cell;
      });
      rows.push(row);
    } else if (item && typeof item === "object") {
      Object.keys(item).forEach(add);
      rows.push(item);
    } else {
      add("value");
      rows.push({ value: item });
    }
  }
  return { columns, rows };
}

const cellText = (v: JsonValue | undefined): string =>
  v === undefined || v === null ? "" : typeof v === "object" ? JSON.stringify(v) : String(v);

/** Numbers sort as numbers, everything else as text; blanks go last. */
function compare(a: JsonValue | undefined, b: JsonValue | undefined): number {
  const blankA = a === undefined || a === null || a === "";
  const blankB = b === undefined || b === null || b === "";
  if (blankA || blankB) return Number(blankA) - Number(blankB);
  if (typeof a === "number" && typeof b === "number") return a - b;
  return cellText(a).localeCompare(cellText(b), undefined, { numeric: true, sensitivity: "base" });
}

/** RFC 4180 CSV: fields with commas, quotes or line breaks are quoted. */
export function toCsv(columns: string[], rows: Row[]): string {
  const field = (s: string) => (/[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s);
  return [columns, ...rows.map((r) => columns.map((c) => cellText(r[c])))].map((line) => line.map(field).join(",")).join("\r\n") + "\r\n";
}

function download(name: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/csv;charset=utf-8" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** A Display value as a table: click a header to sort, type to filter,
 * copy or export what's shown as CSV. */
export function DataTable({ value, title }: { value: JsonValue; title: string }) {
  const table = useMemo(() => toTable(value), [value]);
  const [sort, setSort] = useState<{ column: string; desc: boolean } | null>(null);
  const [filter, setFilter] = useState("");

  const shown = useMemo(() => {
    if (!table) return [];
    const needle = filter.trim().toLowerCase();
    let rows = needle
      ? table.rows.filter((r) => table.columns.some((c) => cellText(r[c]).toLowerCase().includes(needle)))
      : table.rows;
    if (sort) {
      rows = [...rows].sort((a, b) => compare(a[sort.column], b[sort.column]) * (sort.desc ? -1 : 1));
      // Blanks stay last whichever way it sorts.
      if (sort.desc) rows.sort((a, b) => Number(cellText(a[sort.column]) === "") - Number(cellText(b[sort.column]) === ""));
    }
    return rows;
  }, [table, filter, sort]);

  if (!table) return <p className="text-subtle">This value isn't a list, so it can't show as a table.</p>;
  const csv = () => toCsv(table.columns, shown);
  const cycle = (column: string) =>
    setSort((s) => (s?.column !== column ? { column, desc: false } : !s.desc ? { column, desc: true } : null));

  return (
    <div className="flex flex-col gap-2" onClick={(e) => e.stopPropagation()}>
      <div className="flex items-center gap-2">
        <label className="table-filter">
          <Search size={12} className="text-subtle" />
          <input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Filter rows" aria-label="Filter rows" />
        </label>
        <span className="tabular-nums text-subtle">
          {shown.length === table.rows.length ? `${table.rows.length} rows` : `${shown.length} of ${table.rows.length} rows`}
        </span>
        <span className="flex-1" />
        <CopyButton text={csv()} title="Copy as CSV" />
        <button
          title="Export CSV"
          onClick={() => download(`${title.replace(/[^\w-]+/g, "_").replace(/^_|_$/g, "") || "table"}.csv`, csv())}
          className="grid size-5 shrink-0 place-items-center rounded text-subtle transition-colors hover:bg-hover hover:text-text"
        >
          <Download size={12} />
        </button>
      </div>
      <div className="data-table-wrap">
        <table className="data-table">
          <thead>
            <tr>
              {table.columns.map((c) => (
                <th key={c} aria-sort={sort?.column === c ? (sort.desc ? "descending" : "ascending") : "none"}>
                  <button onClick={() => cycle(c)}>
                    <span className="truncate">{c}</span>
                    {sort?.column === c && (sort.desc ? <ArrowDown size={11} /> : <ArrowUp size={11} />)}
                  </button>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {shown.map((r, i) => (
              <tr key={i}>
                {table.columns.map((c) => (
                  <td key={c} data-num={typeof r[c] === "number" || undefined}>
                    {cellText(r[c])}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
        {shown.length === 0 && <p className="p-3 text-subtle">No rows match.</p>}
      </div>
    </div>
  );
}
