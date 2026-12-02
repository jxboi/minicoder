import { memo, useRef, useState } from "react";
import { NodeResizer, NodeToolbar, Position, type Node, type NodeProps } from "@xyflow/react";
import { Trash2 } from "lucide-react";
import { InlineName } from "../components/InlineName";
import { useGraph, type FrameData, type FrameNode } from "../store/graph";
import { FRAME_COLORS, FRAME_MIN, commitResize, deleteFrame, nodesInFrame, renameFrame, setFrameColor } from "./frames";

/** A frame: a tinted box with a title bar (its drag handle) and resize
 * handles. Its body lets clicks through, so you can box-select and pan
 * inside it. */
export const FrameView = memo(function FrameView({ id, data, selected }: NodeProps<Node<FrameData, "frame">>) {
  const before = useRef<FrameNode | null>(null);
  const [editing, setEditing] = useState(false);
  const count = useGraph((s) => {
    const f = s.frames.find((x) => x.id === id);
    return f ? nodesInFrame(f, s.nodes).length : 0;
  });

  return (
    <>
      <NodeResizer
        isVisible={!!selected}
        minWidth={FRAME_MIN.w}
        minHeight={FRAME_MIN.h}
        lineClassName="frame-resize-line"
        handleClassName="frame-resize-handle"
        onResizeStart={() => {
          before.current = structuredClone(useGraph.getState().frames.find((f) => f.id === id) ?? null);
        }}
        onResizeEnd={() => {
          if (before.current) commitResize(before.current);
          before.current = null;
        }}
      />
      <NodeToolbar isVisible={!!selected && !editing} position={Position.Top} align="end" offset={8}>
        <div className="frame-toolbar pop-in">
          {FRAME_COLORS.map((c) => (
            <button
              key={c}
              className="frame-swatch"
              data-color={c}
              data-current={c === data.color || undefined}
              title={c[0].toUpperCase() + c.slice(1)}
              onClick={() => setFrameColor(id, c)}
            />
          ))}
          <span className="mx-0.5 h-4 w-px bg-[var(--line)]" />
          <button className="frame-tool" title="Delete frame (keeps its nodes)" onClick={() => deleteFrame(id)}>
            <Trash2 size={12} />
          </button>
        </div>
      </NodeToolbar>
      <div className="flow-frame" data-color={data.color} data-selected={selected || undefined}>
        <div className="frame-handle frame-title" onDoubleClick={() => setEditing(true)}>
          <InlineName
            value={data.title || "Frame"}
            editing={editing}
            onEditingChange={setEditing}
            onCommit={(t) => renameFrame(id, t)}
            className={editing ? "nodrag frame-name" : "frame-name"}
          />
          <span className="frame-count">{count ? `${count} ${count === 1 ? "node" : "nodes"}` : ""}</span>
        </div>
      </div>
    </>
  );
});
