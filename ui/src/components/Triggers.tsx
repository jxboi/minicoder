import { useEffect, useRef, useState } from "react";
import { ChevronDown, ClipboardList, Clock, ExternalLink, FolderOpen, Webhook, Zap } from "lucide-react";
import clsx from "clsx";
import { CopyButton } from "../inspector/RunPanel";
import { relativeTime } from "../preview/History";
import { api } from "../lib/ipc";
import { BACKGROUND_TRIGGERS, type JsonValue, type TriggerPreview, type TriggerStatus } from "../lib/types";
import { useGraph } from "../store/graph";
import { healthOf, triggerKindLabel, untilText, useTriggers, whenText } from "../store/triggers";
import { useRoutines } from "../store/routines";
import { useWorkflows } from "../store/workflows";

const KIND_ICON = {
  "trigger.schedule": Clock,
  "trigger.webhook": Webhook,
  "trigger.form": ClipboardList,
  "trigger.file_watch": FolderOpen,
} as Record<string, typeof Clock>;

/** Re-renders every `ms` (for "in 3 min" countdowns). */
function useNow(ms = 15_000) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(t);
  }, [ms]);
  return now;
}

/** The on/off switch itself. */
export function Switch({
  id,
  buttonRef,
  ariaLabel,
  ariaLabelledBy,
  on,
  busy,
  onClick,
  title,
}: {
  id?: string;
  buttonRef?: React.Ref<HTMLButtonElement>;
  ariaLabel?: string;
  ariaLabelledBy?: string;
  on: boolean;
  busy?: boolean;
  onClick: () => void;
  title: string;
}) {
  return (
    <button
      ref={buttonRef}
      id={id}
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      title={title}
      onClick={onClick}
      className="trigger-switch"
      data-on={on || undefined}
      data-busy={busy || undefined}
    >
      <span />
    </button>
  );
}

/** Topbar: switch this workflow's triggers on or off, and see their state. */
export function TriggerToggle() {
  const id = useWorkflows((s) => s.currentId);
  const status = useTriggers((s) => (id ? s.byWorkflow[id] : undefined));
  const busy = useTriggers((s) => !!(id && s.busy[id]));
  const pulse = useTriggers((s) => (id ? s.pulse[id] : undefined));
  const triggerCount = useGraph((s) => s.nodes.filter((n) => BACKGROUND_TRIGGERS.has(n.data.kind)).length);
  // Published: the background runner owns its triggers (see Routine).
  const published = useRoutines((s) => !!(id && s.byWorkflow[id]?.revision));
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => !root.current?.contains(e.target as Node) && setOpen(false);
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [open]);

  if (!id || published || (!triggerCount && !status)) return null;
  const on = !!status?.enabled;
  const health = healthOf(status);
  const formFailed = status?.triggers.some(formRegistrationFailed) ?? false;
  return (
    <div ref={root} className="relative">
      <div className="trigger-toggle" data-health={health}>
        <Switch
          on={on}
          busy={busy}
          onClick={() => void useTriggers.getState().toggle(id)}
          title={on ? "Turn this workflow's triggers off" : "Turn on: run on its schedule, webhook, form and file triggers while the app is open"}
        />
        <button className="trigger-toggle-label" onClick={() => setOpen((v) => !v)} title="Trigger status">
          <span className="trigger-dot" data-health={health} key={pulse} data-pulse={pulse ? true : undefined} />
          {on ? (health === "running" ? "Running" : health === "error" ? (formFailed ? "Form failed to start" : "Needs attention") : "Live") : "Triggers off"}
          <ChevronDown size={12} className={clsx("text-subtle transition-transform", open && "rotate-180")} />
        </button>
      </div>
      {open && (
        <div className="trigger-popover pop-in">
          <div className="flex items-center justify-between px-3 pb-2 pt-3">
            <span className="font-medium">Triggers</span>
            <span className="text-[11.5px] text-subtle">{on ? "Run while Minicoder is open" : "Off"}</span>
          </div>
          {on && status ? (
            <div className="flex flex-col gap-1 px-1.5 pb-1.5">
              {status.triggers.map((t) => (
                <TriggerRow key={t.node} t={t} retry={formRegistrationFailed(t) ? () => void useTriggers.getState().retry(id) : undefined} busy={busy} onSelect={() => useGraph.getState().setSelection([t.node])} />
              ))}
            </div>
          ) : (
            <p className="px-3 pb-3 text-[12px] text-muted">
              This workflow has {triggerCount} {triggerCount === 1 ? "trigger" : "triggers"}. Turn them on to run it on a schedule, from
              a webhook or form, or when files change.
            </p>
          )}
        </div>
      )}
    </div>
  );
}

const formRegistrationFailed = (t: TriggerStatus) => t.kind === "trigger.form" && t.state === "error" && !t.url;
const FORM_FAILED = "The form did not register. Retry to check the route again.";

function TriggerRow({ t, onSelect, retry, busy }: { t: TriggerStatus; onSelect: () => void; retry?: () => void; busy: boolean }) {
  const now = useNow();
  const Icon = KIND_ICON[t.kind] ?? Zap;
  return (
    <div className="trigger-row" data-state={t.state}>
      <button onClick={onSelect} className="flex min-w-0 flex-1 items-start gap-2.5 text-left">
        <span className="flow-node-icon mt-px grid size-6 shrink-0 place-items-center rounded-md" data-category="trigger">
          <Icon size={12} />
        </span>
        <span className="min-w-0 flex-1">
          <span className="flex items-center gap-1.5">
            <span className="truncate font-medium">{t.name}</span>
            <span className="text-[11px] text-subtle">{triggerKindLabel(t.kind)}</span>
          </span>
          {t.state === "error" || t.error ? (
            <span className="block text-[11.5px] text-[var(--danger)]">{retry ? FORM_FAILED : t.error}</span>
          ) : t.kind === "trigger.schedule" && t.nextRuns[0] ? (
            <span className="block text-[11.5px] text-muted">
              Next {whenText(t.nextRuns[0])} · {untilText(t.nextRuns[0], now)}
            </span>
          ) : t.url ? (
            <span className="block truncate font-mono text-[11px] text-muted">{t.url}</span>
          ) : t.folder ? (
            <span className="block truncate text-[11.5px] text-muted">Watching {t.folder}</span>
          ) : null}
          <LastFired t={t} />
        </span>
      </button>
      {retry && <button className="btn" disabled={busy} onClick={retry}>Retry</button>}
      {t.url && <CopyButton text={t.url} title={t.kind === "trigger.form" ? "Copy the form link" : "Copy the webhook URL"} />}
    </div>
  );
}

function LastFired({ t }: { t: TriggerStatus }) {
  if (!t.lastFired) return <span className="block text-[11px] text-subtle">Hasn't fired yet</span>;
  const mark = t.lastStatus ? (t.lastStatus === "succeeded" ? "done" : t.lastStatus) : "running";
  return (
    <span className="flex items-center gap-1.5 text-[11px] text-subtle">
      <span className="run-mark" data-status={mark} />
      Last fired {relativeTime(t.lastFired)}
      {t.fired > 0 && <span className="tabular-nums">· {t.fired}× this session</span>}
    </span>
  );
}

/** Inspector: what a trigger node will do (next times, its URL, its folder)
 * and how it's doing when the workflow's triggers are on. */
export function TriggerPanel({ id, kind, config }: { id: string; kind: string; config: Record<string, JsonValue> }) {
  const workflowId = useWorkflows((s) => s.currentId);
  const status = useTriggers((s) => (workflowId ? s.byWorkflow[workflowId] : undefined));
  const live = status?.triggers.find((t) => t.node === id);
  const [preview, setPreview] = useState<TriggerPreview | null>(null);
  const now = useNow();
  const key = JSON.stringify(config);
  const [previewKey, setPreviewKey] = useState("");
  useEffect(() => {
    if (!workflowId) return;
    let stale = false;
    const t = setTimeout(() => {
      void api.triggerPreview(workflowId, kind, config).then((p) => {
        if (!stale) {
          setPreview(p);
          setPreviewKey(key);
        }
      }).catch(() => {
        if (!stale) setPreview(null);
      });
    }, 150);
    return () => {
      stale = true;
      clearTimeout(t);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workflowId, kind, key]);

  const on = !!status?.enabled;
  const failedForm = live ? formRegistrationFailed(live) : false;
  const busy = useTriggers((s) => !!(workflowId && s.busy[workflowId]));
  const error = live?.state === "error" ? live.error : (preview?.error ?? live?.error);
  const zone = typeof config.timezone === "string" && config.timezone.trim() ? config.timezone.trim() : "local";
  const nextRuns = kind === "trigger.schedule" && previewKey === key ? preview?.nextRuns ?? [] : [];
  const formatRun = (at: number) => {
    try {
      return new Intl.DateTimeFormat(undefined, {
        timeZone: zone === "local" ? undefined : zone,
        weekday: "short", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23",
      }).format(at);
    } catch {
      return whenText(at);
    }
  };
  const url = failedForm ? undefined : live?.url ?? preview?.url;
  const folder = live?.folder ?? preview?.folder;
  const secret = typeof config.secret === "string" ? config.secret : "";
  const method = typeof config.method === "string" && config.method !== "ANY" ? config.method : "POST";
  const curl = url
    ? `curl -X ${method} ${url} \\\n  -H 'content-type: application/json'${secret ? ` \\\n  -H 'x-webhook-secret: ${secret}'` : ""}${method === "GET" ? "" : ` \\\n  -d '{"hello": "world"}'`}`
    : "";

  return (
    <section className="border-b border-line p-3">
      <div className="mb-2 flex items-center justify-between">
        <h4 className="section-title !mb-0">Trigger</h4>
        {workflowId && (
          // Read-only: the switch is workflow-wide, so it lives in the toolbar (#360).
          <span
            className="flex items-center gap-1.5 text-[11.5px] text-muted"
            title="Triggers turn on and off for the whole workflow, from the toolbar"
            data-trigger-state={failedForm ? "failed" : on ? "on" : "off"}
          >
            <span className="trigger-dot" data-health={failedForm ? "error" : on ? "active" : "off"} />
            {failedForm ? "Failed to start" : on ? "Workflow triggers on" : "Workflow triggers off"}
          </span>
        )}
      </div>

      {error && <p className="trigger-error">{failedForm ? FORM_FAILED : error}</p>}
      {failedForm && workflowId && <button className="btn" disabled={busy} onClick={() => void useTriggers.getState().retry(workflowId)}>Retry</button>}

      {kind === "trigger.schedule" && nextRuns.length > 0 && (
        <div className="flex flex-col gap-0.5">
          <span className="mb-1 text-[11.5px] text-subtle">Next run times · {zone === "local" ? "Local time" : zone}</span>
          {nextRuns.map((at, i) => (
            <div key={at} className="trigger-time" data-first={i === 0 || undefined}>
              <span className="tabular-nums">{formatRun(at)}</span>
              <span className="tabular-nums text-subtle">{untilText(at, now)}</span>
            </div>
          ))}
        </div>
      )}

      {kind === "trigger.webhook" && url && (
        <div className="flex flex-col gap-2">
          <div className="trigger-url">
            <span className="rounded bg-hover px-1 py-px text-[10.5px] font-semibold text-muted">{method}</span>
            <span className="min-w-0 flex-1 truncate font-mono text-[11.5px]" title={url}>
              {url}
            </span>
            <CopyButton text={url} title="Copy the webhook URL" />
          </div>
          <div className="flex items-center justify-between text-[11.5px] text-subtle">
            <span>{on ? "Listening on this computer only" : "Turn triggers on in the toolbar to start listening"}</span>
            <span className="flex items-center gap-1">
              curl <CopyButton text={curl} title="Copy a curl command that calls it" />
            </span>
          </div>
        </div>
      )}

      {kind === "trigger.form" && url && (
        <div className="flex flex-col gap-2" data-form-link>
          <div className="trigger-url">
            <span className="min-w-0 flex-1 truncate font-mono text-[11.5px]" title={url}>
              {url}
            </span>
            <CopyButton text={url} title="Copy the form link" />
            <span className="routine-rev shrink-0 whitespace-nowrap">This computer only</span>
            {on && (
              <a href={url} target="_blank" rel="noreferrer" className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text" title="Open the form">
                <ExternalLink size={12} />
              </a>
            )}
          </div>
          <span className="text-[11.5px] text-subtle">
            {on
              ? "Works on this computer only — sending this link to someone else won't work. To share it, put a tunnel in front of this address; each submission starts a run."
              : "Turn triggers on in the toolbar to open the form on this computer; each submission starts a run."}
          </span>
        </div>
      )}

      {kind === "trigger.file_watch" && folder && !error && (
        <p className="text-[12px] text-muted">
          {on ? "Watching" : "Will watch"} <span className="font-mono text-[11.5px] text-text">{folder}</span>
        </p>
      )}

      {live && (
        <div className="mt-2.5 border-t border-line pt-2.5">
          <LastFired t={live} />
        </div>
      )}
    </section>
  );
}
