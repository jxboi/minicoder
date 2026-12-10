import { memo, useEffect } from "react";
import { Handle, Position, useUpdateNodeInternals, type NodeProps } from "@xyflow/react";
import clsx from "clsx";
import { CircleAlert, KeyRound, Pin } from "lucide-react";
import { nodeIcon } from "../lib/icons";
import type { JsonValue, NodeDescriptor, PortSpec } from "../lib/types";
import { useMissingKey } from "../store/ai";
import { inputsOf, outputsOf, useCatalog } from "../store/catalog";
import { useCopilot, useIssues } from "../store/copilot";
import type { FlowNode, NodeConfig } from "../store/graph";
import { useRun, type NodeRun } from "../store/run";
import { useWorkflows } from "../store/workflows";
import { miniAppName } from "../inspector/MiniAppPickers";
import { BODY_PAD, HEADER_H, NODE_WIDTH, ROW_H } from "./layout";

/** A short line under the ports: the schema's `x-summary` field, else the
 * first plain, non-empty string field. */
function summary(d: NodeDescriptor, config: NodeConfig): string | null {
  const schema = d.configSchema as {
    properties?: Record<string, { type?: string; "x-widget"?: string }>;
    "x-order"?: string[];
    "x-summary"?: string;
  };
  const preferred = schema["x-summary"];
  for (const key of preferred ? [preferred] : (schema["x-order"] ?? [])) {
    const prop = schema.properties?.[key];
    const value: JsonValue | undefined = config[key];
    if (prop?.type === "string" && prop["x-widget"] !== "code" && prop["x-widget"] !== "textarea") {
      if (typeof value === "string" && value.trim() && value !== "https://") {
        // A Call workflow node shows the workflow's name, not its id.
        if (prop["x-widget"] === "workflow") return useWorkflows.getState().list.find((w) => w.id === value)?.name ?? value;
        // A mini app node shows the app's name, not its id.
        if (prop["x-widget"] === "mini_app") return miniAppName(value);
        return value.replace(/\s+/g, " ");
      }
    }
  }
  return null;
}

function PortRow({ input, output }: { input?: PortSpec; output?: PortSpec }) {
  return (
    <div className="relative flex items-center justify-between gap-2 px-3" style={{ height: ROW_H }}>
      {input ? (
        <>
          <Handle
            type="target"
            position={Position.Left}
            id={input.id}
            className="flow-port"
            data-type={input.type}
            title={`${input.label} · ${input.type}${input.multiple ? " · many" : ""}`}
          />
          <span className="truncate text-[11.5px] text-muted">{input.label}</span>
        </>
      ) : (
        <span />
      )}
      {output && (
        <>
          <span className="truncate text-right text-[11.5px] text-muted">{output.label}</span>
          <Handle
            type="source"
            position={Position.Right}
            id={output.id}
            className="flow-port"
            data-type={output.type}
            title={`${output.label} · ${output.type}`}
          />
        </>
      )}
    </div>
  );
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 2 : 1)} s`;
  return `${Math.floor(ms / 60_000)}m ${Math.round((ms % 60_000) / 1000)}s`;
}

const STATUS_LABEL: Record<NodeRun["status"], string> = {
  queued: "Queued",
  running: "Running",
  done: "Done",
  failed: "Failed",
  skipped: "Skipped",
  cancelled: "Cancelled",
  waiting: "Waiting",
};

/** The right side of the header: a status mark, plus duration once done. */
function RunBadge({ run }: { run: NodeRun | undefined }) {
  if (!run) return <span className="run-mark" data-status="idle" />;
  const title = [
    STATUS_LABEL[run.status],
    run.reason,
    run.error,
    run.durationMs !== undefined && run.status !== "skipped" ? formatDuration(run.durationMs) : null,
  ]
    .filter(Boolean)
    .join(" · ");
  const items = run.iterations ?? (run.itemsDone > 0 ? run.itemsDone : undefined);
  return (
    <span className="flex shrink-0 items-center gap-1.5" title={title}>
      {items !== undefined && <span className="run-meta">×{items}</span>}
      {run.durationMs !== undefined && (run.status === "done" || run.status === "failed") && (
        <span className="run-meta">{formatDuration(run.durationMs)}</span>
      )}
      <span className="run-mark" data-status={run.status} />
    </span>
  );
}

/** The tail of a model's streamed reply, live on the card. */
function StreamPreview({ text, live }: { text: string; live: boolean }) {
  const tail = text.length > 220 ? "…" + text.slice(-220).replace(/^\S*\s/, "") : text;
  return (
    <div className="node-stream" data-live={live || undefined}>
      <div className="node-stream-text">
        {tail}
        {live && <span className="stream-caret" />}
      </div>
    </div>
  );
}

function FlowNodeCard({ id, data, selected }: NodeProps<FlowNode>) {
  const d = useCatalog((s) => s.byKind[data.kind]);
  const run = useRun((s) => s.nodes[id]);
  const missingKey = useMissingKey(data.kind, data.config);
  const appear = useCopilot((s) => s.appear[id]);
  const hovered = useCopilot((s) => s.hover === id);
  const issues = useIssues((s) => s.byNode[id]);
  // A Switch's ports follow its cases; React Flow must re-measure handles
  // when they change.
  const outputs = d ? outputsOf(d, data.config) : [];
  const portKey = [...outputs, ...(d ? inputsOf(d, data.config) : [])].map((p) => p.id).join("\n");
  const updateInternals = useUpdateNodeInternals();
  useEffect(() => updateInternals(id), [id, portKey, updateInternals]);
  if (!d) {
    return (
      <div
        className="flow-node rounded-lg border border-dashed border-line-strong px-3 py-2"
        style={{ width: NODE_WIDTH }}
        title={`Step type: ${data.kind}`}
        data-unknown-node={data.kind}
      >
        <div className="truncate text-[13px] font-medium text-text">{data.label?.trim() || id}</div>
        <div className="text-[11.5px] text-[var(--warn)]">This version can't run this step</div>
      </div>
    );
  }
  const Icon = nodeIcon(d.icon, d.kind);
  const inputs = inputsOf(d, data.config);
  const rows = Math.max(inputs.length, outputs.length);
  const line = summary(d, data.config);

  return (
    <div
      className={clsx("flow-node", selected && "is-selected", appear !== undefined && "is-appearing", hovered && "is-diff-hover")}
      data-category={d.category}
      data-run={run?.status}
      style={appear !== undefined ? { width: NODE_WIDTH, animationDelay: `${appear}ms` } : { width: NODE_WIDTH }}
    >
      <div className="flex items-center gap-2.5 px-3" style={{ height: HEADER_H }}>
        <span className="flow-node-icon grid size-6 shrink-0 place-items-center rounded-md">
          <Icon size={13} strokeWidth={2} />
        </span>
        <span className="min-w-0 flex-1 truncate font-medium">{data.label || d.label}</span>
        {missingKey && !run && (
          <span className="node-key-missing" title="No API key for this node's provider: add one in Settings">
            <KeyRound size={12} />
          </span>
        )}
        {issues && !run && (
          <span className="node-issue" title={issues.join("\n")}>
            <CircleAlert size={12} />
          </span>
        )}
        {data.pinned && (
          <span className="node-pinned" title="Using a saved result: runs reuse it instead of running this step" data-saved-result>
            <Pin size={11} />
            Saved result
          </span>
        )}
        <RunBadge run={run} />
      </div>
      {rows > 0 && (
        <div className="border-t border-line" style={{ paddingBlock: BODY_PAD }}>
          {Array.from({ length: rows }, (_, i) => (
            <PortRow key={i} input={inputs[i]} output={outputs[i]} />
          ))}
        </div>
      )}
      {line && (
        <div className="truncate border-t border-line px-3 py-1.5 font-mono text-[11px] text-subtle">{line}</div>
      )}
      {run?.tokens && <StreamPreview text={run.tokens} live={run.status === "running"} />}
    </div>
  );
}

export const FlowNodeView = memo(FlowNodeCard);
