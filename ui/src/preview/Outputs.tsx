import { memo, useEffect, useMemo, useRef } from "react";
import { Markdown } from "./Markdown";
import { CircleX, MonitorPlay, Pencil, Play, ScanSearch } from "lucide-react";
import { Json, CopyButton, RunError } from "../inspector/RunPanel";
import type { FormField } from "../lib/form-fields";
import { notionOutcomeTone, notionWriteOutcomeFromNodes } from "../lib/notion-outcome";
import type { JsonValue, WireNode } from "../lib/types";
import { useApp } from "../store/app";
import { useBundles } from "../store/bundles";
import { useGraph } from "../store/graph";
import { applyRunInputToForm, fieldsOf, snapshotFormInput, triggerOf, usePreview } from "../store/preview";
import { useWorkflows } from "../store/workflows";
import { useShallow } from "zustand/react/shallow";
import { DataTable } from "./Table";
import { editStep } from "./Trace";
import { nodeName, useAllNodeRuns, useNodeRun, useViewGraph, useViewSummary, type ViewGraph } from "./view";

interface DisplayValue {
  title?: string;
  format?: string;
  value?: JsonValue;
}

/** Display nodes in reading order (top to bottom, then left to right), each
 * with the node that feeds it, whose streamed tokens show while it works. */
function displaysOf(graph: ViewGraph): { node: WireNode; source: string | null }[] {
  return graph.nodes
    .filter((n) => n.kind === "output.display")
    .sort((a, b) => a.position.y - b.position.y || a.position.x - b.position.x)
    .map((node) => ({ node, source: graph.edges.find((e) => e.target === node.id)?.source ?? null }));
}

function sameJsonValue(a: JsonValue | undefined, b: JsonValue | undefined): boolean {
  const left = a ?? null;
  const right = b ?? null;
  if (left === right) return true;
  if (typeof left !== typeof right || left === null || right === null) return false;
  if (Array.isArray(left) || Array.isArray(right)) {
    return Array.isArray(left) && Array.isArray(right) && left.length === right.length && left.every((item, i) => sameJsonValue(item, right[i]));
  }
  if (typeof left === "object" && typeof right === "object") {
    const lk = Object.keys(left);
    const rk = Object.keys(right);
    return lk.length === rk.length && lk.every((k) => Object.hasOwn(right, k) && sameJsonValue(left[k], right[k]));
  }
  return false;
}

function formatRunInputValue(value: JsonValue): string {
  if (value === null) return "—";
  if (typeof value === "boolean") return value ? "Yes" : "No";
  if (Array.isArray(value)) return value.map((v) => (typeof v === "string" ? v : JSON.stringify(v))).join(", ") || "None";
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}

/** Displays the exact inputs that produced the shown run when it was replayed,
 * opened from history, or differs from the editable Inputs form (#215). */
export function RunInputsNoticeView({
  input,
  fields,
  replayed,
  opened,
  matchesForm,
  onUseInInputs,
  className,
}: {
  input: JsonValue;
  fields: FormField[];
  replayed: boolean;
  opened: boolean;
  matchesForm: boolean;
  onUseInInputs?: () => void;
  className?: string;
}) {
  if (!replayed && !opened && matchesForm) return null;
  const isObject = input !== null && typeof input === "object" && !Array.isArray(input);
  const entries = isObject ? Object.entries(input) : [];
  if (input === null && matchesForm) return null;
  const canApply = !matchesForm && isObject && entries.some(([k]) => fields.some((f) => f.name === k));
  const heading = replayed
    ? "Inputs used for this replayed run"
    : opened
      ? "Inputs used for this run"
      : "Inputs used for this result";

  return (
    <section
      className={`rounded-lg border border-line bg-surface px-3.5 py-2.5 text-[12px]${className ? ` ${className}` : ""}`}
      aria-label={heading}
      data-run-inputs
    >
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium text-text">{heading}</span>
        {!matchesForm && <span className="text-[11px] text-subtle">Differs from the Inputs form</span>}
        <span className="flex-1" />
        {canApply && onUseInInputs && (
          <button
            type="button"
            className="btn h-6 px-2 text-[11.5px]"
            onClick={onUseInInputs}
            data-use-in-inputs
          >
            Use in Inputs
          </button>
        )}
      </div>
      {entries.length > 0 ? (
        <dl className="mt-1.5 flex flex-wrap gap-x-4 gap-y-1 text-[12px]">
          {entries.map(([key, value]) => {
            const label = fields.find((f) => f.name === key)?.label ?? key;
            return (
              <div key={key} className="flex items-baseline gap-1.5">
                <dt className="text-muted">{label}:</dt>
                <dd className="font-medium text-text">{formatRunInputValue(value)}</dd>
              </div>
            );
          })}
        </dl>
      ) : (
        <p className="mt-1 text-[12px] text-muted">
          {input === null ? "Trigger default values" : formatRunInputValue(input)}
        </p>
      )}
    </section>
  );
}

function RunInputsNotice({ className }: { className?: string }) {
  const summary = useViewSummary();
  const opened = usePreview((s) => !!s.opened);
  const trigger = useGraph((s) => triggerOf(s.nodes));
  const fields = useMemo(() => fieldsOf(trigger), [trigger]);
  const wf = useWorkflows((s) => s.currentId);
  const typed = usePreview((s) => (wf ? s.values[wf] : undefined));
  if (summary.status === "idle") return null;
  const formInput = snapshotFormInput(fields, typed);
  const matchesForm = sameJsonValue(summary.input, formInput);
  return (
    <RunInputsNoticeView
      input={summary.input}
      fields={fields}
      replayed={summary.replayed}
      opened={opened}
      matchesForm={matchesForm}
      onUseInInputs={() => applyRunInputToForm(summary.input)}
      className={className}
    />
  );
}

export function OutputsEmptyView({
  emptyWorkflow,
  busy,
  onOpenEditor,
  onTrySample,
}: {
  emptyWorkflow: boolean;
  busy: boolean;
  onOpenEditor: () => void;
  onTrySample: () => void;
}) {
  return (
    <div className="grid flex-1 place-items-center p-6">
      <div className="flex max-w-[340px] flex-col items-center gap-2 text-center">
        <div className="grid size-9 place-items-center rounded-lg border border-line bg-surface text-subtle">
          <MonitorPlay size={16} />
        </div>
        <p className="font-medium">{emptyWorkflow ? "Empty workflow" : "No results are shown here yet"}</p>
        <p className="text-muted">
          {emptyWorkflow
            ? "Add nodes in the editor, or try a sample workflow that runs without an account."
            : "Click a step to see what it produced. To show a result here every time, add a Display step in the editor."}
        </p>
        <div className="mt-2 flex flex-wrap items-center justify-center gap-2">
          {emptyWorkflow && (
            <button type="button" className="btn-primary" disabled={busy} onClick={onTrySample} data-try-sample-workflow>
              <Play size={12} className="mr-1.5" />
              Try a sample workflow
            </button>
          )}
          <button type="button" className="btn" onClick={onOpenEditor} data-open-editor>
            <Pencil size={12} />
            Open editor
          </button>
        </div>
      </div>
    </div>
  );
}

export function RunOutcomeNoticeView({
  outcome,
  className,
}: {
  outcome: string | undefined;
  className?: string;
}) {
  if (!outcome) return null;
  const tone = notionOutcomeTone(outcome);
  const borderClass =
    tone === "danger"
      ? "border-[var(--danger)]/40 text-[var(--danger)]"
      : tone === "ok"
        ? "border-[var(--ok)]/40 text-[var(--ok)]"
        : "border-line text-muted";
  return (
    <section
      className={`rounded-lg border bg-surface px-3.5 py-2 text-[12px] font-medium ${borderClass}${className ? ` ${className}` : ""}`}
      aria-label="Notion write outcome"
      data-run-outcome={tone}
    >
      {outcome}
    </section>
  );
}

function RunOutcomeNotice({ className }: { className?: string }) {
  const graph = useViewGraph();
  const nodeRuns = useAllNodeRuns();
  const outcome = notionWriteOutcomeFromNodes(graph.nodes, nodeRuns);
  return <RunOutcomeNoticeView outcome={outcome} className={className} />;
}

/** A failed run, said in full ahead of any empty state or result cards:
 * which step failed and what happened, wrapped, with no hover needed (#274). */
export function RunFailureView({
  step,
  message,
  className,
  onShowStep,
  onEditStep,
}: {
  /** The failed step's name, when the run says which one it was. */
  step: string | null;
  message: string;
  className?: string;
  onShowStep?: () => void;
  onEditStep?: () => void;
}) {
  return (
    <section className={`run-failure${className ? ` ${className}` : ""}`} role="alert" aria-label="Run failed" data-run-failure>
      <p className="flex items-start gap-1.5 font-medium" data-run-failure-step>
        <CircleX size={15} className="mt-px shrink-0" />
        <span className="min-w-0 break-words">{step ? `“${step}” failed` : "The run failed"}</span>
      </p>
      <RunError message={message} />
      {(onShowStep || onEditStep) && (
        <div className="flex flex-wrap gap-2">
          {onShowStep && (
            <button type="button" className="btn h-7" onClick={onShowStep} data-run-failure-show>
              <ScanSearch size={12} /> Show step details
            </button>
          )}
          {onEditStep && (
            <button type="button" className="btn h-7" onClick={onEditStep} data-run-failure-edit>
              <Pencil size={12} /> Edit this step
            </button>
          )}
        </div>
      )}
    </section>
  );
}

/** The failed step of a run: its id, and its error when it has one. */
export function failedStepOf(graph: ViewGraph, nodeRuns: Record<string, { status: string; error?: string; startedMs?: number }>) {
  const failed = Object.entries(nodeRuns)
    .filter(([, r]) => r.status === "failed")
    .sort(([, a], [, b]) => (a.startedMs ?? 0) - (b.startedMs ?? 0));
  if (!failed.length) return null;
  const [id, run] = failed[0];
  const node = graph.nodes.find((n) => n.id === id);
  return { id, name: nodeName(node, id), error: run.error ?? null, exists: !!node };
}

/** What the failure panel says for the shown run, or null when it didn't fail. */
export function runFailureOf(
  summary: { status: string; error: string | null },
  graph: ViewGraph,
  nodeRuns: Record<string, { status: string; error?: string; startedMs?: number }>,
  draftIds: string[],
) {
  if (summary.status !== "failed") return null;
  const step = failedStepOf(graph, nodeRuns);
  return {
    step,
    message: step?.error || summary.error || "The run stopped with an error.",
    inDraft: !!step && draftIds.includes(step.id),
  };
}

function RunFailure({ className }: { className?: string }) {
  const summary = useViewSummary();
  const graph = useViewGraph();
  const nodeRuns = useAllNodeRuns();
  const draftIds = useGraph(useShallow((s) => s.nodes.map((n) => n.id)));
  const failure = runFailureOf(summary, graph, nodeRuns, draftIds);
  if (!failure) return null;
  const { step, message, inDraft } = failure;
  return (
    <RunFailureView
      step={step?.name ?? null}
      message={message}
      className={className}
      onShowStep={step?.exists ? () => usePreview.getState().select(step.id) : undefined}
      onEditStep={step && inDraft ? () => editStep(step.id) : undefined}
    />
  );
}

/** The run panel: what the workflow's Display nodes show, live. */
export function Outputs() {
  const graph = useViewGraph();
  const displays = useMemo(() => displaysOf(graph), [graph]);
  const busy = useBundles((s) => s.busy);

  if (displays.length === 0) {
    return (
      <div className="flex h-full flex-col">
        <RunInputsNotice className="mx-4 mt-4" />
        <RunOutcomeNotice className="mx-4 mt-3" />
        <RunFailure className="mx-4 mt-3" />
        <OutputsEmptyView
          emptyWorkflow={graph.nodes.length === 0}
          busy={busy}
          onOpenEditor={() => useApp.getState().setMode("editor")}
          onTrySample={() => void useBundles.getState().useSampleWorkflow()}
        />
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-3 p-4">
      <RunInputsNotice />
      <RunOutcomeNotice />
      <RunFailure />
      {displays.map(({ node, source }) => (
        <DisplayCard key={node.id} node={node} source={source} />
      ))}
    </div>
  );
}

const DisplayCard = memo(function DisplayCard({ node, source }: { node: WireNode; source: string | null }) {
  const run = useNodeRun(node.id);
  const upstream = useNodeRun(source ?? "");
  const display = run?.status === "done" ? (run.outputs?.display as DisplayValue | undefined) : undefined;
  const configTitle = (node.config as Record<string, JsonValue> | null)?.title;
  const title =
    display?.title ?? (typeof configTitle === "string" && configTitle.trim() ? configTitle : undefined) ?? node.label ?? "Result";
  // While the value is on its way, show what the node before it streams.
  const streaming = !display && upstream?.tokens ? upstream.tokens : null;
  const live = upstream?.status === "running";
  const failed = run?.status === "failed" ? run.error : null;
  // The failure banner above already says why the step before failed (#367).
  const upstreamFailed = !failed && upstream?.status === "failed";
  const state = display ? "done" : failed || upstreamFailed ? "failed" : streaming || live || run?.status === "running" ? "running" : run?.status;

  return (
    <article className="display-card pop-in" data-state={state} onClick={() => usePreview.getState().select(node.id)}>
      <header className="display-card-head">
        <span className="run-mark" data-status={state ?? "idle"} />
        <span className="min-w-0 flex-1 truncate font-medium">{String(title)}</span>
        {display && <CopyButton text={asText(display.value ?? null)} title="Copy value" />}
      </header>
      <div className="display-card-body">
        {display ? (
          <DisplayBody value={display.value ?? null} format={display.format} title={String(title)} />
        ) : failed ? (
          <RunError message={failed} />
        ) : upstreamFailed ? (
          <p className="text-[12px] text-muted" data-display-upstream-failed>Nothing to show: the step before it failed.</p>
        ) : streaming ? (
          <StreamingText text={streaming} live={live} />
        ) : (
          <Placeholder status={run?.status} />
        )}
      </div>
    </article>
  );
});

function Placeholder({ status }: { status: string | undefined }) {
  if (status === "skipped") return <p className="text-subtle">Skipped: this branch didn't run.</p>;
  if (status === "cancelled") return <p className="text-subtle">Cancelled.</p>;
  if (status === "queued" || status === "running")
    return (
      <div className="flex flex-col gap-2" aria-label="Waiting for a value">
        <span className="skeleton w-[72%]" />
        <span className="skeleton w-[48%]" />
      </div>
    );
  return <p className="text-subtle">Run the workflow to see this.</p>;
}

const asText = (v: JsonValue) => (typeof v === "string" ? v : JSON.stringify(v, null, 2));

function DisplayBody({ value, format, title }: { value: JsonValue; format?: string; title: string }) {
  if (format === "table") return <DataTable value={value} title={title} />;
  if (format === "markdown" && typeof value === "string") return <Markdown text={value} className="display-text" />;
  if (typeof value === "string" && format !== "json") return <div className="display-text">{value}</div>;
  return (
    <pre className="display-json">
      <Json value={value} />
    </pre>
  );
}

/** Tokens as they arrive; stays scrolled to the end unless scrolled up. */
function StreamingText({ text, live }: { text: string; live: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);
  useEffect(() => {
    const el = ref.current;
    if (el && pinned.current) el.scrollTop = el.scrollHeight;
  }, [text]);
  return (
    <div
      ref={ref}
      className="display-text display-stream"
      onScroll={(e) => {
        const el = e.currentTarget;
        pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
      }}
    >
      {text}
      {live && <span className="stream-caret" />}
    </div>
  );
}
