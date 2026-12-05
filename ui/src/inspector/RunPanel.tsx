import { useEffect, useRef, useState, type ReactNode } from "react";
import { Check, ChevronRight, Copy, ExternalLink, KeyRound } from "lucide-react";
import clsx from "clsx";
import { formatDuration } from "../canvas/FlowNode";
import type { JsonValue } from "../lib/types";
import { useAi } from "../store/ai";
import { childRunOf, openRun } from "../store/preview";
import { useRun, type NodeRun, type Ports } from "../store/run";

const STATUS_TEXT: Record<NodeRun["status"], string> = {
  queued: "Queued",
  running: "Running…",
  done: "Done",
  failed: "Failed",
  skipped: "Skipped",
  cancelled: "Cancelled",
  waiting: "Waiting…",
};

/** The selected node's part of the last run: status, timing, the values it
 * received and produced, and any error. */
export function RunPanel({ id }: { id: string }) {
  const run = useRun((s) => s.nodes[id]);
  if (!run) return null;
  const display = run.outputs?.display as { title?: string; value?: JsonValue } | undefined;
  const outputs = display ? undefined : run.outputs;
  const items = run.iterations ?? (run.itemsDone || undefined);

  return (
    <section className="flex flex-col gap-3 border-b border-line p-3">
      <div className="flex items-center gap-2">
        <h4 className="section-title !mb-0 flex-1">Last run</h4>
        <span className="run-status" data-status={run.status}>
          <span className="run-mark" data-status={run.status} />
          {STATUS_TEXT[run.status]}
        </span>
      </div>
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-[12px]">
        {run.durationMs !== undefined && run.status !== "skipped" && (
          <Meta label="Duration">{formatDuration(run.durationMs)}</Meta>
        )}
        {items !== undefined && <Meta label="Items">{run.iterations === undefined ? `${items} so far` : items}</Meta>}
        {run.retries > 0 && <Meta label="Retries">{run.retries}</Meta>}
        {run.reason && <Meta label="Reason">{run.reason}</Meta>}
      </dl>
      {run.error && <RunError message={run.error} />}
      <ChildRunLink outputs={run.outputs} />
      {run.tokens && <StreamBlock text={run.tokens} live={run.status === "running"} />}
      {display && <JsonBlock title={String(display.title ?? "Result")} value={display.value ?? null} open />}
      {run.inputs && Object.keys(run.inputs).length > 0 && <PortsBlock title="Inputs" ports={run.inputs} />}
      {outputs && Object.keys(outputs).length > 0 && <PortsBlock title="Outputs" ports={outputs} open />}
      {run.logs.length > 0 && <Block title="Log">{run.logs.join("\n")}</Block>}
    </section>
  );
}

/** A Call workflow node's run links to the child run it started. */
export function ChildRunLink({ outputs }: { outputs?: Ports | null }) {
  const runId = childRunOf(outputs);
  if (!runId) return null;
  return (
    <button className="btn h-7 self-start" onClick={() => void openRun(runId)} title="Open the sub-workflow's run">
      <ExternalLink size={12} /> Open child run
    </button>
  );
}

/** A missing provider key gets a way straight to Settings. */
export function RunError({ message }: { message: string }) {
  const keyMissing = message.includes("No API key for");
  return (
    <div className="run-error">
      {message}
      {keyMissing && (
        <button onClick={() => useAi.getState().setOpen(true)} className="run-error-action">
          <KeyRound size={12} /> Open AI settings
        </button>
      )}
    </div>
  );
}

/** Model output as it streams, kept scrolled to the newest text unless the
 * reader scrolled up. */
export function StreamBlock({ text, live }: { text: string; live: boolean }) {
  const pre = useRef<HTMLPreElement>(null);
  const pinned = useRef(true);
  useEffect(() => {
    const el = pre.current;
    if (el && pinned.current) el.scrollTop = el.scrollHeight;
  }, [text]);
  const words = text.trim() ? text.trim().split(/\s+/).length : 0;
  return (
    <div className="run-block" data-live={live || undefined}>
      <div className="run-block-head">
        <span className="flex flex-1 items-center gap-2">
          {live ? "Streaming" : "Response"}
          <span className="font-normal tabular-nums text-subtle">
            {words} word{words === 1 ? "" : "s"}
          </span>
        </span>
        <CopyButton text={text} />
      </div>
      <pre
        ref={pre}
        onScroll={(e) => {
          const el = e.currentTarget;
          pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
        className="run-pre run-stream"
      >
        {text}
        {live && <span className="stream-caret" />}
      </pre>
    </div>
  );
}

function Meta({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-subtle">{label}</dt>
      <dd className="tabular-nums text-muted">{children}</dd>
    </>
  );
}

export function PortsBlock({ title, ports, open }: { title: string; ports: Ports; open?: boolean }) {
  // A single `in` / `out` port reads better without the port name.
  const keys = Object.keys(ports);
  const value = keys.length === 1 ? ports[keys[0]] : ports;
  const label = keys.length === 1 && !["in", "out"].includes(keys[0]) ? `${title} · ${keys[0]}` : title;
  return <JsonBlock title={label} value={value} open={open} />;
}

export function Block({ title, children }: { title: string; children: string }) {
  return (
    <div className="run-block">
      <div className="run-block-head">
        <span className="flex-1">{title}</span>
        <CopyButton text={children} />
      </div>
      <pre className="run-pre">{children}</pre>
    </div>
  );
}

export function JsonBlock({ title, value, open: initiallyOpen = false }: { title: string; value: JsonValue; open?: boolean }) {
  const [open, setOpen] = useState(initiallyOpen);
  const text = typeof value === "string" ? value : JSON.stringify(value, null, 2);
  return (
    <div className="run-block">
      <div className="run-block-head">
        <button onClick={() => setOpen(!open)} className="flex flex-1 items-center gap-1 text-left">
          <ChevronRight size={12} className={clsx("transition-transform duration-150", open && "rotate-90")} />
          {title}
          <span className="ml-1 font-normal text-subtle">{summarize(value)}</span>
        </button>
        <CopyButton text={text} />
      </div>
      {open && <pre className="run-pre">{typeof value === "string" ? value : <Json value={value} />}</pre>}
    </div>
  );
}

function summarize(v: JsonValue): string {
  if (Array.isArray(v)) return `${v.length} item${v.length === 1 ? "" : "s"}`;
  if (v && typeof v === "object") return `${Object.keys(v).length} field${Object.keys(v).length === 1 ? "" : "s"}`;
  if (typeof v === "string") return `${v.length} char${v.length === 1 ? "" : "s"}`;
  return String(v);
}

/** Pretty JSON with quiet syntax colors. */
export function Json({ value }: { value: JsonValue }) {
  const text = JSON.stringify(value, null, 2) ?? "null";
  const parts: ReactNode[] = [];
  const re = /("(?:\\.|[^"\\])*")(\s*:)?|\b(true|false|null)\b|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/g;
  let last = 0;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    if (m.index > last) parts.push(text.slice(last, m.index));
    const cls = m[1] ? (m[2] ? "j-key" : "j-str") : m[3] ? "j-lit" : "j-num";
    parts.push(
      <span key={m.index} className={cls}>
        {m[1] ?? m[0]}
      </span>,
    );
    if (m[2]) parts.push(m[2]);
    last = m.index + m[0].length;
  }
  parts.push(text.slice(last));
  return <>{parts}</>;
}

export function CopyButton({ text, title = "Copy" }: { text: string; title?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      title={title}
      onClick={() => {
        void navigator.clipboard?.writeText(text);
        setCopied(true);
        setTimeout(() => setCopied(false), 1200);
      }}
      className="grid size-5 shrink-0 place-items-center rounded text-subtle transition-colors hover:bg-hover hover:text-text"
    >
      {copied ? <Check size={12} /> : <Copy size={12} />}
    </button>
  );
}
