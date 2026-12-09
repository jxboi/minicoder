import { memo, useCallback, useEffect, useMemo, useState } from "react";
import { Columns2, FlaskConical, History as HistoryIcon, Play, Search, Trash2, X } from "lucide-react";
import clsx from "clsx";
import { formatDuration } from "../canvas/FlowNode";
import { modalOpen } from "../lib/modal";
import { notionOutcomeTone } from "../lib/notion-outcome";
import { formatTokens } from "../lib/pricing";
import type { JsonValue, RunSummary } from "../lib/types";
import { replay, usePreview } from "../store/preview";
import { triggerKindLabel } from "../store/triggers";
import { useWorkflows } from "../store/workflows";

export type HistoryStatusFilter = "all" | "failed" | "waiting";

export interface NumberedRun {
  run: RunSummary;
  number: number;
}

/** Filters runs by status and visible details while preserving original run numbers (#241). */
export function filterHistoryRuns(
  runs: RunSummary[],
  statusFilter: HistoryStatusFilter,
  query: string,
): NumberedRun[] {
  const q = query.trim().toLowerCase();
  const numbered = runs.map((run, index) => ({ run, number: runs.length - index }));
  return numbered.filter(({ run, number }) => {
    if (statusFilter === "failed" && run.status !== "failed") return false;
    if (statusFilter === "waiting" && run.status !== "waiting") return false;
    if (!q) return true;
    const summaryText = run.trigger ? run.trigger.detail : inputPreview(run.input);
    const triggerLabel = run.trigger ? triggerKindLabel(run.trigger.kind) : "";
    const numberTag = `#${number}`;
    const exactNumberQuery = /^#\d+$/.test(q);
    const numberMatch = exactNumberQuery
      ? numberTag === q
      : numberTag.includes(q) || String(number) === q;
    return (
      numberMatch ||
      summaryText.toLowerCase().includes(q) ||
      triggerLabel.toLowerCase().includes(q) ||
      (run.error?.toLowerCase().includes(q) ?? false) ||
      (run.outcome?.toLowerCase().includes(q) ?? false)
    );
  });
}

/** "just now", "4m ago", "3h ago", else a date. Re-renders each minute. */
export function useRelativeTime(at: number): string {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 30_000);
    return () => clearInterval(t);
  }, []);
  return relativeTime(at);
}

export function relativeTime(at: number): string {
  const s = Math.max(0, (Date.now() - at) / 1000);
  if (s < 45) return "just now";
  if (s < 3600) return `${Math.round(s / 60)}m ago`;
  if (s < 86_400) return `${Math.round(s / 3600)}h ago`;
  return new Date(at).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/** A one-line look at a run's input. */
export function inputPreview(input: JsonValue): string {
  if (input == null) return "Test values";
  if (typeof input !== "object" || Array.isArray(input)) return JSON.stringify(input);
  const parts = Object.entries(input).map(([k, v]) => `${k}: ${typeof v === "string" ? v : JSON.stringify(v)}`);
  return parts.join(" · ") || "No input";
}

/** Past runs, newest first. Click to open one; tick two to compare. */
export function History() {
  const workflowId = useWorkflows((s) => s.currentId);
  const runs = usePreview((s) => s.runs);
  const loaded = usePreview((s) => s.loaded);
  const error = usePreview((s) => s.historyError);
  const picked = usePreview((s) => s.picked);
  const [statusFilter, setStatusFilter] = useState<HistoryStatusFilter>("all");
  const [search, setSearch] = useState("");
  const [confirming, setConfirming] = useState<string | null>(null);
  const cancelConfirm = useCallback(() => setConfirming(null), []);

  useEffect(() => {
    setStatusFilter("all");
    setSearch("");
    setConfirming(null);
  }, [workflowId]);

  useEffect(() => {
    if (confirming && !runs.some((r) => r.id === confirming)) setConfirming(null);
  }, [runs, confirming]);

  useEffect(() => {
    if (!confirming) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || modalOpen()) return;
      e.preventDefault();
      e.stopPropagation();
      setConfirming(null);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [confirming]);

  const filtered = useMemo(() => filterHistoryRuns(runs, statusFilter, search), [runs, statusFilter, search]);
  const failedCount = useMemo(() => runs.filter((r) => r.status === "failed").length, [runs]);
  const waitingCount = useMemo(() => runs.filter((r) => r.status === "waiting").length, [runs]);
  const isFiltered = statusFilter !== "all" || search.trim() !== "";
  const clearFilters = () => {
    setStatusFilter("all");
    setSearch("");
  };

  return (
    <section className="flex min-h-0 flex-1 flex-col border-t border-line">
      <div className="flex h-10 shrink-0 items-center gap-2 px-4">
        <h3 className="section-title !mb-0 flex-1">
          History{" "}
          <span className="ml-1 tabular-nums text-subtle">
            {isFiltered && runs.length > 0 ? `${filtered.length}/${runs.length}` : runs.length || ""}
          </span>
        </h3>
        {picked.length > 0 && (
          <>
            <button
              onClick={() => void usePreview.getState().compare()}
              disabled={picked.length < 2}
              className="history-action"
              data-primary={picked.length === 2 || undefined}
              title={picked.length < 2 ? "Tick one more run" : "Compare the two runs side by side"}
            >
              <Columns2 size={12} /> Compare {picked.length}/2
            </button>
            <button
              onClick={() => usePreview.setState({ picked: [] })}
              className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text"
              title="Clear the selection"
            >
              <X size={12} />
            </button>
          </>
        )}
      </div>
      {runs.length > 0 && (
        <div className="flex shrink-0 flex-col gap-1.5 px-3 pb-2" data-history-filters>
          <div className="flex items-center gap-1" role="group" aria-label="Filter runs by status">
            {(
              [
                ["all", "All", runs.length],
                ["failed", "Failed", failedCount],
                ["waiting", "Waiting", waitingCount],
              ] as const
            ).map(([key, label, count]) => (
              <button
                key={key}
                type="button"
                aria-pressed={statusFilter === key}
                className={clsx("chip h-6 px-2 text-[11px]", statusFilter === key && "is-on")}
                style={
                  statusFilter === key
                    ? { borderColor: "var(--accent)", color: "var(--text)", background: "color-mix(in srgb, var(--accent) 10%, transparent)" }
                    : undefined
                }
                onClick={() => setStatusFilter(key)}
                data-history-filter={key}
              >
                {label}
                {key !== "all" && count > 0 && <span className="ml-1 tabular-nums text-subtle">{count}</span>}
              </button>
            ))}
          </div>
          <label className="mini-app-search h-7 !w-full">
            <Search size={12} className="shrink-0 text-subtle" />
            <input
              aria-label="Search history"
              placeholder="Search runs (#, input, trigger)"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              data-history-search
            />
            {search && (
              <button
                type="button"
                aria-label="Clear history search"
                onClick={() => setSearch("")}
                className="grid size-5 shrink-0 place-items-center rounded text-subtle hover:text-text"
              >
                <X size={11} />
              </button>
            )}
          </label>
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        {error && (
          <div className="flex flex-col items-center gap-2 px-4 py-4 text-center text-[12px] text-muted">
            <span role="alert">Couldn't load run history: {error}</span>
            <button className="btn" onClick={() => void usePreview.getState().refresh()}>Retry</button>
          </div>
        )}
        {!error && !loaded && <p role="status" className="px-4 py-4 text-center text-[12px] text-muted">Loading history…</p>}
        {!error && loaded && runs.length === 0 && (
          <div className="flex flex-col items-center gap-1.5 px-4 py-8 text-center text-[12px] text-muted">
            <HistoryIcon size={16} className="text-subtle" />
            Runs show up here with their inputs, outputs and traces.
          </div>
        )}
        {!error && loaded && runs.length > 0 && filtered.length === 0 && (
          <div className="flex flex-col items-center gap-2 px-4 py-6 text-center text-[12px] text-muted">
            <span>No runs match these filters.</span>
            <button type="button" className="btn h-7 text-[11.5px]" onClick={clearFilters}>
              Clear filters
            </button>
          </div>
        )}
        {filtered.map(({ run, number }) => (
          <HistoryRow
            key={run.id}
            run={run}
            number={number}
            confirming={confirming === run.id}
            onStartConfirm={setConfirming}
            onCancelConfirm={cancelConfirm}
          />
        ))}
      </div>
    </section>
  );
}

const HistoryRow = memo(function HistoryRow({
  run,
  number,
  confirming,
  onStartConfirm,
  onCancelConfirm,
}: {
  run: RunSummary;
  number: number;
  confirming: boolean;
  onStartConfirm: (id: string) => void;
  onCancelConfirm: () => void;
}) {
  const opened = usePreview((s) => s.opened?.record.id === run.id);
  const picked = usePreview((s) => s.picked.includes(run.id));
  const when = useRelativeTime(run.startedAt);
  return (
    <HistoryRowView
      run={run}
      number={number}
      when={when}
      opened={opened}
      picked={picked}
      confirming={confirming}
      onOpen={() => {
        onCancelConfirm();
        void usePreview.getState().open(run.id);
      }}
      onTogglePick={() => usePreview.getState().togglePick(run.id)}
      onReplay={() => void replay(run.id)}
      onStartConfirm={() => onStartConfirm(run.id)}
      onCancelConfirm={onCancelConfirm}
      onDelete={() => {
        onCancelConfirm();
        void usePreview.getState().remove(run.id);
      }}
    />
  );
});

export function HistoryRowView({
  run,
  number,
  when,
  opened,
  picked,
  confirming,
  onOpen,
  onTogglePick,
  onReplay,
  onStartConfirm,
  onCancelConfirm,
  onDelete,
}: {
  run: RunSummary;
  number: number;
  when: string;
  opened: boolean;
  picked: boolean;
  confirming: boolean;
  onOpen: () => void;
  onTogglePick: () => void;
  onReplay: () => void;
  onStartConfirm: () => void;
  onCancelConfirm: () => void;
  onDelete: () => void;
}) {
  const mark = run.status === "succeeded" ? "done" : run.status;
  return (
    <div
      className={clsx("history-row", opened && "is-open", picked && "is-picked")}
      data-confirming={confirming || undefined}
      onClick={(e) => {
        if (e.metaKey || e.shiftKey) onTogglePick();
        else onOpen();
      }}
      title={run.error ?? undefined}
    >
      <button
        className="history-check"
        role="checkbox"
        aria-checked={picked}
        title="Pick for comparison"
        onClick={(e) => {
          e.stopPropagation();
          onTogglePick();
        }}
      >
        <span className="run-mark" data-status={mark} />
      </button>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            className="rounded px-0.5 font-medium tabular-nums hover:underline focus-visible:outline focus-visible:outline-accent"
            aria-label={`Open run #${number}`}
            aria-expanded={opened}
            onClick={(event) => {
              event.stopPropagation();
              if (event.metaKey || event.shiftKey) onTogglePick();
              else onOpen();
            }}
          >
            #{number}
          </button>
          {run.fromNode && <span className="history-tag">re-run</span>}
          {run.trigger && (
            <span className="history-tag" data-trigger title={run.trigger.detail}>
              {triggerKindLabel(run.trigger.kind)}
            </span>
          )}
          <span className="ml-auto shrink-0 text-[11px] tabular-nums text-subtle">{when}</span>
        </div>
        <div className="truncate text-[11.5px] text-muted">{run.trigger ? run.trigger.detail : inputPreview(run.input)}</div>
        <div className="flex gap-2 text-[11px] tabular-nums text-subtle">
          <span>{formatDuration(run.durationMs)}</span>
          {run.tokens > 0 && <span>{formatTokens(run.tokens)} tok</span>}
          {run.status !== "succeeded" && <span data-status={run.status} className="history-status">{run.status}</span>}
        </div>
        {run.outcome && (
          <div
            className="truncate text-[11px] font-medium"
            data-notion-outcome={notionOutcomeTone(run.outcome)}
            title={run.outcome}
          >
            {run.outcome}
          </div>
        )}
      </div>
      <div className="history-tools">
        {confirming ? (
          <>
            <button
              type="button"
              className="history-confirm-delete"
              title={`Confirm deleting run #${number}`}
              aria-label={`Confirm delete run #${number}`}
              onClick={(e) => {
                e.stopPropagation();
                onDelete();
              }}
            >
              Delete #{number}
            </button>
            <button
              type="button"
              className="history-confirm-keep"
              title={`Keep run #${number}`}
              onClick={(e) => {
                e.stopPropagation();
                onCancelConfirm();
              }}
            >
              Keep
            </button>
          </>
        ) : (
          <>
            {run.status === "succeeded" && !run.fromNode && (
              <button
                title="Review run for a saved test"
                onClick={(e) => {
                  e.stopPropagation();
                  onOpen();
                }}
              >
                <FlaskConical size={11} />
              </button>
            )}
            <button
              title="Replay with the same input"
              onClick={(e) => {
                e.stopPropagation();
                onReplay();
              }}
            >
              <Play size={11} />
            </button>
            <button
              title="Delete this run"
              aria-label={`Delete run #${number}`}
              onClick={(e) => {
                e.stopPropagation();
                onStartConfirm();
              }}
            >
              <Trash2 size={11} />
            </button>
          </>
        )}
      </div>
    </div>
  );
}
