import { useMemo, useState } from "react";
import { ChevronRight, X } from "lucide-react";
import clsx from "clsx";
import { formatDuration } from "../canvas/FlowNode";
import { Json } from "../inspector/RunPanel";
import { nodeIcon } from "../lib/icons";
import { estimateCost, formatCost, formatTokens } from "../lib/pricing";
import { totalTokens } from "../lib/trace";
import type { JsonValue, NodeDescriptor, NodeTrace, RunRecord } from "../lib/types";
import { useCatalog } from "../store/catalog";
import { usePreview } from "../store/preview";

const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

/** Whether two traces for the same node ended with different outcomes:
 * status, outputs, failure message, or skip reason (#174). */
export function nodeOutcomeDiffers(a?: NodeTrace, b?: NodeTrace): boolean {
  return (
    !same(a?.outputs, b?.outputs) ||
    a?.status !== b?.status ||
    !same(a?.error || null, b?.error || null) ||
    !same(a?.reason || null, b?.reason || null)
  );
}

function costOf(r: RunRecord): number | null {
  return Object.values(r.nodes).reduce<number | null>((sum, n) => {
    const c = estimateCost(n.usage);
    return c === null ? sum : (sum ?? 0) + c;
  }, null);
}

/** Two runs side by side: inputs, then every node's outcome, with what
 * changed highlighted. */
export function Compare({ runs }: { runs: [RunRecord, RunRecord] }) {
  const catalog = useCatalog((s) => s.byKind);
  return <CompareView runs={runs} catalog={catalog} onClose={() => usePreview.getState().closeCompare()} />;
}

export function CompareView({
  runs: [a, b],
  catalog,
  onClose,
}: {
  runs: [RunRecord, RunRecord];
  catalog: Record<string, NodeDescriptor | undefined>;
  onClose: () => void;
}) {
  const rows = useMemo(() => {
    // Nodes of the newer graph first (in its order), then any only the older had.
    const seen = new Set<string>();
    const nodes = [...b.workflow.nodes, ...a.workflow.nodes].filter((n) => !seen.has(n.id) && seen.add(n.id));
    return nodes
      .sort((x, y) => x.position.y - y.position.y || x.position.x - y.position.x)
      .map((n) => {
        const ta = a.nodes[n.id];
        const tb = b.nodes[n.id];
        return { node: n, a: ta, b: tb, changed: nodeOutcomeDiffers(ta, tb) };
      });
  }, [a, b]);
  const changes = rows.filter((r) => r.changed).length;
  const inputChanged = !same(a.input, b.input);
  // Changed steps lead; matching ones wait behind one disclosure (#328),
  // also when every step matches (#404). Inputs and run details stay shown.
  const [showUnchanged, setShowUnchanged] = useState(false);
  const unchanged = rows.length - changes;
  const folding = unchanged > 0;
  const renderRow = ({ node, a: ta, b: tb, changed }: (typeof rows)[number]) => {
    const d = catalog[node.kind];
    return (
      <CompareRow
        key={node.id}
        icon={d?.icon ?? "box"}
        category={d?.category}
        name={node.label || d?.label || node.kind}
        a={ta}
        b={tb}
        changed={changed}
      />
    );
  };

  return (
    <div className="flex h-full flex-col">
      <header className="flex h-11 shrink-0 items-center gap-3 border-b border-line bg-surface px-4">
        <span className="font-medium">Compare runs</span>
        <span className="text-[12px] text-muted">
          {changes === 0 ? "Same outcome everywhere" : changes === 1 ? "1 node differs" : `${changes} nodes differ`}
          {inputChanged ? " · inputs differ" : ""}
        </span>
        <button
          onClick={onClose}
          className="ml-auto flex h-7 items-center gap-1.5 rounded-md px-2 text-muted hover:bg-hover hover:text-text"
        >
          <X size={13} /> Close
        </button>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="compare-grid sticky top-0 z-10 border-b border-line bg-bg/95 backdrop-blur">
          <span />
          <RunHead run={a} label="Earlier" />
          <RunHead run={b} label="Later" />
        </div>
        <InputRows a={a.input} b={b.input} />
        {folding ? (
          <>
            {rows.filter((r) => r.changed).map(renderRow)}
            <button
              type="button"
              className="compare-unchanged-toggle"
              aria-expanded={showUnchanged}
              onClick={() => setShowUnchanged((v) => !v)}
              data-compare-unchanged
            >
              <ChevronRight size={12} className={clsx("transition-transform", showUnchanged && "rotate-90")} />
              {showUnchanged ? "Hide" : "Show"} {unchanged === rows.length && unchanged > 1 ? `all ${unchanged}` : unchanged} matching{" "}
              {unchanged === 1 ? "step" : "steps"}
            </button>
            {showUnchanged && rows.filter((r) => !r.changed).map(renderRow)}
          </>
        ) : (
          rows.map(renderRow)
        )}
      </div>
    </div>
  );
}

function RunHead({ run, label }: { run: RunRecord; label: string }) {
  const tokens = totalTokens(run.nodes);
  const cost = costOf(run);
  return (
    <div className="flex min-w-0 flex-col gap-0.5 py-2.5">
      <div className="flex items-center gap-2">
        <span className="run-mark" data-status={run.status === "succeeded" ? "done" : run.status} />
        <span className="font-medium">{label}</span>
        <span className="text-[11.5px] text-subtle">
          {new Date(run.startedAt).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit", second: "2-digit" })}
        </span>
      </div>
      <div className="flex gap-2 whitespace-nowrap text-[11.5px] tabular-nums text-muted">
        <span>{formatDuration(run.durationMs)}</span>
        {tokens > 0 && <span>{formatTokens(tokens)} tok</span>}
        {cost !== null && cost > 0 && <span>≈ {formatCost(cost)}</span>}
        {run.fromNode && <span className="history-tag">re-run</span>}
      </div>
    </div>
  );
}

function CompareRow({
  icon,
  category,
  name,
  a,
  b,
  changed,
}: {
  icon: string;
  category?: string;
  name: string;
  a?: NodeTrace;
  b?: NodeTrace;
  changed: boolean;
}) {
  const [open, setOpen] = useState(false);
  const Icon = nodeIcon(icon);
  return (
    <div className="border-b border-line" data-changed={changed || undefined}>
      <button className="compare-grid compare-row w-full text-left" onClick={() => setOpen(!open)}>
        <span className="compare-label" data-category={category}>
          <ChevronRight size={12} className={clsx("shrink-0 text-subtle transition-transform duration-150", open && "rotate-90")} />
          <span className="flow-node-icon grid size-5 shrink-0 place-items-center rounded">
            <Icon size={11} strokeWidth={2} />
          </span>
          <span className="truncate">{name}</span>
          {changed && <span className="compare-dot" title="Differs between the runs" />}
        </span>
        <Outcome trace={a} />
        <Outcome trace={b} other={a} />
      </button>
      {open && (
        <div className="compare-grid pb-3">
          <span />
          <ValueCell value={valueOf(a)} />
          <ValueCell value={valueOf(b)} />
        </div>
      )}
    </div>
  );
}

function valueOf(t: NodeTrace | undefined): JsonValue {
  if (!t) return null;
  if (t.error) return t.error;
  const out = t.outputs ?? {};
  if ("display" in out) return (out.display as { value?: JsonValue })?.value ?? null;
  const keys = Object.keys(out);
  return keys.length === 1 ? out[keys[0]] : out;
}

function Outcome({ trace, other }: { trace?: NodeTrace; other?: NodeTrace }) {
  if (!trace) return <span className="text-[12px] text-subtle">Not in this run</span>;
  const delta = other?.durationMs !== undefined && trace.durationMs !== undefined ? trace.durationMs - other.durationMs : null;
  const v = valueOf(trace);
  return (
    <span className="flex min-w-0 items-center gap-2 text-[12px]">
      <span className="run-mark" data-status={trace.status} />
      <span className="w-[52px] shrink-0 tabular-nums text-muted">
        {trace.status === "skipped" ? "skipped" : trace.durationMs !== undefined ? formatDuration(trace.durationMs) : ""}
      </span>
      {delta !== null && Math.abs(delta) >= 50 && trace.status === "done" && (
        <span className="compare-delta" data-faster={delta < 0 || undefined}>
          {delta < 0 ? "−" : "+"}
          {formatDuration(Math.abs(delta))}
        </span>
      )}
      <span className="min-w-0 truncate text-subtle">
        {trace.status === "done" ? (typeof v === "string" ? v : JSON.stringify(v)) : (trace.error ?? trace.reason ?? "")}
      </span>
      {trace.origin && <span className="history-tag">{trace.origin === "pinned" ? "pinned" : "last run"}</span>}
    </span>
  );
}

/** The two inputs field by field: differing fields marked and shown per run,
 * matching ones shown once. */
function InputRows({ a, b }: { a: JsonValue; b: JsonValue }) {
  const obj = (v: JsonValue) => (v && typeof v === "object" && !Array.isArray(v) ? v : { input: v });
  const oa = obj(a);
  const ob = obj(b);
  const keys = [...new Set([...Object.keys(oa), ...Object.keys(ob)])];
  const show = (v: JsonValue | undefined) => (v === undefined ? "—" : typeof v === "string" ? v : JSON.stringify(v));
  return (
    <div className="border-b border-line py-1.5">
      {keys.map((k) => {
        const differs = !same(oa[k], ob[k]);
        return (
          <div key={k} className="compare-grid compare-input" data-changed={differs || undefined}>
            <span className="compare-label">
              <span className="truncate font-normal text-muted">{k}</span>
              {differs && <span className="compare-dot" title="Differs between the runs" />}
            </span>
            {differs ? (
              <>
                <span className="truncate" title={show(oa[k])}>{show(oa[k])}</span>
                <span className="truncate" title={show(ob[k])}>{show(ob[k])}</span>
              </>
            ) : (
              // The same value in both runs is printed once, across both columns (#333).
              <span className="compare-shared truncate" title={show(oa[k])}>{show(oa[k])}</span>
            )}
          </div>
        );
      })}
    </div>
  );
}

function ValueCell({ value }: { value: JsonValue }) {
  return (
    <pre className="compare-value">{typeof value === "string" ? value : <Json value={value} />}</pre>
  );
}
