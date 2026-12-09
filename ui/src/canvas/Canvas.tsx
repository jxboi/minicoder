import { useCallback, useEffect, useMemo, useRef, type DragEvent, type MouseEvent as ReactMouseEvent } from "react";
import {
  Background,
  BackgroundVariant,
  MiniMap,
  ReactFlow,
  SelectionMode,
  ViewportPortal,
  useNodesInitialized,
  useReactFlow,
  useStore,
  useStoreApi,
  type FinalConnectionState,
  type NodeChange,
  type OnConnectEnd,
  type XYPosition,
} from "@xyflow/react";
import { LayoutTemplate, MousePointerClick, Play, Sparkles } from "lucide-react";
import { useResolvedTheme } from "../lib/theme";
import { useBundles } from "../store/bundles";
import { useEditor } from "../store/editor";
import { useGraph, type FlowEdge, type FlowNode, type FrameNode } from "../store/graph";
import { useWorkflows } from "../store/workflows";
import {
  addNode,
  canInsert,
  centeredAt,
  connect,
  insertDiff,
  insertPorts,
  isValidConnection,
  moveNodes,
  setEdgeHitTest,
} from "./commands";
import { FlowNodeView } from "./FlowNode";
import { FrameView } from "./FrameView";
import { nodesInFrame } from "./frames";
import { CanvasToolbar } from "./Toolbar";
import { RunEdge } from "./RunEdge";
import { FpsMeter } from "./FpsMeter";
import { snapBox, type Box } from "./guides";
import { GRID, NODE_WIDTH, nodeHeight } from "./layout";
import { QuickAdd } from "./QuickAdd";
import { mergeDiffs } from "../store/graph";
import { draggedKind } from "../components/Palette";
import { CopilotComposer, CopilotLauncher, DiffReview, DraftHint, IssuesPill } from "../components/Copilot";
import { reviewGraph, useCopilot } from "../store/copilot";

const nodeTypes = { flow: FlowNodeView, frame: FrameView };
/** What React Flow renders: frames (behind) and workflow nodes. */
type AnyNode = FlowNode | FrameNode;
const isFrame = (n: { type?: string }) => n.type === "frame";
const minimapColor = (n: AnyNode) => (isFrame(n) ? "var(--minimap-frame)" : "var(--minimap-node)");
const edgeTypes = { default: RunEdge };

/** Last pointer position over the canvas, in flow space (for paste and `/`). */
export const pointer: { flow: XYPosition | null } = { flow: null };

const snapPoint = (p: XYPosition): XYPosition => ({
  x: Math.round(p.x / GRID) * GRID,
  y: Math.round(p.y / GRID) * GRID,
});

/** The edge whose (wide, invisible) hit path contains a flow-space point. */
function edgeAt(p: XYPosition, root: HTMLElement | null): FlowEdge | null {
  if (!root) return null;
  const point = new DOMPoint(p.x, p.y);
  for (const path of root.querySelectorAll<SVGPathElement>(".react-flow__edge-interaction")) {
    if (path.isPointInStroke(point)) {
      const id = path.closest(".react-flow__edge")?.getAttribute("data-id");
      return useGraph.getState().edges.find((e) => e.id === id) ?? null;
    }
  }
  return null;
}

/** Highlights the edge a node would be inserted into (DOM only: no re-render). */
function markInsertTarget(root: HTMLElement | null, id: string | null) {
  root?.querySelectorAll(".react-flow__edge.is-insert-target").forEach((el) => el.classList.remove("is-insert-target"));
  if (id) root?.querySelector(`.react-flow__edge[data-id="${CSS.escape(id)}"]`)?.classList.add("is-insert-target");
}

function boxOf(n: FlowNode): Box {
  return {
    x: n.position.x,
    y: n.position.y,
    w: n.measured?.width ?? NODE_WIDTH,
    h: n.measured?.height ?? nodeHeight(1),
  };
}

/** Below this zoom, cards drop their text and shadows (same size, so
 * nothing re-measures): far cheaper to paint with hundreds on screen. */
const LOD_ZOOM = 0.35;

/** Sets `data-lod` on the canvas; re-renders only when the zoom crosses the threshold. */
function LodFlag({ target }: { target: React.RefObject<HTMLDivElement | null> }) {
  const low = useStore((s) => s.transform[2] < LOD_ZOOM);
  useEffect(() => {
    if (low) target.current?.setAttribute("data-lod", "low");
    else target.current?.removeAttribute("data-lod");
  }, [low, target]);
  return null;
}

export function EmptyCanvasView({
  busy,
  onDescribe,
  onTrySample,
  onBrowseTemplates,
}: {
  busy: boolean;
  onDescribe: () => void;
  onTrySample: () => void;
  onBrowseTemplates: () => void;
}) {
  return (
    <div className="pointer-events-none absolute inset-0 grid place-items-center">
      <div className="flex flex-col items-center gap-2 text-center">
        <div className="grid size-10 place-items-center rounded-lg border border-line bg-surface text-subtle shadow-pop">
          <MousePointerClick size={18} />
        </div>
        <p className="font-medium">Empty canvas</p>
        <p className="max-w-[300px] text-muted">
          Drag a node from the palette, press <kbd className="kbd">/</kbd> to add one, or describe what you want.
        </p>
        <div className="pointer-events-auto mt-2 flex flex-wrap items-center justify-center gap-2">
          <button type="button" className="describe-cta" onClick={onDescribe}>
            <Sparkles size={14} />
            Describe a workflow
            <kbd className="kbd">⌘J</kbd>
          </button>
          <button
            type="button"
            className="btn h-[34px] px-3"
            disabled={busy}
            onClick={onTrySample}
            data-try-sample-workflow
          >
            <Play size={13} />
            Try a sample workflow
          </button>
        </div>
        <button
          type="button"
          className="pointer-events-auto mt-1 inline-flex items-center gap-1.5 text-[12px] text-subtle underline-offset-2 hover:text-text hover:underline"
          onClick={onBrowseTemplates}
          data-browse-templates
        >
          <LayoutTemplate size={12} />
          Browse templates
        </button>
      </div>
    </div>
  );
}

export function Canvas() {
  const theme = useResolvedTheme();
  const workflowId = useWorkflows((s) => s.currentId);
  const graphNodes = useGraph((s) => s.nodes);
  const graphEdges = useGraph((s) => s.edges);
  const graphFrames = useGraph((s) => s.frames);
  const review = useCopilot((s) => s.review);
  const composing = useCopilot((s) => s.open);
  const fitRequest = useCopilot((s) => s.fitRequest);
  const sampleBusy = useBundles((s) => s.busy);
  // While a proposal is under review the canvas shows it, read-only.
  const { nodes, edges } = useMemo(() => {
    const g = review ? reviewGraph(review, graphNodes, graphEdges) : { nodes: graphNodes, edges: graphEdges };
    return { nodes: graphFrames.length ? [...graphFrames, ...g.nodes] : (g.nodes as AnyNode[]), edges: g.edges };
  }, [review, graphNodes, graphEdges, graphFrames]);
  const isEmpty = graphNodes.length === 0;
  // Fit only workflows that open with nodes: on an empty canvas React Flow
  // would otherwise fit (and pan away) as soon as the first node is dropped.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const fitOnOpen = useMemo(() => !isEmpty, [workflowId]);
  const guides = useEditor((s) => s.guides);
  const showFps = useEditor((s) => s.showFps);
  const rf = useReactFlow<AnyNode, FlowEdge>();
  const rfStore = useStoreApi<AnyNode, FlowEdge>();
  const wrapper = useRef<HTMLDivElement>(null);

  // Drag bookkeeping lives in refs so a drag never re-renders anything but
  // the nodes that move.
  const drag = useRef<{
    start: Map<string, XYPosition>;
    anchor: string;
    others: Box[];
    insertEdge: FlowEdge | null;
    /** Nodes inside a dragged frame, which move along with it. */
    carried: Map<string, string[]>;
  } | null>(null);
  const altDown = useRef(false);

  // **Edit this step** (#256): center the step once the canvas has measured
  // its nodes, after its own fit-on-open.
  const focusRequest = useEditor((s) => s.focusRequest);
  const nodesReady = useNodesInitialized();
  useEffect(() => {
    if (!focusRequest || !nodesReady) return;
    const t = setTimeout(() => {
      const node = rf.getInternalNode(focusRequest.id);
      if (node) {
        const { x, y } = node.internals.positionAbsolute;
        const w = node.measured.width ?? 0;
        const h = node.measured.height ?? 0;
        void rf.setCenter(x + w / 2, y + h / 2, { zoom: 1, duration: 360 });
      }
      useEditor.setState({ focusRequest: null });
    }, 120);
    return () => clearTimeout(t);
  }, [focusRequest, nodesReady, rf]);

  useEffect(() => {
    if (!fitRequest) return;
    const t = setTimeout(() => void rf.fitView({ duration: 360, padding: 0.2, maxZoom: 1 }), 60);
    return () => clearTimeout(t);
  }, [fitRequest, rf]);

  useEffect(() => {
    setEdgeHitTest((p) => edgeAt(p, wrapper.current));
    const onKey = (e: KeyboardEvent) => (altDown.current = e.altKey);
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKey);
    return () => {
      setEdgeHitTest(null);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keyup", onKey);
    };
  }, []);

  const onNodesChange = useCallback(
    (changes: NodeChange<AnyNode>[]) => {
      const d = drag.current;
      if (d) {
        // Snap the node under the pointer (to the grid or to alignment
        // guides) and move the rest of the selection by the same amount.
        const anchor = changes.find((c) => c.type === "position" && c.id === d.anchor && c.position);
        if (anchor?.type === "position" && anchor.position) {
          const node = rfStore.getState().nodeLookup.get(d.anchor);
          const raw = { ...anchor.position, w: node?.measured.width ?? NODE_WIDTH, h: node?.measured.height ?? 80 };
          if (altDown.current) {
            useEditor.getState().setGuides([]);
          } else {
            const zoom = rfStore.getState().transform[2];
            const { pos, guides } = snapBox(raw, d.others, zoom, GRID);
            const dx = pos.x - raw.x;
            const dy = pos.y - raw.y;
            for (const c of changes) {
              if (c.type === "position" && c.position && d.start.has(c.id)) {
                c.position = { x: c.position.x + dx, y: c.position.y + dy };
              }
            }
            useEditor.getState().setGuides(guides);
          }
        }
      }
      // Frames and workflow nodes live in separate lists.
      const frames = useGraph.getState().frames;
      const nodeChanges: NodeChange<FlowNode>[] = [];
      const frameChanges: NodeChange<FrameNode>[] = [];
      for (const c of changes) {
        const frame = "id" in c ? frames.some((f) => f.id === c.id) : "item" in c && isFrame(c.item);
        if (frame) frameChanges.push(c as NodeChange<FrameNode>);
        else nodeChanges.push(c as NodeChange<FlowNode>);
      }
      // Nodes inside a dragged frame follow it.
      if (d?.carried.size) {
        for (const c of frameChanges) {
          if (c.type !== "position" || !c.position) continue;
          const from = d.start.get(c.id);
          const inside = d.carried.get(c.id);
          if (!from || !inside) continue;
          const dx = c.position.x - from.x;
          const dy = c.position.y - from.y;
          for (const id of inside) {
            const p = d.start.get(id)!;
            nodeChanges.push({ type: "position", id, position: { x: p.x + dx, y: p.y + dy }, dragging: c.dragging });
          }
        }
      }
      if (nodeChanges.length) useGraph.getState().onNodesChange(nodeChanges);
      if (frameChanges.length) useGraph.getState().onFramesChange(frameChanges);
    },
    [rfStore],
  );

  const onNodeDragStart = useCallback((_: MouseEvent | TouchEvent, node: AnyNode, dragged: AnyNode[]) => {
    const ids = new Set(dragged.map((n) => n.id));
    const { nodes: all, frames } = useGraph.getState();
    // A dragged frame takes the nodes inside it along (unless they're
    // being dragged themselves).
    const carried = new Map<string, string[]>();
    const start = new Map(dragged.map((n) => [n.id, { ...n.position }]));
    for (const f of frames) {
      if (!ids.has(f.id)) continue;
      const inside = nodesInFrame(f, all).filter((n) => !ids.has(n.id));
      carried.set(f.id, inside.map((n) => n.id));
      for (const n of inside) start.set(n.id, { ...n.position });
    }
    // Only nodes near the viewport can be alignment targets; this keeps a
    // drag cheap on very large graphs.
    const { x, y, zoom } = rf.getViewport();
    const rect = wrapper.current?.getBoundingClientRect();
    const view = rect && { x: -x / zoom, y: -y / zoom, w: rect.width / zoom, h: rect.height / zoom };
    const others = all
      .filter((n) => !ids.has(n.id) && !start.has(n.id))
      .map(boxOf)
      .filter((b) => !view || (b.x < view.x + view.w && b.x + b.w > view.x && b.y < view.y + view.h && b.y + b.h > view.y));
    drag.current = {
      start,
      anchor: node.id,
      others,
      insertEdge: null,
      carried,
    };
  }, [rf]);

  const onNodeDrag = useCallback(
    (e: MouseEvent | TouchEvent, node: AnyNode, dragged: AnyNode[]) => {
      const d = drag.current;
      if (!d || dragged.length !== 1 || isFrame(node)) return;
      const { clientX, clientY } = "touches" in e ? e.touches[0] : e;
      const p = rf.screenToFlowPosition({ x: clientX, y: clientY });
      const hit = edgeAt(p, wrapper.current);
      const next = hit && canInsert(node.id, hit) ? hit : null;
      if (next?.id !== d.insertEdge?.id) {
        d.insertEdge = next;
        markInsertTarget(wrapper.current, next?.id ?? null);
      }
    },
    [rf],
  );

  const onNodeDragStop = useCallback(() => {
    const d = drag.current;
    drag.current = null;
    useEditor.getState().setGuides([]);
    markInsertTarget(wrapper.current, null);
    if (!d) return;
    let diff = moveNodes(d.start);
    const frames = useGraph.getState().frames;
    for (const f of frames) {
      const from = d.start.get(f.id);
      if (from && (from.x !== f.position.x || from.y !== f.position.y)) {
        diff.frames = { ...diff.frames, [f.id]: [{ ...f, position: from }, f] };
      }
    }
    let label = "Move";
    if (d.insertEdge) {
      const node = useGraph.getState().nodes.find((n) => n.id === d.anchor);
      const ins = node && insertDiff(node, d.insertEdge);
      if (ins) {
        diff = mergeDiffs(diff, ins);
        label = "Insert into edge";
      }
    }
    useGraph.getState().exec(label, diff);
  }, []);

  const onConnectEnd: OnConnectEnd = useCallback(
    (event, state: FinalConnectionState) => {
      if (state.isValid || state.toNode || !state.fromHandle?.id || !state.fromNode) return;
      const { clientX, clientY } = "changedTouches" in event ? event.changedTouches[0] : event;
      const rect = wrapper.current!.getBoundingClientRect();
      useEditor.getState().setQuickAdd({
        anchor: { x: clientX - rect.left, y: clientY - rect.top },
        at: rf.screenToFlowPosition({ x: clientX, y: clientY }),
        from: { nodeId: state.fromNode.id, portId: state.fromHandle.id, side: state.fromHandle.type },
      });
    },
    [rf],
  );

  // Palette → canvas. The kind travels in a module variable because
  // `dataTransfer` can't be read during dragover.
  const onDragOver = useCallback(
    (e: DragEvent) => {
      if (!draggedKind.current) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
      const p = rf.screenToFlowPosition({ x: e.clientX, y: e.clientY });
      const hit = edgeAt(p, wrapper.current);
      markInsertTarget(wrapper.current, hit && insertPorts(draggedKind.current, hit) ? hit.id : null);
    },
    [rf],
  );

  const onDrop = useCallback(
    (e: DragEvent) => {
      const kind = draggedKind.current;
      markInsertTarget(wrapper.current, null);
      if (!kind) return;
      e.preventDefault();
      const p = rf.screenToFlowPosition({ x: e.clientX, y: e.clientY });
      addNode(kind, snapPoint(centeredAt(kind, p)), p);
    },
    [rf],
  );

  const onMouseMove = useCallback(
    (e: ReactMouseEvent) => {
      pointer.flow = rf.screenToFlowPosition({ x: e.clientX, y: e.clientY });
    },
    [rf],
  );

  return (
    <div
      ref={wrapper}
      className="relative min-w-0 flex-1"
      onDragOver={onDragOver}
      onDragLeave={() => markInsertTarget(wrapper.current, null)}
      onDrop={onDrop}
      onMouseMove={onMouseMove}
      onMouseLeave={() => (pointer.flow = null)}
    >
      <ReactFlow<AnyNode, FlowEdge>
        key={workflowId ?? "none"}
        nodes={nodes}
        edges={edges}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        onNodesChange={onNodesChange}
        onEdgesChange={useGraph.getState().onEdgesChange}
        onConnect={connect}
        isValidConnection={isValidConnection}
        onConnectEnd={onConnectEnd}
        onNodeDragStart={onNodeDragStart}
        onNodeDrag={onNodeDrag}
        onNodeDragStop={onNodeDragStop}
        colorMode={theme}
        fitView={fitOnOpen}
        fitViewOptions={{ maxZoom: 1, padding: 0.2 }}
        minZoom={0.1}
        maxZoom={2}
        // Figma/Linear-style: drag on empty canvas box-selects, scroll pans,
        // pinch zooms, Space+drag or middle/right drag pans.
        selectionOnDrag
        selectionMode={SelectionMode.Partial}
        panOnDrag={[1, 2]}
        panOnScroll
        zoomOnPinch
        deleteKeyCode={null}
        selectionKeyCode={null}
        multiSelectionKeyCode={["Meta", "Shift"]}
        connectionRadius={24}
        onlyRenderVisibleElements={!review}
        nodesDraggable={!review}
        nodesConnectable={!review}
        elementsSelectable={!review}
        className={review ? "is-reviewing" : undefined}
      >
        <LodFlag target={wrapper} />
        <Background variant={BackgroundVariant.Dots} gap={GRID} size={1.2} color="var(--canvas-dot)" />
        {!isEmpty && <MiniMap
          pannable
          zoomable
          className="flow-minimap"
          maskColor="var(--minimap-mask)"
          nodeColor={minimapColor}
          nodeBorderRadius={3}
        />}
        <ViewportPortal>
          {guides.map((g, i) => (
            <div
              key={i}
              className="flow-guide"
              style={
                g.axis === "x"
                  ? { left: g.at, top: g.from, height: g.to - g.from }
                  : { top: g.at, left: g.from, width: g.to - g.from }
              }
              data-axis={g.axis}
            />
          ))}
        </ViewportPortal>
      </ReactFlow>

      <QuickAdd />
      {!review && !isEmpty && <CanvasToolbar />}
      {showFps && <FpsMeter />}

      {isEmpty && !composing && (
        <EmptyCanvasView
          busy={sampleBusy}
          onDescribe={() => useCopilot.getState().openComposer("describe")}
          onTrySample={() => void useBundles.getState().useSampleWorkflow()}
          onBrowseTemplates={() => void useBundles.getState().openGallery()}
        />
      )}

      <IssuesPill />
      <CopilotLauncher />
      <CopilotComposer />
      <DraftHint />
      <DiffReview />
    </div>
  );
}
