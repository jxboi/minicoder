// `pnpm dev:ui:sim` stand-ins for the data and retrieval nodes: Parse
// document, Index and Retrieve. Files can't be read in a browser, so paths
// give sample content; Index keeps collections in memory for the session
// and Retrieve ranks them by shared words instead of embeddings.
import type { JsonValue } from "./types";

type Ports = Record<string, JsonValue>;

const asText = (v: JsonValue) => (typeof v === "string" ? v : v == null ? "" : JSON.stringify(v, null, 2));

/** A small CSV reader: quoted fields, doubled quotes, numbers as numbers. */
function parseCsv(text: string, header: boolean, delimiter: string): JsonValue {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') {
        field += '"';
        i++;
      } else if (c === '"') quoted = false;
      else field += c;
    } else if (c === '"') quoted = true;
    else if (c === delimiter) {
      row.push(field);
      field = "";
    } else if (c === "\n" || c === "\r") {
      if (c === "\r" && text[i + 1] === "\n") i++;
      row.push(field);
      rows.push(row);
      row = [];
      field = "";
    } else field += c;
  }
  if (field || row.length) rows.push([...row, field]);
  const cell = (s: string): JsonValue => (/^-?(0|[1-9]\d*)(\.\d+)?$/.test(s.trim()) ? Number(s) : s);
  const body = rows.filter((r) => r.some((c) => c.trim()));
  if (!header) return body.map((r) => r.map(cell));
  const [head = [], ...rest] = body;
  const names = head.map((h, i) => h.trim() || `column${i + 1}`);
  return rest.map((r) => Object.fromEntries(names.map((n, i) => [n, cell(r[i] ?? "")])));
}

const htmlText = (html: string) =>
  new DOMParser().parseFromString(html.replace(/<(script|style)[\s\S]*?<\/\1>/gi, ""), "text/html").body.textContent?.trim() ?? "";

const SAMPLE_CSV =
  "name,team,score,joined\nAda,platform,92,2021-03-04\nGrace,product,88,2019-11-20\nLinus,platform,75,2022-06-01\nMargaret,research,97,2018-01-15\nKen,platform,81,2020-09-09\nBarbara,product,90,2023-02-27\nAlan,research,69,2024-05-13\n";

export function parseDocument(config: Record<string, JsonValue>, input: JsonValue, path: string): Ports {
  const format = String(config.format ?? "auto");
  const header = config.header !== false;
  const delimiter = String(config.delimiter || ",").replace(/^\\t$|^tab$/, "\t");
  if (path) {
    const ext = /\.(\w+)$/.exec(path)?.[1]?.toLowerCase();
    if (!ext || path.endsWith("/")) {
      const folder = path.replace(/\/+$/, "");
      return {
        out: [
          { source: `${folder}/garden.md`, text: "Tomatoes need full sun and deep watering twice a week." },
          { source: `${folder}/bikes.md`, text: "Pump road bike tyres to 80 psi before long rides." },
        ],
      };
    }
    if (format === "csv" || (format === "auto" && (ext === "csv" || ext === "tsv"))) return { out: parseCsv(SAMPLE_CSV, header, ",") };
    return { out: `(Simulated text of ${path}: the browser preview can't read files. Run the desktop app for real output.)` };
  }
  if (input == null) throw new Error("nothing to parse: wire text into the node, or set Path");
  const text = typeof input === "object" && !Array.isArray(input) && typeof input.text === "string" ? input.text : asText(input);
  if (format === "csv") return { out: parseCsv(text, header, delimiter) };
  if (format === "html" || (format === "auto" && /^\s*<(!doctype html|html|body)/i.test(text))) return { out: htmlText(text) };
  if (format === "pdf" || format === "docx") return { out: `(Simulated ${format.toUpperCase()} text: the browser preview can't decode documents.)` };
  return { out: text };
}

interface Chunk {
  source: string;
  seq: number;
  text: string;
}
const collections = new Map<string, Map<string, Chunk[]>>();

const COMMON = new Set("a an and are as at be by do for from how i in is it my of on or the to was we what when where which who with you".split(" "));
const words = (t: string) => t.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((w) => w && !COMMON.has(w));

function score(query: string[], text: string): number {
  const counts = new Map<string, number>();
  for (const w of words(text)) counts.set(w, (counts.get(w) ?? 0) + 1);
  const q = new Map<string, number>();
  for (const w of query) q.set(w, (q.get(w) ?? 0) + 1);
  let dot = 0;
  for (const [w, n] of q) dot += n * (counts.get(w) ?? 0);
  const norm = (m: Map<string, number>) => Math.sqrt([...m.values()].reduce((s, n) => s + n * n, 0));
  const d = norm(q) * norm(counts);
  return d ? Math.round((dot / d) * 10000) / 10000 : 0;
}

function chunks(text: string, size: number): string[] {
  const out: string[] = [];
  let cur = "";
  for (const para of text.split(/\n\s*\n/).map((p) => p.trim()).filter(Boolean)) {
    if (cur && cur.length + 2 + para.length > size) {
      out.push(cur);
      cur = "";
    }
    cur = cur ? `${cur}\n\n${para}` : para;
  }
  if (cur) out.push(cur);
  return out;
}

export function indexDocuments(config: Record<string, JsonValue>, input: JsonValue, source: string): Ports {
  const name = String(config.collection ?? "").trim();
  if (!name) throw new Error("name the collection");
  const store = collections.get(name) ?? new Map<string, Chunk[]>();
  collections.set(name, store);
  const items = Array.isArray(input) ? input : input == null ? [] : [input];
  const docs = items.map((item, i) => {
    if (typeof item === "string") return { source: source || (items.length > 1 ? `input-${i + 1}` : "input"), text: item };
    if (item && typeof item === "object" && !Array.isArray(item) && typeof item.text === "string")
      return { source: String(item.source ?? item.path ?? (source || "input")), text: item.text };
    if (config.mode === "remove" && item && typeof item === "object") return { source, text: "" };
    throw new Error("the input should be text, { text, source }, or a list of them");
  });
  if (config.mode === "remove") {
    const sources = source ? [source] : docs.map((d) => d.source);
    let removed = 0;
    for (const s of sources) {
      removed += store.get(s)?.length ?? 0;
      store.delete(s);
    }
    return { out: { collection: name, removed } };
  }
  if (!docs.length) throw new Error("nothing to index: the input is empty");
  const size = Number(config.chunkSize ?? 800) || 800;
  let total = 0;
  for (const d of docs) {
    const pieces = chunks(d.text, size).map((text, seq) => ({ source: d.source, seq, text }));
    total += pieces.length;
    if (pieces.length) store.set(d.source, pieces);
    else store.delete(d.source);
  }
  return { out: { collection: name, sources: docs.map((d) => d.source), chunks: total, model: String(config.model || "text-embedding-3-small"), dims: 8 } };
}

export function retrieveChunks(config: Record<string, JsonValue>, query: string): Ports {
  const name = String(config.collection ?? "").trim();
  if (!name) throw new Error("name the collection");
  if (!query.trim()) throw new Error("the query is empty");
  const q = words(query);
  const k = Math.min(50, Math.max(1, Number(config.topK ?? 4) || 4));
  const min = Number(config.minScore ?? 0) || 0;
  const hits = [...(collections.get(name)?.values() ?? [])]
    .flat()
    .map((c) => ({ ...c, score: score(q, c.text) }))
    .filter((h) => h.score >= min)
    .sort((a, b) => b.score - a.score || a.source.localeCompare(b.source) || a.seq - b.seq)
    .slice(0, k);
  return { out: hits, context: hits.map((h) => `[${h.source}]\n${h.text}`).join("\n\n---\n\n") };
}
