import { memo } from "react";
import { Handle, Position, type NodeProps } from "@xyflow/react";
import clsx from "clsx";
import { nodeIcon } from "../lib/icons";
import type { JsonValue, NodeDescriptor, PortSpec } from "../lib/types";
import { useCatalog } from "../store/catalog";
import type { FlowNode, NodeConfig } from "../store/graph";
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
      if (typeof value === "string" && value.trim() && value !== "https://") return value.replace(/\s+/g, " ");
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

function FlowNodeCard({ data, selected }: NodeProps<FlowNode>) {
  const d = useCatalog((s) => s.byKind[data.kind]);
  if (!d) {
    return (
      <div className="flow-node rounded-lg border border-dashed border-line-strong px-3 py-2 text-muted" style={{ width: NODE_WIDTH }}>
        Unknown node <code>{data.kind}</code>
      </div>
    );
  }
  const Icon = nodeIcon(d.icon);
  const rows = Math.max(d.inputs.length, d.outputs.length);
  const line = summary(d, data.config);

  return (
    <div
      className={clsx("flow-node", selected && "is-selected")}
      data-category={d.category}
      style={{ width: NODE_WIDTH }}
    >
      <div className="flex items-center gap-2.5 px-3" style={{ height: HEADER_H }}>
        <span className="flow-node-icon grid size-6 shrink-0 place-items-center rounded-md">
          <Icon size={13} strokeWidth={2} />
        </span>
        <span className="min-w-0 flex-1 truncate font-medium">{data.label || d.label}</span>
        {/* Run status (queued / running / done / failed) renders here in M2. */}
        <span className="flow-node-status" data-status="idle" />
      </div>
      {rows > 0 && (
        <div className="border-t border-line" style={{ paddingBlock: BODY_PAD }}>
          {Array.from({ length: rows }, (_, i) => (
            <PortRow key={i} input={d.inputs[i]} output={d.outputs[i]} />
          ))}
        </div>
      )}
      {line && (
        <div className="truncate border-t border-line px-3 py-1.5 font-mono text-[11px] text-subtle">{line}</div>
      )}
    </div>
  );
}

export const FlowNodeView = memo(FlowNodeCard);
