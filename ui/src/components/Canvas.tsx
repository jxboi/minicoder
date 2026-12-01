import { Background, BackgroundVariant, ReactFlow, ReactFlowProvider } from "@xyflow/react";
import { MousePointerClick } from "lucide-react";
import { useResolvedTheme } from "../lib/theme";

export function Canvas() {
  const theme = useResolvedTheme();

  return (
    <div className="relative min-w-0 flex-1">
      <ReactFlowProvider>
        <ReactFlow nodes={[]} edges={[]} colorMode={theme} minZoom={0.2} maxZoom={2}>
          <Background variant={BackgroundVariant.Dots} gap={20} size={1.2} color="var(--canvas-dot)" />
        </ReactFlow>
      </ReactFlowProvider>

      <div className="pointer-events-none absolute inset-0 grid place-items-center">
        <div className="flex flex-col items-center gap-2 text-center">
          <div className="grid size-10 place-items-center rounded-lg border border-line bg-surface text-subtle shadow-pop">
            <MousePointerClick size={18} />
          </div>
          <p className="font-medium">Empty canvas</p>
          <p className="max-w-[240px] text-muted">Nodes you add from the palette will appear here.</p>
        </div>
      </div>
    </div>
  );
}
