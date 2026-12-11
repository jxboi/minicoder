import { createContext, useContext, useEffect, useRef, useState } from "react";
import { Check, ChevronDown, ChevronRight, CloudUpload, Copy, Eye, FlaskConical, Pause, Pencil, Play, RotateCcw, Tag, Wrench, X } from "lucide-react";
import clsx from "clsx";
import { formatDuration } from "../canvas/FlowNode";
import { addTriggerBesideManual } from "../canvas/commands";
import { relativeTime } from "../preview/History";
import type { Binding, JsonValue, LabelProposal, LinkTest, PublishCheck, PublishedWebhook, RevisionChanges, RoutineRun, RoutineStatus, RunnerStatus } from "../lib/types";
import { openRun, usePreview } from "../store/preview";
import { Markdown } from "../preview/Markdown";
import { SaveTestButton } from "../preview/Tests";
import { routineHealth, useRoutines } from "../store/routines";
import { untilText, whenText } from "../store/triggers";
import { useWorkflows } from "../store/workflows";
import { pinNode, rememberSavedResultInputs, useGraph } from "../store/graph";
import { useApp } from "../store/app";
import { api } from "../lib/ipc";
import { errorMessage } from "../lib/errors";
import { useTests } from "../store/tests";
import { modalOpen } from "../lib/modal";
import { toast } from "../store/toast";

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
  const testing = useRoutines((s) => (id ? s.testing[id] : undefined));
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  usePoll(id, open);
  useEffect(() => {
    if (!open || !id) return;
    void useWorkflows.getState().flush().then((ok) => {
      if (ok) void useRoutines.getState().load(id, true);
    });
  }, [open, id]);
  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => !root.current?.contains(e.target as Node) && setOpen(false);
    window.addEventListener("mousedown", close);
    // Escape closes the panel wherever focus is. In the native macOS
    // webview a mouse click doesn't focus the toolbar button, so a key
    // handler on the panel's wrapper never heard it (#88).
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented || modalOpen()) return;
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
      trigger.current?.focus();
    };
    window.addEventListener("keydown", escape, true);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", escape, true);
    };
  }, [open]);

  if (!id) return null;
  const health = routineHealth(status);
  const published = !!status?.revision;
  return (
    <div ref={root} className="relative">
      <button
        ref={trigger}
        className="routine-button"
        aria-expanded={open}
        aria-haspopup="dialog"
        data-health={health}
        data-open={open || undefined}
        onClick={(e) => { e.currentTarget.focus(); setOpen((v) => !v); }}
        title={published ? "Live status and History of this routine" : "Publish: keep this workflow running in the background"}
      >
        {published ? <span className="trigger-dot" data-health={dotHealth(health)} /> : <CloudUpload size={13} />}
        {busy === "publish" ? (testing ? "Testing…" : "Publishing…") : HEALTH_LABEL[health]}
        {published && <span className="routine-rev">r{status!.revision!.number}</span>}
        {status?.unpublishedEdits && <span className="routine-edits" title="The draft has edits that aren't published" />}
        <ChevronDown size={12} className={clsx("text-subtle transition-transform", open && "rotate-180")} />
      </button>
      {open && (
        <ClosePanel.Provider value={() => setOpen(false)}>
          <RoutinePanel workflowId={id} status={status} />
        </ClosePanel.Provider>
      )}
    </div>
  );
}

const dotHealth = (h: ReturnType<typeof routineHealth>) =>
  h === "live" ? "active" : h === "offline" ? "error" : "off";

/** Closes the Routine popover, e.g. once Review failed test has opened Preview. */
const ClosePanel = createContext<() => void>(() => {});

function RoutinePanel({ workflowId, status }: { workflowId: string; status: RoutineStatus | undefined }) {
  // The last tab stays chosen when the popover closes and reopens (#329).
  const tab = useRoutines((s) => s.panelTab[workflowId] ?? "live");
  const setTab = (t: "live" | "history") => useRoutines.getState().setPanelTab(workflowId, t);
  const close = useContext(ClosePanel);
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
        <>
          <History workflowId={workflowId} runs={history ?? []} />
          <div className="flex justify-end border-t border-line px-3 py-2">
            <button
              type="button"
              className="routine-rerun"
              onClick={() => {
                useRoutines.getState().setDocked(workflowId);
                close();
              }}
              data-open-published-history
            >
              Open published history
            </button>
          </div>
        </>
      )}
    </div>
  );
}

/** Published History docked beside the canvas or Preview: it stays open
 * while you switch between them and open its runs (#329). */
export function RoutineHistoryDock() {
  const docked = useRoutines((s) => s.docked);
  const current = useWorkflows((s) => s.currentId);
  const workflowId = docked && docked === current ? docked : null;
  const runs = useRoutines((s) => (workflowId ? s.history[workflowId] : undefined));
  usePoll(workflowId, !!workflowId);
  if (!workflowId) return null;
  return (
    <aside className="routine-dock" aria-label="Published history" data-routine-dock>
      <div className="flex h-10 shrink-0 items-center gap-2 border-b border-line px-3">
        <span className="font-medium">Published history</span>
        {runs?.length ? <span className="tabular-nums text-subtle">{runs.length}</span> : null}
        <span className="flex-1" />
        <button
          type="button"
          className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text"
          aria-label="Close published history"
          title="Close"
          onClick={() => useRoutines.getState().setDocked(null)}
        >
          <X size={13} />
        </button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {runs ? <History workflowId={workflowId} runs={runs} docked /> : <p className="px-3 py-3 text-[12px] text-muted">Loading…</p>}
      </div>
    </aside>
  );
}

/** What a revision may reach outside Minicoder, fixed when it's published:
 * the service, what in it, with which connection, and whether it's
 * read-only, a model budget, or labels the author approves. */
function Bindings({ bindings, label }: { bindings: Binding[]; label: string }) {
  if (bindings.length === 0) return null;
  return (
    <div className="routine-bindings">
      <span className="routine-label">{label}</span>
      {bindings.map((b) => (
        <div
          key={`${b.node}:${b.service}`}
          className="routine-binding"
          title={
            b.permission === "read"
              ? `“${b.label}” reads ${b.resource} on ${b.service}; a run's input can't change which.`
              : b.permission === "labels"
                ? `“${b.label}” may add a label to an issue in ${b.resource}, only one you approve, after rechecking the issue.`
                : `“${b.label}” asks ${b.resource}, ${b.permission}; past that it's skipped and the list still goes out.`
          }
        >
          {b.permission === "labels" ? (
            <Pencil size={12} className="shrink-0 text-subtle" />
          ) : (
            <Eye size={12} className="shrink-0 text-subtle" />
          )}
          <span className="min-w-0 truncate">
            {b.service} <span className="routine-binding-resource">{b.resource}</span>
          </span>
          <span className="routine-binding-meta">
            {b.permission === "read" || b.permission === "labels" ? "connection" : "via"} <code>{b.connection}</code> ·{" "}
            <span data-permission={b.permission}>
              {b.permission === "read" ? "read only" : b.permission === "labels" ? "adds labels you approve" : b.permission}
            </span>
          </span>
        </div>
      ))}
    </div>
  );
}

/** Not published yet: what Publish does, and what stops it. */
function Unpublished({ workflowId, status }: { workflowId: string; status: RoutineStatus }) {
  const busy = useRoutines((s) => s.busy[workflowId]);
  const check = useRoutines((s) => s.checks[workflowId]);
  const testing = useRoutines((s) => s.testing[workflowId]);
  const blocked = status.problems.length > 0;
  const noTrigger = status.problems.some(isNoTriggerProblem);
  const savedResults = status.problems.filter(isSavedResultProblem);
  const otherProblems = status.problems.filter((p) => !isNoTriggerProblem(p) && !isSavedResultProblem(p));
  return (
    <div className="flex flex-col gap-2.5 px-3 pb-3">
      <p className="text-[12px] leading-relaxed text-muted">
        Publishing saves this draft as a revision that the background runner keeps running, on its schedule or as its webhook is
        called, even with Minicoder closed. Later edits stay a draft until you publish again; Preview always runs the draft.
      </p>
      <Bindings bindings={status.draftBindings} label="Publishing binds it to" />
      {noTrigger && <ChooseTrigger />}
      {savedResults.length > 0 && <ClearSavedResults workflowId={workflowId} problems={savedResults} />}
      {otherProblems.length > 0 && (
        <ul className="routine-problems">
          {otherProblems.map((p) => (
            <li key={p}>{p}</li>
          ))}
        </ul>
      )}
      <RunnerRow runner={status.runner} workflowId={workflowId} />
      <PublishProgress workflowId={workflowId} />
      {check && !testing ? (
        <CheckResult workflowId={workflowId} check={check} status={status} />
      ) : (
        <button
          className="routine-primary"
          disabled={blocked || !!busy}
          onClick={() => void useRoutines.getState().publish(workflowId)}
          title={blocked ? "Fix what's listed first" : "Publish the draft as revision 1"}
        >
          <CloudUpload size={13} />
          {busy === "publish" ? "Publishing…" : "Publish"}
        </button>
      )}
    </div>
  );
}

/** The backend's problem for a workflow nothing starts but Run (#323). */
export function isNoTriggerProblem(problem: string): boolean {
  return /^It has no Schedule, Webhook, Form/.test(problem);
}

/** The backend's problem for a step reusing a saved result (#306). */
export function isSavedResultProblem(problem: string): boolean {
  return / uses a saved result instead of running\./.test(problem);
}

/** Steps that reuse a saved result can't be published: they'd never run.
 * One action runs them all for real again, in the draft (#306). */
function ClearSavedResults({ workflowId, problems }: { workflowId: string; problems: string[] }) {
  const nodes = useGraph((s) => s.nodes);
  const pinned = nodes.filter((n) => n.data.pinned);
  return (
    <div className="flex flex-col gap-2 rounded-md border border-[var(--warning,#d97706)] p-2.5" data-saved-results-block>
      <p className="text-[12px] leading-relaxed text-text">
        {problems.length === 1 ? "1 step uses" : `${problems.length} steps use`} a saved result instead of running. A published
        routine would never run {problems.length === 1 ? "it" : "them"}, so run {problems.length === 1 ? "it" : "them"} for real
        before publishing.
      </p>
      <ul className="routine-problems">
        {problems.map((p) => (
          <li key={p}>{p.split(" uses a saved result")[0]}</li>
        ))}
      </ul>
      <button
        type="button"
        className="btn self-start"
        disabled={pinned.length === 0}
        data-clear-saved-results
        onClick={async () => {
          for (const n of pinned) {
            pinNode(n.id, null);
            rememberSavedResultInputs(workflowId, n.id, undefined);
          }
          if (await useWorkflows.getState().flush()) void useRoutines.getState().load(workflowId, true);
        }}
      >
        Run {problems.length === 1 ? "it" : "them"} for real again
      </button>
    </div>
  );
}

/** The ways a manual-only workflow can start on its own, in plain words (#323). */
export const TRIGGER_CHOICES: { kind: string; label: string; hint: string }[] = [
  { kind: "trigger.schedule", label: "At a set time", hint: "Every day, hour or week" },
  { kind: "trigger.form", label: "When someone submits a form", hint: "A page people fill in" },
  { kind: "trigger.webhook", label: "When another app calls it", hint: "A link other apps send data to" },
];

/** In place of the no-trigger problem: what Run-only means and what can start
 * it instead. A choice adds that trigger to the draft and opens it in the
 * editor; nothing is published or turned on (#323). */
function ChooseTrigger() {
  const close = useContext(ClosePanel);
  return (
    <div className="flex flex-col gap-2 rounded-md border border-line p-2.5" data-choose-trigger>
      <p className="text-[12px] leading-relaxed text-text">
        This workflow only runs when you click Run. To run it automatically, choose what starts it.
      </p>
      <div className="flex flex-col gap-1">
        {TRIGGER_CHOICES.map((c) => (
          <button
            key={c.kind}
            type="button"
            className="btn h-auto justify-start py-1.5 text-left"
            data-trigger-choice={c.kind}
            onClick={() => {
              useApp.getState().setMode("editor");
              addTriggerBesideManual(c.kind);
              close();
              toast(`Added ${c.label.toLowerCase()}: connect it to the step it should start`);
            }}
          >
            <span className="flex flex-col">
              <span className="text-[12.5px]">{c.label}</span>
              <span className="text-[11px] text-subtle">{c.hint}</span>
            </span>
          </button>
        ))}
      </div>
      <p className="text-[11px] text-subtle">
        This adds the start to your draft and opens its settings. Connect it to the first step, then publish. Nothing is published
        or turned on for you.
      </p>
    </div>
  );
}

/** While Publish runs the saved tests: how many, against the draft. */
function PublishProgress({ workflowId }: { workflowId: string }) {
  const testing = useRoutines((s) => s.testing[workflowId]);
  if (!testing) return null;
  return (
    <div className="routine-progress" role="status">
      <FlaskConical size={12} />
      <span>
        Running {testing} saved test{testing === 1 ? "" : "s"} against the draft… it publishes only if they pass.
      </span>
      <span className="routine-progress-bar" />
    </div>
  );
}

/** **Review failed test**: open Preview's Tests with this check's results and
 * the named test expanded (expected vs actual). Publishing still needs an explicit retry (#257). */
export function reviewFailedTest(workflowId: string, report: PublishCheck["report"], testId: string) {
  useApp.getState().setMode("preview");
  void useTests.getState().reviewFailed(workflowId, report, testId);
}

/** A publish that its saved tests stopped (Phase 7): which test failed,
 * or what changed while they ran, and a retry. */
function CheckResult({ workflowId, check, status }: { workflowId: string; check: PublishCheck; status: RoutineStatus }) {
  const busy = useRoutines((s) => s.busy[workflowId]);
  const testing = useRoutines((s) => s.testing[workflowId]);
  const closePanel = useContext(ClosePanel);
  const { report } = check;
  const total = report.cases.length;
  const title =
    check.outcome === "failed"
      ? `Not published: ${report.failed} of ${total} saved test${total === 1 ? "" : "s"} failed`
      : check.draftChanged && check.testsChanged
        ? "Not published: the draft and its tests changed"
        : check.testsChanged
          ? "Not published: the tests changed"
          : "Not published: the draft changed";
  const active = status.revision ? `Revision ${status.revision.number} stays active.` : "Nothing is published yet.";
  return (
    <div className="routine-check" data-outcome={check.outcome} role="alert">
      <div className="routine-check-head">
        <span>{title}</span>
        <button title="Dismiss" aria-label="Dismiss" onClick={() => useRoutines.getState().dismissCheck(workflowId)}>
          <X size={12} />
        </button>
      </div>
      {check.outcome === "failed" ? (
        <ul>
          {report.cases
            .filter((c) => !c.passed)
            .map((c) => (
              <li key={c.testId}>
                <span className="flex items-center gap-2">
                  <span className="font-medium">{c.name}</span>
                  <button
                    type="button"
                    className="ml-auto text-[11.5px] underline hover:text-text"
                    onClick={() => {
                      reviewFailedTest(workflowId, report, c.testId);
                      closePanel();
                    }}
                    data-review-failed-test={c.testId}
                  >
                    Review failed test
                  </button>
                </span>
                {c.error && <span className="routine-check-why">{c.error}</span>}
                {c.assertions
                  .filter((a) => !a.passed)
                  .map((a, i) => (
                    <span key={i} className="routine-check-why">
                      {a.message}
                    </span>
                  ))}
              </li>
            ))}
        </ul>
      ) : (
        <p>
          {check.draftChanged && check.testsChanged
            ? "The draft and its saved tests were edited while the tests ran"
            : check.testsChanged
              ? "A saved test was added, edited or deleted while the tests ran"
              : "The draft was saved again while its tests ran"}
          , so what passed isn't what's there now{report.cases.length ? ` (${report.passed} passed on the earlier version)` : ""}.
        </p>
      )}
      <p className="text-subtle">
        {active}{" "}
        {check.outcome === "failed"
          ? "Fix the draft, or review the failed test and edit its expectation in place if the new behavior is right, then try again."
          : "Check again to test what's there now."}
      </p>
      <button
        className="routine-primary"
        disabled={!!busy || status.problems.length > 0}
        onClick={() => void useRoutines.getState().publish(workflowId)}
      >
        <RotateCcw size={12} />
        {busy === "publish" ? (testing ? "Running tests…" : "Publishing…") : check.outcome === "failed" ? "Run tests and publish" : "Check again and publish"}
      </button>
    </div>
  );
}

export function isLoopbackUrl(url: string): boolean {
  try {
    const host = new URL(url).hostname.toLowerCase();
    return host === "127.0.0.1" || host === "localhost" || host === "::1" || host === "[::1]";
  } catch {
    return false;
  }
}

/** Live Form trigger links, marking loopback URLs as local-only with a sharing next step (#217). */
/** **Test link** for one published Form link: reads the page, never submits (#259). */
function FormLinkTest({ url, onTest }: { url: string; onTest: (url: string) => Promise<LinkTest> }) {
  const [result, setResult] = useState<LinkTest | null>(null);
  const [testing, setTesting] = useState(false);
  return (
    <>
      <button
        type="button"
        className="routine-quiet shrink-0 whitespace-nowrap"
        disabled={testing}
        title="Check that this exact link serves the published form and takes answers. Nothing is submitted."
        data-test-form-link
        onClick={async () => {
          setResult(null);
          setTesting(true);
          try {
            setResult(await onTest(url));
          } catch (e) {
            setResult({ ok: false, status: null, message: errorMessage(e) });
          } finally {
            setTesting(false);
          }
        }}
      >
        {testing ? "Testing…" : "Test link"}
      </button>
      {result && (
        <p className={clsx("basis-full text-[11.5px]", result.ok ? "text-muted" : "text-[var(--danger)]")} role="status" data-form-link-test={result.ok ? "ok" : "failed"}>
          {result.ok && <Check size={11} className="mr-1 inline" />}
          {result.message}
        </p>
      )}
    </>
  );
}

export function LiveFormLinksView({
  forms,
  paused,
  onOpenMiniApps,
  onTestLink,
}: {
  forms: string[];
  paused: boolean;
  onOpenMiniApps?: () => void;
  /** **Test link**: checks a link without submitting (#259). */
  onTestLink?: (url: string) => Promise<LinkTest>;
}) {
  if (!forms.length) return null;
  const hasLoopback = forms.some(isLoopbackUrl);
  return (
    <>
      {forms.map((url) => {
        const local = isLoopbackUrl(url);
        return (
          <div key={url} className="routine-line" data-form-link>
            <span className="text-muted">Form</span>
            <span className="flex min-w-0 flex-wrap items-center gap-1.5">
              <a
                className="min-w-0 truncate font-mono text-[11.5px] underline decoration-dotted"
                href={url}
                target="_blank"
                rel="noreferrer"
                title={paused ? "Paused: the page says it isn't taking answers" : "Served by the runner, with the editor closed too"}
              >
                {url}
              </a>
              <button
                type="button"
                className="routine-quiet shrink-0"
                title="Copy the form link"
                onClick={() =>
                  void navigator.clipboard?.writeText(url).then(
                    () => toast(local ? "Copied the form link — works on this computer only" : "Copied the form link"),
                    () => toast("Couldn't copy the form link"),
                  )
                }
              >
                <Copy size={11} />
              </button>
              {local && (
                <span className="routine-rev shrink-0 whitespace-nowrap" data-local-only-badge>
                  This computer only
                </span>
              )}
              {onTestLink && <FormLinkTest url={url} onTest={onTestLink} />}
            </span>
          </div>
        );
      })}
      {hasLoopback && (
        <p className="text-[11px] leading-relaxed text-subtle" data-form-local-note>
          Sending a <code className="font-mono">127.0.0.1</code> link to someone else won&apos;t work — it opens their own device, not
          yours. To share a form with guests, put a tunnel in front of this address or use a{" "}
          {onOpenMiniApps ? (
            <button type="button" className="underline hover:text-text" onClick={onOpenMiniApps}>
              Mini app
            </button>
          ) : (
            "Mini app"
          )}
          .
        </p>
      )}
    </>
  );
}

export function webhookSampleCurl(w: PublishedWebhook): string {
  const method = w.method === "ANY" ? "POST" : w.method;
  const lines = [`curl -X ${method} '${w.url}'`];
  if (w.hasSecret) lines.push("  -H 'x-webhook-secret: <your-secret>'");
  if (w.deliveryIdHeader) lines.push(`  -H '${w.deliveryIdHeader}: <unique-id>'`);
  if (method !== "GET") {
    lines.push("  -H 'content-type: application/json'");
    lines.push(`  -d '${w.sampleBody || '{"hello": "world"}'}'`);
  }
  return lines.join(" \\\n");
}

/** Live Webhook trigger endpoints, matching LiveFormLinksView without exposing secrets (#237). */
export function LiveWebhookLinksView({
  webhooks,
  paused,
  online,
}: {
  webhooks: PublishedWebhook[];
  paused: boolean;
  online: boolean;
}) {
  if (!webhooks.length) return null;
  const hasLoopback = webhooks.some((w) => isLoopbackUrl(w.url));
  const copyText = (text: string, message: string, failMessage: string) => {
    void navigator.clipboard?.writeText(text).then(
      () => toast(message),
      () => toast(failMessage),
    );
  };

  return (
    <div className="flex flex-col gap-1.5 pt-0.5" data-live-webhooks>
      {webhooks.map((w) => {
        const local = isLoopbackUrl(w.url);
        const sampleMethod = w.method === "ANY" ? "POST" : w.method;
        const curl = webhookSampleCurl(w);
        return (
          <div key={w.node} className="flex flex-col gap-1.5 rounded-md border border-line bg-bg px-2.5 py-2" data-webhook-endpoint={w.node}>
            <div className="flex min-w-0 items-center gap-1.5 text-[12px]">
              <span className="rounded bg-hover px-1.5 py-px font-mono text-[10.5px] font-semibold text-text">
                {w.method}
              </span>
              <span className="min-w-0 flex-1 truncate font-medium" title={w.label}>
                {w.label}
              </span>
              {local && (
                <span className="routine-rev shrink-0 whitespace-nowrap" data-local-only-badge>
                  This computer only
                </span>
              )}
            </div>
            <div className="flex min-w-0 items-center gap-1.5">
              <code
                className="min-w-0 flex-1 truncate rounded bg-surface px-1.5 py-0.5 font-mono text-[11px] text-text"
                title={paused ? "Paused: requests are refused until resumed" : w.url}
              >
                {w.url}
              </code>
              <button
                type="button"
                className="routine-quiet shrink-0 whitespace-nowrap"
                title="Copy the webhook URL"
                onClick={() =>
                  copyText(
                    w.url,
                    local ? "Copied the webhook URL — works on this computer only" : "Copied the webhook URL",
                    "Couldn't copy the webhook URL",
                  )
                }
                data-copy-webhook-url
              >
                <Copy size={11} /> Copy URL
              </button>
            </div>
            {paused && (
              <p
                className="flex items-center gap-1.5 text-[11.5px] text-[var(--warn)]"
                role="status"
                title="While paused, requests are refused: HTTP 503, or no answer when no other published routine keeps the runner listening."
                data-webhook-paused-note
              >
                <Pause size={11} className="shrink-0" />
                This link isn't accepting requests. Resume the workflow to turn it back on.
              </p>
            )}
            {w.hasSecret && (
              <p className="text-[11px] text-subtle" data-webhook-secret-note>
                Requests need the secret header; the secret stays hidden here.
              </p>
            )}
            <details className="webhook-test" data-webhook-test>
              <summary className="webhook-test-summary flex cursor-pointer list-none items-center gap-1 text-[11px] text-subtle hover:text-text">
                <ChevronRight size={12} className="webhook-test-chevron shrink-0" aria-hidden />
                Show test request
              </summary>
              <div className="mt-1.5 flex flex-col gap-1">
                <div className="flex items-center justify-between gap-2 text-[11px] text-subtle">
                  <span>Run it in a terminal. Nothing is sent from here.</span>
                  <button
                    type="button"
                    className="routine-quiet shrink-0 whitespace-nowrap"
                    title={`Copy sample ${sampleMethod} curl command`}
                    onClick={() => copyText(curl, `Copied sample ${sampleMethod} command`, "Couldn't copy sample request")}
                    data-copy-webhook-sample
                  >
                    <Copy size={11} /> Copy sample {sampleMethod}
                  </button>
                </div>
                <pre className="overflow-x-auto rounded bg-surface px-2 py-1.5 font-mono text-[10.5px] leading-snug text-muted" data-webhook-sample>
                  {curl}
                </pre>
              </div>
            </details>
            {!online && !paused && (
              <p className="text-[11px] text-subtle">Runner offline: start or repair the runner to receive requests.</p>
            )}
          </div>
        );
      })}
      {hasLoopback && (
        <p className="text-[11px] leading-relaxed text-subtle" data-webhook-local-note>
          Loopback <code className="font-mono">127.0.0.1</code> endpoints work on this computer only.
        </p>
      )}
    </div>
  );
}

const CHANGE_KIND_LABEL: Record<string, string> = {
  trigger: "Trigger",
  step: "Step",
  output: "Output",
  connection: "Connection",
  wiring: "Wiring",
};

const CHANGE_VERB: Record<string, string> = {
  added: "Added",
  removed: "Removed",
  changed: "Changed",
};

/** Summarizes differences between the active revision and the draft before republishing (#245). */
export function LiveUnpublishedChangesView({
  nextRevision,
  changes,
  busy,
  canPublish,
  onPublish,
  defaultOpen = false,
}: {
  nextRevision: number;
  changes?: RevisionChanges;
  busy: boolean;
  canPublish: boolean;
  onPublish: () => void;
  defaultOpen?: boolean;
}) {
  const [open, setOpen] = useState(defaultOpen);
  const count = changes?.items.length ?? 0;
  const summaryLabel = changes?.layoutOnly
    ? "Layout moved"
    : count > 0
      ? `${count} change${count === 1 ? "" : "s"}`
      : null;

  return (
    <div className="flex flex-col gap-1.5">
      <div className="routine-note flex-wrap gap-y-1.5" data-tone="edits">
        <span className="min-w-0 flex-1">
          The draft has edits that aren&apos;t published{summaryLabel ? ` (${summaryLabel})` : ""}.
        </span>
        {changes && (
          <button
            type="button"
            aria-expanded={open}
            onClick={() => setOpen((v) => !v)}
            data-review-changes
          >
            {open ? "Hide changes" : "Review changes"}
          </button>
        )}
        <button disabled={busy || !canPublish} onClick={onPublish} data-publish-next>
          {busy ? "Publishing…" : `Publish r${nextRevision}`}
        </button>
      </div>
      {open && changes && (
        <div className="rounded-md border border-line bg-bg px-2.5 py-2 text-[11.5px]" data-review-changes-panel>
          {changes.layoutOnly || changes.items.length === 0 ? (
            <p className="text-muted">Only node positions moved on the canvas; no steps, triggers, connections, or outputs changed.</p>
          ) : (
            <ul className="flex flex-col gap-1.5">
              {changes.items.map((item, i) => (
                <li key={i} className="flex flex-col gap-0.5">
                  <div className="flex items-center gap-1.5">
                    <span className="routine-rev shrink-0">
                      {CHANGE_KIND_LABEL[item.kind] ?? item.kind}
                    </span>
                    <span className="text-[11px] font-medium text-muted">
                      {CHANGE_VERB[item.change] ?? item.change}
                    </span>
                    <span className="min-w-0 truncate font-medium text-text">{item.target}</span>
                  </div>
                  {item.details.length > 0 && (
                    <ul className="pl-2 text-[11px] text-muted">
                      {item.details.map((d, j) => (
                        <li key={j} className="break-words">
                          {d}
                        </li>
                      ))}
                    </ul>
                  )}
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}

/** What starts a live workflow that has no scheduled time (#268). */
export function liveStartText(status: Pick<RoutineStatus, "webhooks" | "forms">): string {
  const hooks = status.webhooks?.length ?? 0;
  const forms = status.forms?.length ?? 0;
  if (hooks && !forms) return `When ${hooks === 1 ? "this link receives" : "one of these links receives"} a request`;
  if (forms && !hooks) return `When a guest submits ${forms === 1 ? "its form" : "one of its forms"}`;
  if (forms && hooks) return `When a form is submitted or a link receives a request`;
  return "When its trigger fires";
}

function Live({ workflowId, status }: { workflowId: string; status: RoutineStatus }) {
  const now = useNow();
  const busy = useRoutines((s) => s.busy[workflowId]);
  const check = useRoutines((s) => s.checks[workflowId]);
  const testing = useRoutines((s) => s.testing[workflowId]);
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
        <Bindings bindings={rev.bindings} label="Bound to" />
        <PublishProgress workflowId={workflowId} />
        {testing ? null : check ? (
          <CheckResult workflowId={workflowId} check={check} status={status} />
        ) : status.unpublishedEdits && (
          <LiveUnpublishedChangesView
            nextRevision={rev.number + 1}
            changes={status.unpublishedChanges}
            busy={busy === "publish" || !!busy}
            canPublish={status.problems.length === 0}
            onPublish={() => void useRoutines.getState().publish(workflowId)}
          />
        )}
        {status.unpublishedEdits && status.problems.length > 0 && (
          <ul className="routine-problems">
            {status.problems.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        )}
        <div className="routine-line" data-live-start>
          {paused ? (
            <>
              <span className="text-muted">Next run</span>
              <span className="text-subtle">Paused {relativeTime(status.pausedAt!)}</span>
            </>
          ) : status.nextRun != null ? (
            <>
              <span className="text-muted">Next scheduled run</span>
              <span className="tabular-nums">
                {whenText(status.nextRun)} <span className="text-subtle">· {untilText(status.nextRun, now)}</span>
              </span>
            </>
          ) : (
            <>
              <span className="text-muted">Starts</span>
              <span className="text-subtle">{liveStartText(status)}</span>
            </>
          )}
        </div>
        <LiveFormLinksView
          forms={status.forms ?? []}
          paused={paused}
          onOpenMiniApps={() => useApp.getState().setMiniApps(true)}
          onTestLink={(url) => api.testFormLink(workflowId, url)}
        />
        <LiveWebhookLinksView
          webhooks={status.webhooks ?? []}
          paused={paused}
          online={status.runner.online}
        />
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
        {last && (last.catchUp ?? []).length > 0 && <CatchUpCounts run={last} />}
        {last && last.shown.length > 0 && <ShownText run={last} />}
      </div>

      <Suggestions workflowId={workflowId} />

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

function History({ workflowId, runs, docked = false }: { workflowId: string; runs: RoutineRun[]; docked?: boolean }) {
  // The run open in Preview stays marked while you inspect it (#329).
  const opened = usePreview((s) => s.opened?.record.id);
  if (!runs.length)
    return <p className="px-3 pb-3 text-[12px] text-muted">No runs yet. Runs from its schedule or webhook show here with the revision they ran.</p>;
  return (
    <div className={clsx("routine-history", docked && "is-docked")}>
      {runs.map((r) => (
        <div key={r.run.id} className="routine-run" data-status={r.run.status} data-opened={opened === r.run.id || undefined}>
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
          {(r.catchUp ?? []).length > 0 && <CatchUpCounts run={r} />}
          {r.shown.length > 0 && <ShownText run={r} />}
          {r.labels.length > 0 && <LabelOutcomes labels={r.labels} />}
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

/** Labels the digests suggested (Phase 4): **Approve** or **Skip** each
 * pending one; the latest decisions underneath. */
function Suggestions({ workflowId }: { workflowId: string }) {
  const labels = useRoutines((s) => s.labels[workflowId]);
  const deciding = useRoutines((s) => s.deciding);
  if (!labels?.length) return null;
  const pending = labels.filter((p) => p.state === "pending");
  const decided = labels.filter((p) => p.state !== "pending").slice(0, 3);
  return (
    <div className="routine-section">
      <span className="routine-label">
        {pending.length ? `Suggested labels · ${pending.length} to decide` : "Suggested labels"}
      </span>
      {pending.map((p) => (
        <div key={p.id} className="label-proposal" data-state={p.state}>
          <div className="label-proposal-ask">
            <Tag size={12} className="mt-0.5 shrink-0 text-subtle" />
            <span className="min-w-0">
              Add <code className="label-chip">{p.label}</code> to{" "}
              <a href={p.url} target="_blank" rel="noreferrer" title={p.title}>
                #{p.number}
              </a>
              ? <span className="text-muted">{p.reason}</span>
            </span>
          </div>
          <div className="label-proposal-actions">
            <span className="text-subtle" title={new Date(p.expiresAt).toLocaleString()}>
              {p.repository} · until {whenText(p.expiresAt)}
            </span>
            <span className="flex-1" />
            <button
              className="routine-quiet"
              disabled={!!deciding[p.id]}
              onClick={() => void useRoutines.getState().decideLabel(workflowId, p.id, false)}
            >
              Skip
            </button>
            <button
              className="label-approve"
              disabled={!!deciding[p.id]}
              onClick={() => void useRoutines.getState().decideLabel(workflowId, p.id, true)}
            >
              <Check size={12} /> {deciding[p.id] ? "Adding…" : "Approve"}
            </button>
          </div>
        </div>
      ))}
      {decided.length > 0 && <LabelOutcomes labels={decided} />}
    </div>
  );
}

const LABEL_STATE: Record<string, string> = {
  applied: "Added",
  already: "Already there",
  skipped: "Skipped",
  expired: "Expired",
  superseded: "Replaced",
  closed: "Issue closed",
  gone: "Issue gone",
  failed: "Failed",
  approved: "Approved",
  applying: "Adding…",
  pending: "To decide",
};

/** What became of suggested labels. */
function LabelOutcomes({ labels }: { labels: LabelProposal[] }) {
  return (
    <ul className="label-outcomes">
      {labels.map((p) => (
        <li key={p.id} data-state={p.state}>
          <span className="label-state">{LABEL_STATE[p.state] ?? p.state}</span>
          <span className="min-w-0 truncate" title={p.outcome ?? p.reason}>
            <code className="label-chip">{p.label}</code> on{" "}
            <a href={p.url} target="_blank" rel="noreferrer">
              #{p.number}
            </a>{" "}
            <span className="text-subtle">{p.outcome ? <WithCode text={p.outcome} /> : p.reason}</span>
          </span>
        </li>
      ))}
    </ul>
  );
}

/** Text with `code` spans, as outcomes are written. */
function WithCode({ text }: { text: string }) {
  return (
    <>
      {text.split("`").map((part, i) => (i % 2 ? <code key={i} className="label-chip">{part}</code> : <span key={i}>{part}</span>))}
    </>
  );
}

const CATCH_UP_WORD: Record<string, string> = {
  baseline: "First sync",
  changes: "Since last run",
  full: "Full check",
  rebuilt: "Rebuilt",
  kept: "Not caught up",
};

/** What a run's catch-up steps found: new, changed and gone counts. */
export function CatchUpCounts({ run }: { run: RoutineRun }) {
  return (
    <div className="catch-up-counts">
      {run.catchUp.map((c) => {
        const quiet = c.new + c.changed + c.gone === 0;
        return (
          <span key={c.node} className="contents">
            <span className="catch-up-kind" data-status={c.status}>
              {CATCH_UP_WORD[c.status] ?? c.status}
            </span>
            {c.new > 0 && (
              <span className="catch-up-chip" data-kind="new">
                {c.new} new
              </span>
            )}
            {c.changed > 0 && (
              <span className="catch-up-chip" data-kind="changed">
                {c.changed} changed
              </span>
            )}
            {c.gone > 0 && (
              <span className="catch-up-chip" data-kind="gone">
                {c.gone} gone
              </span>
            )}
            {quiet && c.status !== "kept" && <span className="text-subtle">nothing changed</span>}
          </span>
        );
      })}
    </div>
  );
}

function ShownText({ run }: { run: RoutineRun }) {
  if (run.shown.length === 1 && run.shown[0].format === "markdown" && typeof run.shown[0].value === "string")
    return <Markdown text={run.shown[0].value} className="routine-shown" />;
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
