import { useEffect, useMemo, useState, type ReactNode } from "react";
import { AlertTriangle, ChevronRight, Pencil, Pin, PinOff, Play, RotateCcw, X } from "lucide-react";
import clsx from "clsx";
import { formatDuration } from "../canvas/FlowNode";
import { Block, ChildRunLink, JsonBlock, PortsBlock, RunError, StreamBlock } from "../inspector/RunPanel";
import { nodeIcon } from "../lib/icons";
import { notionOutcomeTone, notionWriteNodeOutcome } from "../lib/notion-outcome";
import { estimateCost, formatCost, formatTokens } from "../lib/pricing";
import type { JsonValue, TokenUsage } from "../lib/types";
import { useApp } from "../store/app";
import { useCatalog } from "../store/catalog";
import { useEditor } from "../store/editor";
import { pinNode, rememberSavedResultInputs, savedResultInputs, useGraph, type Ports } from "../store/graph";
import { useWorkflows } from "../store/workflows";
import { rerunFrom, usePreview } from "../store/preview";
import { isActive, useRun, type NodeRun } from "../store/run";
import { approvalDecision, useAllNodeRuns, useNodeRun, useViewGraph, useViewSummary } from "./view";

const STATUS_TEXT: Record<NodeRun["status"], string> = {
  queued: "Queued",
  running: "Running",
  done: "Done",
  failed: "Failed",
  skipped: "Skipped",
  cancelled: "Cancelled",
  waiting: "Waiting",
};

/** The right column: the selected node's trace, else the run's timeline. */
export function TracePanel() {
  const selected = usePreview((s) => s.selected);
  const graph = useViewGraph();
  const exists = selected && graph.nodes.some((n) => n.id === selected);
  return (
    <aside className="flex w-[328px] min-w-[240px] shrink flex-col overflow-hidden border-l border-line bg-surface">
      {exists ? <NodeTrace key={selected} id={selected} /> : <Timeline />}
    </aside>
  );
}

function NodeTrace({ id }: { id: string }) {
  const graph = useViewGraph();
  const node = graph.nodes.find((n) => n.id === id)!;
  const d = useCatalog((s) => s.byKind[node.kind]);
  const run = useNodeRun(id);
  const Icon = nodeIcon(d?.icon ?? "box");
  const decision = approvalDecision(node.kind, run);
  const notionOutcome = notionWriteNodeOutcome(node.kind, run);
  const display = run?.outputs?.display as { title?: string; value?: JsonValue } | undefined;
  const kindLabel = d?.label ?? node.kind;
  const name = node.label || kindLabel;

  return (
    <>
      <header className="flex h-12 shrink-0 items-center gap-2.5 border-b border-line px-3" data-category={d?.category}>
        <span className="flow-node-icon grid size-7 shrink-0 place-items-center rounded-md">
          <Icon size={14} strokeWidth={2} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate font-medium leading-tight">{name}</div>
          {/* The type only when a custom name differs from it (#383). */}
          {name !== kindLabel && <div className="truncate text-[11px] text-subtle" data-trace-kind>{kindLabel}</div>}
        </div>
        {run && (
          <span className="run-status" data-status={run.status}>
            <span className="run-mark" data-status={run.status} />
            {STATUS_TEXT[run.status]}
          </span>
        )}
        <button
          onClick={() => usePreview.getState().select(null)}
          className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text"
          title="Close (Esc)"
        >
          <X size={13} />
        </button>
      </header>
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-3 [&>*]:shrink-0">
        {!run ? (
          <p className="py-6 text-center text-[12px] text-muted">This node hasn't run yet.</p>
        ) : (
          <>
            <Metrics run={run} />
            {decision && <p>Decision: {decision}</p>}
            {notionOutcome && (
              <p className="rounded-md border border-line bg-bg px-2.5 py-1.5 text-[12px] font-medium" data-notion-outcome={notionOutcomeTone(notionOutcome)}>
                {notionOutcome}
              </p>
            )}
            {run.origin && (
              <p className="trace-note" data-kind={run.origin}>
                {run.origin === "pinned" ? <Pin size={12} /> : <RotateCcw size={12} />}
                {run.origin === "pinned"
                  ? "Used a saved result instead of running."
                  : "Kept its outputs from the previous run."}
              </p>
            )}
            {run.origin === "pinned" && <StaleSavedResult id={id} inputs={run.inputs} />}
            {run.error && <RunError message={run.error} />}
            <ChildRunLink outputs={run.outputs} />
            {run.tokens && <StreamBlock text={run.tokens} live={run.status === "running"} />}
            {run.inputs && Object.keys(run.inputs).length > 0 && <PortsBlock title="Inputs" ports={run.inputs} open />}
            {display ? (
              <JsonBlock title={String(display.title ?? "Shown")} value={display.value ?? null} open />
            ) : (
              run.outputs &&
              Object.keys(run.outputs).length > 0 && <PortsBlock title="Outputs" ports={run.outputs} open={!run.tokens} />
            )}
            {run.logs.length > 0 && <Block title="Log">{run.logs.join("\n")}</Block>}
          </>
        )}
        <Actions id={id} kind={node.kind} run={run} />
      </div>
    </>
  );
}

function Metrics({ run }: { run: NodeRun }) {
  const cost = estimateCost(run.usage);
  return (
    <dl className="trace-metrics">
      <Metric label="Duration">
        {run.durationMs !== undefined && run.status !== "skipped" ? formatDuration(run.durationMs) : "—"}
      </Metric>
      <Metric label="Started">{run.startedMs !== undefined ? `+${formatDuration(run.startedMs)}` : "—"}</Metric>
      {run.usage ? (
        <>
          <Metric label="Tokens">
            <span title={usageTitle(run.usage)}>
              {formatTokens(run.usage.inputTokens)} in · {formatTokens(run.usage.outputTokens)} out
            </span>
          </Metric>
          <Metric label="Cost">
            <span title="Estimated from list prices">{cost === null ? "—" : `≈ ${formatCost(cost)}`}</span>
          </Metric>
          <Metric label="Model" wide>
            <span className="truncate font-mono text-[11px]">{run.usage.model}</span>
          </Metric>
        </>
      ) : null}
      {(run.iterations !== undefined || run.itemsDone > 0) && (
        <Metric label="Items">{run.iterations ?? `${run.itemsDone} so far`}</Metric>
      )}
      {run.retries > 0 && <Metric label="Retries">{run.retries}</Metric>}
      {run.reason && (
        <Metric label={run.status === "skipped" ? "Skipped" : "Note"} wide>
          {run.reason}
        </Metric>
      )}
    </dl>
  );
}

const usageTitle = (u: TokenUsage) =>
  `${u.inputTokens.toLocaleString()} input · ${u.outputTokens.toLocaleString()} output tokens over ${u.calls} call${u.calls === 1 ? "" : "s"}`;

function Metric({ label, children, wide }: { label: string; children: ReactNode; wide?: boolean }) {
  return (
    <div className={clsx("trace-metric", wide && "col-span-2")}>
      <dt>{label}</dt>
      <dd>{children}</dd>
    </div>
  );
}

/** Says when a step reused its saved result but got different inputs than
 * the run the result came from (#306). */
function StaleSavedResult({ id, inputs }: { id: string; inputs: Ports | null | undefined }) {
  const workflowId = useWorkflows((s) => s.currentId);
  const saved = workflowId ? savedResultInputs(workflowId, id) : undefined;
  if (saved === undefined || !inputs) return null;
  if (JSON.stringify(saved) === JSON.stringify(inputs)) return null;
  return (
    <p className="trace-note" data-kind="stale" data-saved-result-stale>
      <AlertTriangle size={12} />
      Inputs changed since you saved this result. Choose Run it for real again to see the new outcome.
    </p>
  );
}

/** How the current draft's step differs from the one in the viewed run (#256). */
export function draftStepChange(
  ran: { kind: string; label?: string | null; config?: JsonValue } | undefined,
  current: { kind: string; label?: string | null; config?: JsonValue } | undefined,
): "removed" | "changed" | null {
  if (!current) return "removed";
  if (!ran) return null;
  const same =
    ran.kind === current.kind &&
    (ran.label ?? "") === (current.label ?? "") &&
    JSON.stringify(ran.config ?? {}) === JSON.stringify(current.config ?? {});
  return same ? null : "changed";
}

/** **Edit this step**: select and center the matching step in the current draft. Never edits the run or re-runs (#256). */
export function editStep(id: string) {
  useGraph.getState().setSelection([id]);
  usePreview.getState().select(null);
  useApp.getState().setMode("editor");
  useEditor.getState().focusNode(id);
}

/** A step removed from the draft keeps only its note: there is nothing left to edit (#381). */
export function EditStepView({ change, onEdit }: { change: "removed" | "changed" | null; onEdit: () => void }) {
  return (
    <>
      {change !== "removed" && (
        <button className="trace-action" onClick={onEdit} title="Open this step in the editor" data-edit-step>
          <Pencil size={12} /> Edit this step
        </button>
      )}
      {change && (
        <p className="text-[11.5px] text-muted" data-edit-step-note={change}>
          {change === "removed"
            ? "This step was removed from the workflow after this run."
            : "This step was changed after this run. The editor shows the current version."}
        </p>
      )}
    </>
  );
}

function Actions({ id, kind, run }: { id: string; kind: string; run: NodeRun | undefined }) {
  const current = useGraph((s) => s.nodes.find((n) => n.id === id));
  const ran = useViewGraph().nodes.find((n) => n.id === id);
  const change = draftStepChange(
    ran ? { kind: ran.kind, label: ran.label, config: ran.config } : undefined,
    current ? { kind: current.data.kind, label: current.data.label, config: current.data.config as JsonValue } : undefined,
  );
  const d = useCatalog((s) => s.byKind[kind]);
  const busy = useRun((s) => isActive(s.status));
  const hasRun = !!run && run.status !== "queued";
  const [editing, setEditing] = useState(false);
  const pinned = current?.data.pinned;
  const workflowId = useWorkflows((s) => s.currentId);
  const isSink = !!d && d.outputs.length === 0;

  const template = useMemo<Ports>(() => {
    if (pinned) return pinned;
    if (run?.outputs && run.status === "done") return run.outputs;
    return Object.fromEntries((d?.outputs ?? []).map((p) => [p.id, null]));
  }, [pinned, run, d]);

  const rerunTitle = !hasRun
      ? "Run the workflow once first"
      : "Run this node and everything after it, reusing earlier outputs";

  return (
    <StepDebugView
      pinned={pinned ? (pinned as JsonValue) : null}
      editing={editing}
      canRerun={!busy && hasRun && !!current}
      rerunTitle={rerunTitle}
      removed={!current}
      showPinTools={!!current && !isSink}
      canPin={!!run?.outputs && run.status === "done"}
      onRerun={() => rerunFrom(id)}
      onPin={() => {
        if (!run?.outputs) return;
        pinNode(id, run.outputs);
        if (workflowId) rememberSavedResultInputs(workflowId, id, run.inputs ?? null);
      }}
      onMock={() => setEditing(true)}
      onEditPin={() => setEditing(true)}
      onUnpin={() => {
        pinNode(id, null);
        if (workflowId) rememberSavedResultInputs(workflowId, id, undefined);
      }}
      stepChange={<EditStepView change={change} onEdit={() => editStep(id)} />}
      editor={editing ? (
        <PinEditor
          initial={template}
          onDone={() => setEditing(false)}
          onSaved={() => workflowId && rememberSavedResultInputs(workflowId, id, undefined)}
          id={id}
          ports={d?.outputs.map((p) => p.id) ?? []}
        />
      ) : null}
    />
  );
}

/** A step's tools, below its result (#282). A saved result stays in view
 * with Run it for real again, since it is why the step didn't run; re-run
 * and Reuse this result are folded into Debug tools until wanted (#306). */
export function StepDebugView({
  pinned,
  editing,
  canRerun,
  rerunTitle,
  showPinTools,
  canPin,
  onRerun,
  onPin,
  onMock,
  onEditPin,
  onUnpin,
  stepChange,
  editor,
  initiallyOpen = false,
  removed = false,
}: {
  pinned: JsonValue | null;
  editing: boolean;
  canRerun: boolean;
  rerunTitle: string;
  showPinTools: boolean;
  /** The step has a result to reuse; without one, Reuse this result opens
   * the editor to type it. */
  canPin: boolean;
  onRerun: () => void;
  onPin: () => void;
  onMock: () => void;
  onEditPin: () => void;
  onUnpin: () => void;
  stepChange?: ReactNode;
  editor?: ReactNode;
  initiallyOpen?: boolean;
  /** The step is no longer in the draft: nothing to re-run or reuse, so no Debug tools (#381). */
  removed?: boolean;
}) {
  const [open, setOpen] = useState(initiallyOpen);
  // Typing a result with none to reuse opens the editor inside the fold.
  const mocking = editing && pinned == null;
  return (
    <section className="flex flex-col gap-2 border-t border-line pt-3">
      {stepChange}
      {pinned != null && (
        <div className="trace-pinned" data-pinned-state>
          <p className="trace-note" data-kind="pinned">
            <Pin size={12} />
            <span className="flex-1">Using a saved result: later runs reuse it instead of running this step.</span>
          </p>
          {!editing && (
            <div className="flex gap-2">
              <button className="trace-action flex-1" onClick={onUnpin} title="Run this step for real on every later run" data-unpin>
                <PinOff size={12} /> Run it for real again
              </button>
              <button className="trace-action" onClick={onEditPin}>
                <Pencil size={12} /> Edit saved result
              </button>
            </div>
          )}
          {!editing && <JsonBlock title="Saved result" value={pinned} />}
          {editing && editor}
        </div>
      )}
      {!removed && <details
        className="trace-debug"
        data-debug-tools
        open={open || mocking}
        onToggle={(e) => setOpen((e.currentTarget as HTMLDetailsElement).open)}
      >
        <summary className="trace-debug-summary">
          <ChevronRight size={12} className="trace-debug-chevron" />
          Debug tools
        </summary>
        <div className="flex flex-col gap-2 pt-2">
          <button className="trace-action" disabled={!canRerun} onClick={onRerun} title={rerunTitle}>
            <Play size={12} /> Re-run from here
          </button>
          {showPinTools && pinned == null && !mocking && (
            <button
              className="trace-action"
              onClick={canPin ? onPin : onMock}
              title={
                canPin
                  ? "Later runs reuse this result instead of running this step, until you run it for real again"
                  : "Type a result for later runs to reuse instead of running this step"
              }
              data-reuse-result
            >
              <Pin size={12} /> Reuse this result
            </button>
          )}
          {mocking && editor}
        </div>
      </details>}
    </section>
  );
}

function PinEditor({ id, initial, ports, onDone, onSaved }: { id: string; initial: Ports; ports: string[]; onDone: () => void; onSaved?: () => void }) {
  const [text, setText] = useState(() => JSON.stringify(initial, null, 2));
  const error = useMemo(() => {
    try {
      const v = JSON.parse(text);
      if (!v || typeof v !== "object" || Array.isArray(v)) return "Use an object of output ports, like { \"out\": … }";
      const unknown = Object.keys(v).filter((k) => !ports.includes(k));
      if (ports.length && unknown.length) return `Unknown port${unknown.length > 1 ? "s" : ""}: ${unknown.join(", ")} (has ${ports.join(", ")})`;
      return null;
    } catch (e) {
      return (e as Error).message;
    }
  }, [text, ports]);
  return (
    <div className="flex flex-col gap-2">
      <textarea
        autoFocus
        className={clsx("field min-h-[140px] py-2 font-mono text-[11.5px]", error && "is-invalid")}
        spellCheck={false}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") onDone();
          if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && !error) {
            e.preventDefault();
            e.stopPropagation();
            pinNode(id, JSON.parse(text));
            onSaved?.();
            onDone();
          }
        }}
      />
      {error && <span className="text-[11.5px] text-[var(--danger)]">{error}</span>}
      <div className="flex justify-end gap-2">
        <button className="btn" onClick={onDone}>
          Cancel
        </button>
        <button
          className="btn-primary disabled:opacity-50"
          disabled={!!error}
          onClick={() => {
            pinNode(id, JSON.parse(text));
            onSaved?.();
            onDone();
          }}
        >
          Save result
        </button>
      </div>
    </div>
  );
}

/** With no node picked: every node of the run on one time axis. */
function Timeline() {
  const graph = useViewGraph();
  const runs = useAllNodeRuns();
  const summary = useViewSummary();
  const catalog = useCatalog((s) => s.byKind);
  const live = summary.status === "running" || summary.status === "starting" || summary.status === "waiting";
  const now = useNow(live);
  const startedAt = useRun((s) => s.startedAt);

  const rows = useMemo(() => {
    const order = new Map(graph.nodes.map((n, i) => [n.id, i]));
    return graph.nodes
      .map((n) => ({ node: n, run: runs[n.id] }))
      .sort((a, b) => {
        const sa = a.run?.startedMs ?? Infinity;
        const sb = b.run?.startedMs ?? Infinity;
        return sa - sb || order.get(a.node.id)! - order.get(b.node.id)!;
      });
  }, [graph, runs]);

  const elapsed = live ? now - startedAt : summary.durationMs;
  const total = Math.max(
    1,
    elapsed,
    ...rows.map((r) => (r.run?.startedMs ?? 0) + (r.run?.durationMs ?? 0)),
  );
  const tokens = Object.values(runs).reduce((n, r) => n + (r.usage ? r.usage.inputTokens + r.usage.outputTokens : 0), 0);
  const cost = Object.values(runs).reduce<number | null>((sum, r) => {
    const c = estimateCost(r.usage);
    return c === null ? sum : (sum ?? 0) + c;
  }, null);

  if (summary.status === "idle" && !Object.keys(runs).length) {
    return (
      <div className="grid flex-1 place-items-center p-6 text-center text-[12px] text-muted">
        <p className="max-w-[240px]">Run the workflow, then click a node on the map to see its inputs, outputs and timing.</p>
      </div>
    );
  }

  return (
    <>
      <header className="flex h-12 shrink-0 items-center gap-2 border-b border-line px-3">
        <span className="flex-1 font-medium">Run trace</span>
        <span className="text-[11.5px] tabular-nums text-subtle">
          {formatDuration(elapsed)}
          {tokens > 0 && ` · ${formatTokens(tokens)} tok`}
          {cost !== null && cost > 0 && ` · ≈ ${formatCost(cost)}`}
        </span>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto py-2">
        {rows.map(({ node, run }) => {
          const d = catalog[node.kind];
          const Icon = nodeIcon(d?.icon ?? "box");
          const start = run?.startedMs ?? 0;
          const dur = run?.status === "running" ? Math.max(0, elapsed - start) : (run?.durationMs ?? 0);
          return (
            <button
              key={node.id}
              className="timeline-row"
              data-category={d?.category}
              onClick={() => usePreview.getState().select(node.id)}
            >
              <span className="flow-node-icon grid size-5 shrink-0 place-items-center rounded">
                <Icon size={11} strokeWidth={2} />
              </span>
              <span className="w-[96px] shrink-0 truncate text-left">{node.label || d?.label || node.kind}</span>
              <span className="timeline-track">
                {run?.startedMs !== undefined && (
                  <span
                    className="timeline-bar"
                    data-status={run.status}
                    style={{ left: `${(start / total) * 100}%`, width: `max(3px, ${(dur / total) * 100}%)` }}
                  />
                )}
                {run?.origin && <span className="timeline-origin">{run.origin === "pinned" ? "pinned" : "last run"}</span>}
              </span>
              <span className="w-[46px] shrink-0 text-right text-[11px] tabular-nums text-subtle">
                {run?.status === "skipped" ? "skip" : run?.durationMs !== undefined ? formatDuration(run.durationMs) : ""}
              </span>
            </button>
          );
        })}
      </div>
    </>
  );
}

/** performance.now(), refreshed every animation frame while `on`. */
function useNow(on: boolean): number {
  const [now, setNow] = useState(() => performance.now());
  useEffect(() => {
    if (!on) return;
    let f = 0;
    const tick = () => {
      setNow(performance.now());
      f = requestAnimationFrame(tick);
    };
    f = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(f);
  }, [on]);
  return now;
}
