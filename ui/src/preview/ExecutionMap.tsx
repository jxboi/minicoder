import { memo, useEffect, useMemo } from "react";
import {
  Background,
  BackgroundVariant,
  BaseEdge,
  Handle,
  Position,
  ReactFlow,
  ReactFlowProvider,
  getBezierPath,
  useReactFlow,
  type Edge,
  type EdgeProps,
  type Node,
  type NodeProps,
} from "@xyflow/react";
import clsx from "clsx";
import { Pin, RotateCcw } from "lucide-react";
import { formatDuration } from "../canvas/FlowNode";
import { nodeIcon } from "../lib/icons";
import { notionWriteNodeOutcome } from "../lib/notion-outcome";
import { inputsOf, useCatalog } from "../store/catalog";
import type { JsonValue } from "../lib/types";
import { usePreview } from "../store/preview";
import { approvalDecision, useEdgeRun, useNodeRun, useViewGraph } from "./view";

type MapNodeData = { kind: string; label?: string; pinned: boolean; config?: Record<string, JsonValue> | null };
type MapNode = Node<MapNodeData, "map">;

const MAP_NODE_W = 152;
// Map cards are smaller than editor cards; tighten the layout to match so
// the map reads at a useful zoom.
const SCALE_X = 0.62;
const SCALE_Y = 0.56;

/** A compact, read-only card: name, status and timing. */
function MapNodeCard({ id, data }: NodeProps<MapNode>) {
  const d = useCatalog((s) => s.byKind[data.kind]);
  const run = useNodeRun(id);
  const selected = usePreview((s) => s.selected === id);
  const Icon = nodeIcon(d?.icon ?? "box");
  const decision = approvalDecision(data.kind, run);
  const notionOutcome = notionWriteNodeOutcome(data.kind, run);
  const status = run?.status;
  return (
    <div
      className={clsx("map-node", selected && "is-selected")}
      data-category={d?.category}
      data-run={status}
      style={{ width: MAP_NODE_W }}
    >
      {d && inputsOf(d, data.config).map((p) => <Handle key={p.id} id={p.id} type="target" position={Position.Left} className="map-port" />)}
      <span className="flow-node-icon grid size-6 shrink-0 place-items-center rounded-md">
        <Icon size={13} strokeWidth={2} />
      </span>
      <span className="min-w-0 flex-1">
        <span className="block truncate font-medium leading-tight">{data.label || d?.label || data.kind}</span>
        <span className="map-node-sub">
          {run?.origin === "pinned" || (data.pinned && !run) ? (
            <span className="map-chip" data-kind="pinned">
              <Pin size={9} /> Saved result
            </span>
          ) : run?.origin === "reused" ? (
            <span className="map-chip" data-kind="reused">
              <RotateCcw size={9} /> Last run
            </span>
          ) : (
            <span className="truncate">{decision ? `Decision: ${decision}` : notionOutcome ?? subtitle(run)}</span>
          )}
        </span>
      </span>
      <span className="run-mark" data-status={status ?? "idle"} />
      {d?.outputs.map((p) => <Handle key={p.id} id={p.id} type="source" position={Position.Right} className="map-port" />)}
    </div>
  );
}

function subtitle(run: ReturnType<typeof useNodeRun>): string {
  if (!run) return "Not run";
  switch (run.status) {
    case "queued":
      return "Queued";
    case "running":
      return run.itemsDone ? `Running · ${run.itemsDone} items` : run.tokens ? "Streaming…" : "Running…";
    case "done":
      return [run.durationMs !== undefined && formatDuration(run.durationMs), run.iterations !== undefined && `×${run.iterations}`]
        .filter(Boolean)
        .join(" · ");
    case "failed":
      return "Failed";
    case "skipped":
      return "Skipped";
    case "cancelled":
      return "Cancelled";
    case "waiting":
      return "Waiting";
  }
}

const MapNodeView = memo(MapNodeCard);

function MapEdgeView({ id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, sourceHandleId }: EdgeProps) {
  const state = useEdgeRun(id);
  const [path] = getBezierPath({ sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition });
  return (
    <>
      <BaseEdge id={id} path={path} style={sourceHandleId === "tools" ? { strokeDasharray: "4 4" } : undefined} />
      {state && <path d={path} className="run-edge" data-state={state} fill="none" pointerEvents="none" />}
    </>
  );
}
const MapEdge = memo(MapEdgeView);

const nodeTypes = { map: MapNodeView };
const edgeTypes = { default: MapEdge };

function MapCanvas() {
  const graph = useViewGraph();
  const rf = useReactFlow();
  // Built from the graph only: run updates never rebuild these arrays.
  const nodes = useMemo<MapNode[]>(
    () =>
      graph.nodes.map((n) => ({
        id: n.id,
        type: "map",
        position: { x: n.position.x * SCALE_X, y: n.position.y * SCALE_Y },
        data: { kind: n.kind, label: n.label, pinned: !!n.pinned, config: n.config as Record<string, JsonValue> | null },
        draggable: false,
        connectable: false,
        selectable: false,
      })),
    [graph],
  );
  const edges = useMemo<Edge[]>(
    () =>
      graph.edges.map((e) => ({
        id: e.id,
        source: e.source,
        target: e.target,
        sourceHandle: e.sourcePort,
        targetHandle: e.targetPort,
        selectable: false,
        focusable: false,
      })),
    [graph],
  );
  // Refit when a different graph (another run, another workflow) shows.
  const shape = graph.nodes.map((n) => n.id).join(",");
  useEffect(() => {
    const t = requestAnimationFrame(() => void rf.fitView({ padding: 0.12, maxZoom: 1, duration: 160 }));
    return () => cancelAnimationFrame(t);
  }, [shape, rf]);

  return (
    <ReactFlow
      nodes={nodes}
      edges={edges}
      nodeTypes={nodeTypes}
      edgeTypes={edgeTypes}
      nodesDraggable={false}
      nodesConnectable={false}
      elementsSelectable={false}
      edgesFocusable={false}
      nodesFocusable={false}
      deleteKeyCode={null}
      selectionKeyCode={null}
      multiSelectionKeyCode={null}
      zoomOnDoubleClick={false}
      fitView
      fitViewOptions={{ padding: 0.12, maxZoom: 1 }}
      minZoom={0.2}
      maxZoom={1.5}
      onNodeClick={(_, n) => usePreview.getState().select(n.id)}
      onPaneClick={() => usePreview.getState().select(null)}
      className="execution-map"
    >
      <Background variant={BackgroundVariant.Dots} gap={20} size={1} color="var(--canvas-dot)" />
    </ReactFlow>
  );
}

/** The live execution map: a read-only view of the graph where nodes light
 * up as they run and edges animate as values flow. Click a node for its
 * trace. */
export function ExecutionMap() {
  return (
    <ReactFlowProvider>
      <MapCanvas />
    </ReactFlowProvider>
  );
}
