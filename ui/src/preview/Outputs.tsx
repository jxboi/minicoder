import { memo, useEffect, useMemo, useRef } from "react";
import { Markdown } from "./Markdown";
import { MonitorPlay } from "lucide-react";
import { Json, CopyButton, RunError } from "../inspector/RunPanel";
import type { JsonValue, WireNode } from "../lib/types";
import { usePreview } from "../store/preview";
import { DataTable } from "./Table";
import { useNodeRun, useViewGraph, type ViewGraph } from "./view";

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

/** The run panel: what the workflow's Display nodes show, live. */
export function Outputs() {
  const graph = useViewGraph();
  const displays = useMemo(() => displaysOf(graph), [graph]);

  if (displays.length === 0) {
    return (
      <div className="grid h-full place-items-center p-6">
        <div className="flex max-w-[300px] flex-col items-center gap-2 text-center">
          <div className="grid size-9 place-items-center rounded-lg border border-line bg-surface text-subtle">
            <MonitorPlay size={16} />
          </div>
          <p className="font-medium">No Display nodes</p>
          <p className="text-muted">
            Add a Display node in the editor to show results here. Meanwhile, click any node on the map for its outputs.
          </p>
        </div>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-3 p-4">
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
  const failed = run?.status === "failed" ? run.error : upstream?.status === "failed" ? upstream.error : null;
  const state = display ? "done" : failed ? "failed" : streaming || live || run?.status === "running" ? "running" : run?.status;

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
