import { useReactFlow } from "@xyflow/react";
import { Frame, Maximize, Network, ZoomIn, ZoomOut } from "lucide-react";
import { useGraph, type FlowEdge, type FlowNode, type FrameNode } from "../store/graph";
import { viewportCenter } from "./actions";
import { autoLayout } from "./arrange";
import { addFrame } from "./frames";

/** Floating canvas tools, bottom left. */
export function CanvasToolbar() {
  const rf = useReactFlow<FlowNode | FrameNode, FlowEdge>();
  const many = useGraph((s) => s.nodes.length > 1);
  const selected = useGraph((s) => s.nodes.some((n) => n.selected));
  return (
    <div className="canvas-toolbar">
      <button onClick={() => autoLayout(rf)} disabled={!many} title="Auto-layout (⇧L)" className="canvas-tool" data-wide>
        <Network size={14} className="rotate-90" />
        <span>Tidy up</span>
      </button>
      <button
        onClick={() => addFrame(viewportCenter(rf))}
        title={selected ? "Frame the selected nodes (⌘G)" : "Add a frame (⌘G)"}
        className="canvas-tool"
        data-wide
      >
        <Frame size={14} />
        <span>{selected ? "Frame selection" : "Frame"}</span>
      </button>
      <span className="canvas-tool-sep" />
      <button onClick={() => void rf.zoomOut({ duration: 150 })} title="Zoom out" className="canvas-tool">
        <ZoomOut size={14} />
      </button>
      <button onClick={() => void rf.zoomIn({ duration: 150 })} title="Zoom in" className="canvas-tool">
        <ZoomIn size={14} />
      </button>
      <button onClick={() => void rf.fitView({ duration: 200, padding: 0.2, maxZoom: 1 })} title="Fit view (F)" className="canvas-tool">
        <Maximize size={14} />
      </button>
    </div>
  );
}
