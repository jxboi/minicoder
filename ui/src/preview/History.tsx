import { memo, useCallback, useEffect, useState } from "react";
import { Columns2, FlaskConical, History as HistoryIcon, Play, Trash2, X } from "lucide-react";
import clsx from "clsx";
import { formatDuration } from "../canvas/FlowNode";
import { modalOpen } from "../lib/modal";
import { formatTokens } from "../lib/pricing";
import type { JsonValue, RunSummary } from "../lib/types";
import { replay, usePreview } from "../store/preview";
import { triggerKindLabel } from "../store/triggers";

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
  const runs = usePreview((s) => s.runs);
  const loaded = usePreview((s) => s.loaded);
  const error = usePreview((s) => s.historyError);
  const picked = usePreview((s) => s.picked);
  const [confirming, setConfirming] = useState<string | null>(null);
  const cancelConfirm = useCallback(() => setConfirming(null), []);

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

  return (
    <section className="flex min-h-0 flex-1 flex-col border-t border-line">
      <div className="flex h-10 shrink-0 items-center gap-2 px-4">
        <h3 className="section-title !mb-0 flex-1">
          History <span className="ml-1 tabular-nums text-subtle">{runs.length || ""}</span>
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
        {runs.map((r, i) => (
          <HistoryRow
            key={r.id}
            run={r}
            number={runs.length - i}
            confirming={confirming === r.id}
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
          <span className="font-medium tabular-nums">#{number}</span>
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
