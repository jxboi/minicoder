import { useState, type ReactNode } from "react";
import { Check, ChevronRight, Copy } from "lucide-react";
import clsx from "clsx";
import { formatDuration } from "../canvas/FlowNode";
import type { JsonValue } from "../lib/types";
import { useRun, type NodeRun, type Ports } from "../store/run";

const STATUS_TEXT: Record<NodeRun["status"], string> = {
  queued: "Queued",
  running: "Running…",
  done: "Done",
  failed: "Failed",
  skipped: "Skipped",
  cancelled: "Cancelled",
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
      {run.error && <div className="run-error">{run.error}</div>}
      {run.tokens && <Block title="Streaming">{run.tokens}</Block>}
      {display && <JsonBlock title={String(display.title ?? "Result")} value={display.value ?? null} open />}
      {run.inputs && Object.keys(run.inputs).length > 0 && <PortsBlock title="Inputs" ports={run.inputs} />}
      {outputs && Object.keys(outputs).length > 0 && <PortsBlock title="Outputs" ports={outputs} open />}
      {run.logs.length > 0 && <Block title="Log">{run.logs.join("\n")}</Block>}
    </section>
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

function PortsBlock({ title, ports, open }: { title: string; ports: Ports; open?: boolean }) {
  // A single `in` / `out` port reads better without the port name.
  const keys = Object.keys(ports);
  const value = keys.length === 1 ? ports[keys[0]] : ports;
  const label = keys.length === 1 && !["in", "out"].includes(keys[0]) ? `${title} · ${keys[0]}` : title;
  return <JsonBlock title={label} value={value} open={open} />;
}

function Block({ title, children }: { title: string; children: string }) {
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

function JsonBlock({ title, value, open: initiallyOpen = false }: { title: string; value: JsonValue; open?: boolean }) {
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
function Json({ value }: { value: JsonValue }) {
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
