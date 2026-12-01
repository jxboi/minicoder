import { SlidersHorizontal } from "lucide-react";

export function Inspector() {
  return (
    <aside className="flex w-[300px] shrink-0 flex-col border-l border-line bg-surface">
      <div className="flex h-10 items-center border-b border-line px-3 font-medium">Inspector</div>
      <div className="grid flex-1 place-items-center p-6 text-center">
        <div className="flex flex-col items-center gap-2">
          <SlidersHorizontal size={18} className="text-subtle" />
          <p className="text-muted">Select a node to configure it.</p>
        </div>
      </div>
    </aside>
  );
}
