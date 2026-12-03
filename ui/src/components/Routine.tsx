import { useEffect, useRef, useState } from "react";
import { ChevronDown, CloudUpload, Pause, Play, RotateCcw, Wrench } from "lucide-react";
import clsx from "clsx";
import { formatDuration } from "../canvas/FlowNode";
import { relativeTime } from "../preview/History";
import type { JsonValue, RoutineRun, RoutineStatus, RunnerStatus } from "../lib/types";
import { openRun } from "../store/preview";
import { SaveTestButton } from "../preview/Tests";
import { routineHealth, useRoutines } from "../store/routines";
import { untilText, whenText } from "../store/triggers";
import { useWorkflows } from "../store/workflows";

/** Re-renders every `ms` (for "in 40 s" countdowns). */
function useNow(ms = 10_000) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(t);
  }, [ms]);
  return now;
}

/** Polls the open workflow's Live status (and History while the panel is
 * open): the runner is another process and pushes nothing. */
function usePoll(workflowId: string | null, open: boolean) {
  useEffect(() => {
    if (!workflowId) return;
    const load = () => void useRoutines.getState().load(workflowId, open);
    load();
    const t = setInterval(load, open ? 4_000 : 15_000);
    return () => clearInterval(t);
  }, [workflowId, open]);
}

const HEALTH_LABEL = {
  draft: "Publish",
  live: "Live",
  paused: "Paused",
  offline: "Runner offline",
} as const;

/** Top bar: Publish, and once published, the routine's state with its
 * Live and History panel. */
export function RoutineButton() {
  const id = useWorkflows((s) => s.currentId);
  const status = useRoutines((s) => (id ? s.byWorkflow[id] : undefined));
  const busy = useRoutines((s) => (id ? s.busy[id] : undefined));
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  usePoll(id, open);
  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => !root.current?.contains(e.target as Node) && setOpen(false);
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [open]);

  if (!id) return null;
  const health = routineHealth(status);
  const published = !!status?.revision;
  return (
    <div ref={root} className="relative">
      <button
        className="routine-button"
        data-health={health}
        data-open={open || undefined}
        onClick={() => setOpen((v) => !v)}
        title={published ? "Live status and History of this routine" : "Publish: keep this workflow running in the background"}
      >
        {published ? <span className="trigger-dot" data-health={dotHealth(health)} /> : <CloudUpload size={13} />}
        {busy === "publish" ? "Publishing…" : HEALTH_LABEL[health]}
        {published && <span className="routine-rev">r{status!.revision!.number}</span>}
        {status?.unpublishedEdits && <span className="routine-edits" title="The draft has edits that aren't published" />}
        <ChevronDown size={12} className={clsx("text-subtle transition-transform", open && "rotate-180")} />
      </button>
      {open && <RoutinePanel workflowId={id} status={status} />}
    </div>
  );
}

const dotHealth = (h: ReturnType<typeof routineHealth>) =>
  h === "live" ? "active" : h === "offline" ? "error" : "off";

function RoutinePanel({ workflowId, status }: { workflowId: string; status: RoutineStatus | undefined }) {
  const [tab, setTab] = useState<"live" | "history">("live");
  const history = useRoutines((s) => s.history[workflowId]);
  const published = !!status?.revision;
  return (
    <div className="trigger-popover routine-popover pop-in" role="dialog" aria-label="Routine">
      <div className="flex items-center justify-between px-3 pb-2 pt-3">
        <span className="font-medium">Routine</span>
        {published && (
          <div className="routine-tabs" role="tablist">
            {(["live", "history"] as const).map((t) => (
              <button key={t} role="tab" aria-selected={tab === t} onClick={() => setTab(t)}>
                {t === "live" ? "Live" : "History"}
                {t === "history" && history?.length ? <span className="tabular-nums text-subtle"> {history.length}</span> : null}
              </button>
            ))}
          </div>
        )}
      </div>
      {!status ? (
        <p className="px-3 pb-3 text-[12px] text-muted">Loading…</p>
      ) : !published ? (
        <Unpublished workflowId={workflowId} status={status} />
      ) : tab === "live" ? (
        <Live workflowId={workflowId} status={status} />
      ) : (
        <History workflowId={workflowId} runs={history ?? []} />
      )}
    </div>
  );
}

/** Not published yet: what Publish does, and what stops it. */
function Unpublished({ workflowId, status }: { workflowId: string; status: RoutineStatus }) {
  const busy = useRoutines((s) => s.busy[workflowId]);
  const blocked = status.problems.length > 0;
  return (
    <div className="flex flex-col gap-2.5 px-3 pb-3">
      <p className="text-[12px] leading-relaxed text-muted">
        Publishing saves this draft as a revision that the background runner keeps running, on its schedule or as its webhook is
        called, even with Minicoder closed. Later edits stay a draft until you publish again; Preview always runs the draft.
      </p>
      {blocked && (
        <ul className="routine-problems">
          {status.problems.map((p) => (
            <li key={p}>{p}</li>
          ))}
        </ul>
      )}
      <RunnerRow runner={status.runner} workflowId={workflowId} />
      <button
        className="routine-primary"
        disabled={blocked || !!busy}
        onClick={() => void useRoutines.getState().publish(workflowId)}
        title={blocked ? "Fix what's listed first" : "Publish the draft as revision 1"}
      >
        <CloudUpload size={13} />
        {busy === "publish" ? "Publishing…" : "Publish"}
      </button>
    </div>
  );
}

function Live({ workflowId, status }: { workflowId: string; status: RoutineStatus }) {
  const now = useNow();
  const busy = useRoutines((s) => s.busy[workflowId]);
  const rev = status.revision!;
  const paused = status.pausedAt != null;
  const last = status.lastRun;
  return (
    <div className="flex flex-col gap-1 px-1.5 pb-1.5">
      <div className="routine-section">
        <div className="routine-line">
          <span className="text-muted">Active revision</span>
          <span>
            <span className="routine-rev">r{rev.number}</span>
            <span className="ml-1.5 text-subtle">published {relativeTime(rev.publishedAt)}</span>
          </span>
        </div>
        {status.unpublishedEdits && (
          <div className="routine-note" data-tone="edits">
            <span>The draft has edits that aren't published.</span>
            <button disabled={!!busy || status.problems.length > 0} onClick={() => void useRoutines.getState().publish(workflowId)}>
              {busy === "publish" ? "Publishing…" : `Publish r${rev.number + 1}`}
            </button>
          </div>
        )}
        {status.unpublishedEdits && status.problems.length > 0 && (
          <ul className="routine-problems">
            {status.problems.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        )}
        <div className="routine-line">
          <span className="text-muted">Next run</span>
          {paused ? (
            <span className="text-subtle">Paused {relativeTime(status.pausedAt!)}</span>
          ) : status.nextRun != null ? (
            <span className="tabular-nums">
              {whenText(status.nextRun)} <span className="text-subtle">· {untilText(status.nextRun, now)}</span>
            </span>
          ) : (
            <span className="text-subtle">None scheduled</span>
          )}
        </div>
        {status.overdueSince != null && !paused && (
          <div className="routine-note" data-tone="warn">
            Due since {whenText(status.overdueSince)}: the runner wasn't there to run it.
          </div>
        )}
        <div className="routine-line">
          <span className="text-muted">Last result</span>
          {last ? (
            <button className="routine-last" onClick={() => void openRun(last.run.id)} title="Open this run in Preview">
              <span className="run-mark" data-status={markOf(last.run.status)} />
              {STATUS_WORD[last.run.status] ?? last.run.status}
              <span className="text-subtle">{relativeTime(last.run.startedAt)}</span>
            </button>
          ) : (
            <span className="text-subtle">No runs yet</span>
          )}
        </div>
        {last && last.shown.length > 0 && <ShownText run={last} />}
      </div>

      {status.queue.length > 0 && (
        <div className="routine-section">
          <span className="routine-label">{paused ? "Queued, waiting for Resume" : "Queue"}</span>
          {status.queue.map((q) => (
            <div key={q.runId} className="routine-line">
              <span className="flex items-center gap-1.5">
                <span className="run-mark" data-status={q.state === "running" ? "running" : "queued"} />
                <span className="truncate">{q.detail}</span>
              </span>
              <span className="routine-rev">r{q.revision}</span>
            </div>
          ))}
        </div>
      )}

      <div className="routine-section">
        <RunnerRow runner={status.runner} workflowId={workflowId} />
      </div>

      <div className="flex items-center gap-1.5 px-1.5 pt-1">
        {paused ? (
          <button className="routine-secondary" disabled={!!busy} onClick={() => void useRoutines.getState().resume(workflowId)}>
            <Play size={12} /> {busy === "resume" ? "Resuming…" : "Resume"}
          </button>
        ) : (
          <button className="routine-secondary" disabled={!!busy} onClick={() => void useRoutines.getState().pause(workflowId)}>
            <Pause size={12} /> {busy === "pause" ? "Pausing…" : "Pause"}
          </button>
        )}
        <span className="flex-1" />
        <button
          className="routine-quiet"
          disabled={!!busy}
          onClick={() => {
            if (window.confirm("Stop running this workflow in the background? Its History and revisions stay.")) {
              void useRoutines.getState().unpublish(workflowId);
            }
          }}
        >
          Unpublish
        </button>
      </div>
    </div>
  );
}

/** The runner process and the agent that keeps it alive. */
function RunnerRow({ runner, workflowId }: { runner: RunnerStatus; workflowId: string }) {
  const repairing = useRoutines((s) => s.repairing);
  const agent = runner.agent;
  // Off on purpose (every routine paused) isn't a fault: grey, not red.
  const [health, word] = runner.online
    ? ["active", "Online"]
    : agent.state === "idle"
      ? ["off", "Not needed"]
      : ["error", "Offline"];
  return (
    <div className="flex flex-col gap-1">
      <div className="routine-line">
        <span className="text-muted">Runner</span>
        <span className="flex items-center gap-1.5">
          <span className="trigger-dot" data-health={health} />
          {word}
        </span>
      </div>
      <div className="routine-agent" data-state={agent.state}>
        <span className="min-w-0 flex-1">{agent.detail}</span>
        {agent.repairable && (
          <button onClick={() => void useRoutines.getState().repair(workflowId)} disabled={repairing}>
            <Wrench size={11} /> {repairing ? "Repairing…" : "Repair"}
          </button>
        )}
      </div>
      {agent.label && (
        <span className="truncate font-mono text-[10.5px] text-subtle" title={agent.plist}>
          {agent.label}
        </span>
      )}
    </div>
  );
}

function History({ workflowId, runs }: { workflowId: string; runs: RoutineRun[] }) {
  if (!runs.length)
    return <p className="px-3 pb-3 text-[12px] text-muted">No runs yet. Runs from its schedule or webhook show here with the revision they ran.</p>;
  return (
    <div className="routine-history">
      {runs.map((r) => (
        <div key={r.run.id} className="routine-run" data-status={r.run.status}>
          <button className="routine-run-head" onClick={() => void openRun(r.run.id)} title="Open this run in Preview">
            <span className="run-mark" data-status={markOf(r.run.status)} />
            <span className="font-medium">{STATUS_WORD[r.run.status] ?? r.run.status}</span>
            <span className="routine-rev">r{r.revision}</span>
            <span className="truncate text-subtle">{r.run.trigger?.detail}</span>
            <span className="flex-1" />
            <span className="shrink-0 tabular-nums text-subtle">
              {new Date(r.run.startedAt).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })}
              {r.run.durationMs > 0 && ` · ${formatDuration(r.run.durationMs)}`}
            </span>
          </button>
          {r.run.error && r.run.status !== "succeeded" && <p className="routine-run-error">{r.run.error}</p>}
          {r.shown.length > 0 && <ShownText run={r} />}
          {(r.canRerun || r.rerun || r.rerunOf || r.run.status === "succeeded") && (
            <div className="flex items-center gap-2 pt-1 text-[11px] text-subtle">
              {r.rerunOf && <span>Rerun of {r.rerunOf.slice(0, 8)}</span>}
              {r.rerun && <span>Rerun already</span>}
              {r.canRerun && (
                <button className="routine-rerun" onClick={() => void useRoutines.getState().rerun(workflowId, r.run.id)}>
                  <RotateCcw size={11} /> Rerun on r{r.revision}
                </button>
              )}
              {r.run.status === "succeeded" && (
                <SaveTestButton runId={r.run.id} className="routine-rerun ml-auto" label="Save as test" />
              )}
            </div>
          )}
        </div>
      ))}
    </div>
  );
}

function ShownText({ run }: { run: RoutineRun }) {
  const text = run.shown.map((s) => textOf(s.value)).join("\n\n");
  return <p className="routine-shown">{text}</p>;
}

function textOf(v: JsonValue): string {
  return typeof v === "string" ? v : JSON.stringify(v, null, 1);
}

const STATUS_WORD: Record<string, string> = {
  succeeded: "Succeeded",
  failed: "Failed",
  cancelled: "Cancelled",
  running: "Running",
  waiting: "Waiting",
  interrupted: "Interrupted",
};

function markOf(status: string): string {
  if (status === "succeeded") return "done";
  if (status === "interrupted") return "cancelled";
  return status;
}
