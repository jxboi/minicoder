import { memo } from "react";
import { BaseEdge, getBezierPath, type EdgeProps } from "@xyflow/react";
import { useRun } from "../store/run";
import { useCopilot } from "../store/copilot";
import type { FlowEdge } from "../store/graph";

/** The default bezier edge, tinted and animated by the current run. Each
 * edge subscribes to its own run state, so an update re-renders only the
 * edges that changed. */
function RunEdgeView({ id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, sourceHandleId, markerEnd, style, interactionWidth }: EdgeProps<FlowEdge>) {
  const state = useRun((s) => s.edges[id]);
  const appear = useCopilot((s) => s.appear[id]);
  const hovered = useCopilot((s) => s.hover === id);
  const [path] = getBezierPath({ sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition });
  // An agent's tools port: the agent calls these nodes, data doesn't flow on.
  const tool = sourceHandleId === "tools";
  return (
    <>
      <BaseEdge
        id={id}
        path={path}
        markerEnd={markerEnd}
        style={appear !== undefined ? { ...style, opacity: 0, animation: `edge-reveal 1ms linear ${appear + 380}ms forwards`, ...(tool ? { strokeDasharray: "4 4" } : {}) } : tool ? { ...style, strokeDasharray: "4 4" } : style}
        interactionWidth={interactionWidth}
      />
      {appear !== undefined && (
        <path d={path} className="edge-appear" pathLength={1} style={{ animation: `edge-draw 380ms ease-out ${appear}ms forwards, edge-fade 420ms ease-out ${appear + 640}ms forwards` }} fill="none" pointerEvents="none" />
      )}
      {hovered && <path d={path} className="edge-diff-hover" fill="none" pointerEvents="none" />}
      {state && <path d={path} className="run-edge" data-state={state} fill="none" pointerEvents="none" />}
    </>
  );
}

export const RunEdge = memo(RunEdgeView);
