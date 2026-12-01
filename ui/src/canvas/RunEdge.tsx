import { memo } from "react";
import { BaseEdge, getBezierPath, type EdgeProps } from "@xyflow/react";
import { useRun } from "../store/run";
import type { FlowEdge } from "../store/graph";

/** The default bezier edge, tinted and animated by the current run. Each
 * edge subscribes to its own run state, so an update re-renders only the
 * edges that changed. */
function RunEdgeView({ id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, markerEnd, style, interactionWidth }: EdgeProps<FlowEdge>) {
  const state = useRun((s) => s.edges[id]);
  const [path] = getBezierPath({ sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition });
  return (
    <>
      <BaseEdge id={id} path={path} markerEnd={markerEnd} style={style} interactionWidth={interactionWidth} />
      {state && <path d={path} className="run-edge" data-state={state} fill="none" pointerEvents="none" />}
    </>
  );
}

export const RunEdge = memo(RunEdgeView);
