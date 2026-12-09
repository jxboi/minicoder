import { useEffect } from "react";
import { useStaleResult } from "../store/run";
import { ArrowLeft, CornerLeftUp, Play } from "lucide-react";
import { formatDuration } from "../canvas/FlowNode";
import { openRun, replay, usePreview } from "../store/preview";
import { useGraph } from "../store/graph";
import { notionOutcomeTone, notionWriteOutcomeFromNodes } from "../lib/notion-outcome";
import { Compare } from "./Compare";
import { ExecutionMap } from "./ExecutionMap";
import { History } from "./History";
import { InputForm } from "./InputForm";
import { ReviewTestAction, Tests } from "./Tests";
import { Outputs } from "./Outputs";
import { TracePanel } from "./Trace";
import { useAllNodeRuns, useViewGraph, useViewSummary } from "./view";
import { Waits } from "./Waits";

/** The Preview page: run the workflow the way its user would (a form in,
 * results out) and look inside each run. */
export function Preview() {
  const comparing = usePreview((s) => s.comparing);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const el = e.target as HTMLElement | null;
      if (el && ["INPUT", "TEXTAREA"].includes(el.tagName)) return;
      const p = usePreview.getState();
      if (p.selected) p.select(null);
      else if (p.comparing) p.closeCompare();
      else if (p.opened) p.close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    <div className="flex min-h-0 min-w-0 flex-1">
      <aside className="flex w-[284px] shrink-0 flex-col border-r border-line bg-surface">
        <InputForm />
        <Tests />
        <History />
      </aside>
      <main className="flex min-w-0 flex-1 flex-col bg-bg">
        {comparing ? (
          <Compare runs={comparing} />
        ) : (
          <>
            <RunBar />
            <Waits />
            <div className="relative h-[44%] min-h-[220px] shrink-0 border-b border-line">
              <ExecutionMap />
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto">
              <Outputs />
            </div>
          </>
        )}
      </main>
      {!comparing && <TracePanel />}
    </div>
  );
}

const RESULT = {
  succeeded: "Succeeded",
  failed: "Failed",
  cancelled: "Cancelled",
  running: "Running…",
  waiting: "Paused, waiting",
  interrupted: "Interrupted",
} as const;

/** What's on screen: the latest run, or a past one opened from history. */
function RunBar() {
  const opened = usePreview((s) => s.opened);
  const stale = useStaleResult() && !opened;
  const runs = usePreview((s) => s.runs);
  const summary = useViewSummary();
  const graph = useViewGraph();
  const allNodeRuns = useAllNodeRuns();
  const hasNodes = useGraph((s) => s.nodes.length > 0);
  const notionOutcome = notionWriteOutcomeFromNodes(graph.nodes, allNodeRuns);
  const fromName = summary.fromNode
    ? (graph.nodes.find((n) => n.id === summary.fromNode)?.label ?? "a node")
    : null;
  const number = opened ? runs.length - runs.findIndex((r) => r.id === opened.record.id) : null;
  const status = summary.status;
  const mark = status === "succeeded" ? "done" : status === "starting" ? "running" : status;
  const going = status === "starting" || status === "running" || status === "waiting";

  return (
    <div className="flex h-10 shrink-0 items-center gap-2 border-b border-line bg-surface px-4 text-[12px]">
      {opened && (
        <button
          onClick={() => usePreview.getState().close()}
          className="-ml-1.5 flex h-7 items-center gap-1 rounded-md px-1.5 text-muted hover:bg-hover hover:text-text"
          title="Back to the latest run (Esc)"
        >
          <ArrowLeft size={13} />
        </button>
      )}
      <span className="run-mark" data-status={status === "idle" || stale ? "queued" : mark} />
      <span className="font-medium">
        {stale ? "From a previous draft" : opened
          ? `Run #${number ?? "?"}`
          : status === "idle"
            ? hasNodes
              ? "Ready to run"
              : "Add nodes in the editor first"
            : status === "starting"
              ? "Running…"
              : RESULT[status]}
      </span>
      {opened && (
        <span className="text-muted">
          {new Date(opened.record.startedAt).toLocaleString(undefined, {
            month: "short",
            day: "numeric",
            hour: "numeric",
            minute: "2-digit",
            second: "2-digit",
          })}
          {" · "}
          {RESULT[opened.record.status]}
        </span>
      )}
      {status !== "idle" && !going && (
        <span className="tabular-nums text-subtle">{formatDuration(summary.durationMs)}</span>
      )}
      {fromName && <span className="history-tag">re-run from {fromName}</span>}
      {summary.replayed && !opened && <span className="history-tag" data-replayed-badge>replayed</span>}
      {notionOutcome && (
        <span
          className="history-tag"
          data-notion-outcome={notionOutcomeTone(notionOutcome)}
          title="Notion write approval outcome"
        >
          {notionOutcome}
        </span>
      )}
      {summary.error && status === "failed" && (
        <span className="min-w-0 truncate text-[var(--danger)]" title={summary.error}>
          {summary.error}
        </span>
      )}
      <span className="flex-1" />
      {opened?.record.trigger?.parent && (
        <button
          className="btn h-7"
          onClick={() => void openRun(opened.record.trigger!.parent!.runId)}
          title="Open the run whose Call workflow node started this one"
        >
          <CornerLeftUp size={11} /> Parent run
        </button>
      )}
      {opened?.record.status === "succeeded" && !opened.record.fromNode && (
        <ReviewTestAction key={opened.record.id} runId={opened.record.id} />
      )}
      {opened && (
        <button className="btn h-7" onClick={() => void replay(opened.record.id)} title="Run again with this run's input">
          <Play size={11} /> Replay
        </button>
      )}
    </div>
  );
}
