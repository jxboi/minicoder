import { memo, useEffect, useId, useState } from "react";
import { CircleAlert, FlaskConical, Play, Trash2 } from "lucide-react";
import clsx from "clsx";
import type { AssertionResult, CaseDraft, CaseResult, TestCase } from "../lib/types";
import { api, transport } from "../lib/ipc";
import { testSnapshot, useTests } from "../store/tests";
import { useGraph } from "../store/graph";
import { useWorkflows } from "../store/workflows";
import { expectationText, portName, useNodeLabel, valueText } from "./SaveTest";

/** Saved tests for the open workflow: run them against the draft (nothing
 * is saved to History) and see what failed, and where. */
export function Tests() {
  const workflowId = useWorkflows((s) => s.currentId);
  const tests = useTests((s) => (workflowId ? s.byWorkflow[workflowId] : undefined));
  const report = useTests((s) => (workflowId ? s.reports[workflowId] : undefined));
  const running = useTests((s) => (workflowId ? !!s.running[workflowId] : false));
  const stale = useGraph((s) => !!report && testSnapshot(s.toWire()) !== report.snapshot);

  useEffect(() => {
    if (workflowId) void useTests.getState().load(workflowId);
  }, [workflowId]);

  if (!workflowId || !tests?.length) return null;
  const results = new Map(stale ? [] : report?.cases.map((c) => [c.testId, c]));
  const failed = tests.filter((t) => results.get(t.id) && !results.get(t.id)!.passed).length;
  const passed = tests.filter((t) => results.get(t.id)?.passed).length;
  return (
    <section className="flex max-h-[46%] shrink-0 flex-col border-t border-line" aria-label="Tests">
      <div className="flex h-10 shrink-0 items-center gap-2 px-4">
        <h3 className="section-title !mb-0 flex-1">
          Tests <span className="ml-1 tabular-nums text-subtle">{tests.length}</span>
          {report && (
            <span role="status" className={clsx("ml-2 font-normal", stale ? "text-muted" : failed ? "text-[var(--danger)]" : "text-[var(--ok)]")}>
              {stale ? "Results out of date" : failed ? `${failed} failed` : `${passed} passed`}
            </span>
          )}
        </h3>
        <button
          className="history-action"
          data-primary
          disabled={running}
          onClick={() => void useTests.getState().run(workflowId)}
          title="Run every saved test against the draft. Nothing is saved to History."
        >
          {running ? <span className="run-mark" data-status="running" /> : <Play size={11} />}
          {running ? "Running…" : "Run tests"}
        </button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
        {tests.map((t) => (
          <TestRow key={t.id} test={t} result={results.get(t.id)} workflowId={workflowId} running={running} />
        ))}
      </div>
    </section>
  );
}

const TestRow = memo(function TestRow({
  test,
  result,
  workflowId,
  running,
}: {
  test: TestCase;
  result: CaseResult | undefined;
  workflowId: string;
  running: boolean;
}) {
  const label = useNodeLabel();
  const [open, setOpen] = useState<boolean | null>(null);
  const detailId = useId();
  const failing = result && !result.passed;
  const mark = running ? "running" : !result ? "queued" : result.passed ? "done" : "failed";
  const show = open ?? !!failing;
  return (
    <div className={clsx("test-row", failing && "is-failing")}>
      <div className="history-row">
        <button
          type="button"
          className="flex min-w-0 flex-1 items-start gap-2 rounded text-left focus-visible:ring-2 focus-visible:ring-accent"
          aria-expanded={show}
          aria-controls={detailId}
          onClick={() => setOpen(!show)}
          title={test.redacted.length ? `Redacted: ${test.redacted.join(", ")}` : undefined}
        >
          <span className="grid size-4 shrink-0 place-items-center">
            <span className="run-mark" data-status={mark} />
          </span>
          <span className="block min-w-0 flex-1">
            <span className="block truncate font-medium">{test.name}</span>
            <span className="block truncate text-[11px] text-subtle">
              {result
                ? result.passed
                  ? `Passed · ${test.expectations.length} check${test.expectations.length === 1 ? "" : "s"}`
                  : result.error
                    ? "Couldn't run"
                    : `${result.assertions.filter((a) => !a.passed).length} of ${result.assertions.length} checks failed`
                : `Starts at “${label(test.triggerNode)}” · ${test.expectations.length} check${test.expectations.length === 1 ? "" : "s"}`}
            </span>
            {test.deletedNodes.length > 0 && (
              <span className="test-warning" title="Update or delete this test">
                <CircleAlert size={11} /> Names deleted node{test.deletedNodes.length === 1 ? "" : "s"}:{" "}
                {test.deletedNodes.join(", ")}
              </span>
            )}
          </span>
        </button>
        <div className="history-tools">
          <button
            title="Run this test"
            disabled={running}
            onClick={() => {
              void useTests.getState().run(workflowId, [test.id]);
            }}
          >
            <Play size={11} />
          </button>
          <button
            title="Delete this test"
            onClick={() => {
              if (window.confirm(`Delete the test “${test.name}”?`)) void useTests.getState().remove(workflowId, test.id);
            }}
          >
            <Trash2 size={11} />
          </button>
        </div>
      </div>
      <div id={detailId} className="test-detail" hidden={!show}>
        {show && (
          <>
            {result?.error && <div className="test-error">{result.error}</div>}
            {result
              ? result.assertions.map((a, i) => <Assertion key={i} a={a} />)
              : test.expectations.map((e, i) => (
                  <div key={i} className="test-assert">
                    <span className="truncate">{expectationText(e, label)}</span>
                  </div>
                ))}
          </>
        )}
      </div>
    </div>
  );
});

function Assertion({ a }: { a: AssertionResult }) {
  if (a.passed)
    return (
      <div className="test-assert" data-ok>
        <span className="truncate">{a.message}</span>
      </div>
    );
  const branch = a.expectation.kind === "branch";
  return (
    <div className="test-assert" data-failed>
      <div className="flex items-center gap-1.5">
        {a.nodeDeleted && <span className="test-chip">deleted node</span>}
        <span className="font-medium">{a.nodeLabel}</span>
      </div>
      <div className="text-muted">{a.message}</div>
      {!a.nodeDeleted && (
        <dl className="test-diff">
          <dt>Expected</dt>
          <dd>{branch ? portName(String(a.expected)) : valueText(a.expected)}</dd>
          <dt>Actual</dt>
          <dd>
            {a.actual === null ? "didn't run" : branch ? portName(String(a.actual)) : valueText(a.actual)}
          </dd>
        </dl>
      )}
    </div>
  );
}

/** Read the selected run once. Capture only prepares the review; Save test persists it. */
export function ReviewTestAction({ runId }: { runId: string }) {
  const [review, setReview] = useState<CaseDraft | string | null>(null);
  useEffect(() => {
    if (transport === "simulator") return;
    let active = true;
    api.captureTest(runId).then(
      (draft) => { if (active) setReview(draft); },
      (error) => { if (active) setReview(String(error)); },
    );
    return () => { active = false; };
  }, [runId]);
  if (transport === "simulator") return <span className="text-subtle">Save tests in the desktop app or with the server.</span>;
  if (typeof review === "string") return <span className="text-subtle">{review}</span>;
  if (!review) return null;
  return <button className="btn h-7" onClick={() => useTests.setState({ draft: review })}><FlaskConical size={11} /> Save as test</button>;
}

/** Save as test, for a History run: an icon (`label` unset) or a button. */
export function SaveTestButton({ runId, className, label }: { runId: string; className?: string; label?: string }) {
  const capturing = useTests((s) => s.capturing === runId);
  return (
    <button
      className={className}
      title="Save as test: keep this run's input and what it did, to check the draft against later"
      disabled={capturing}
      onClick={(e) => {
        e.stopPropagation();
        void useTests.getState().capture(runId);
      }}
    >
      <FlaskConical size={11} />
      {label}
    </button>
  );
}
