import { useEffect, useMemo, useRef } from "react";
import { Command } from "cmdk";
import { nodeIcon } from "../lib/icons";
import { nodeSearchKeywords } from "../lib/node-search";
import { CATEGORY_LABELS, CATEGORY_ORDER, PORT_TYPE_LABELS } from "../lib/types";
import { useCatalog } from "../store/catalog";
import { useEditor } from "../store/editor";
import { addConnected, addNode, centeredAt, kindsFor, portOf } from "./commands";
import { GRID } from "./layout";

const snap = (v: number) => Math.round(v / GRID) * GRID;

/** The `/` menu, also opened by dropping a dragged port on empty canvas. */
export function QuickAdd() {
  const state = useEditor((s) => s.quickAdd);
  const close = () => useEditor.getState().setQuickAdd(null);
  const catalog = useCatalog((s) => s.list);
  const box = useRef<HTMLDivElement>(null);

  const fromPort = state?.from && portOf(state.from.nodeId, state.from.side, state.from.portId);
  const items = useMemo(
    () => (state?.from && fromPort ? kindsFor(catalog, state.from.side, fromPort.type) : catalog),
    [catalog, state?.from, fromPort],
  );

  useEffect(() => {
    if (!state) return;
    const onDown = (e: PointerEvent) => {
      if (!box.current?.contains(e.target as Node)) close();
    };
    window.addEventListener("pointerdown", onDown, true);
    return () => window.removeEventListener("pointerdown", onDown, true);
  }, [state]);

  if (!state) return null;

  const pick = (kind: string) => {
    close();
    if (state.from) addConnected(kind, state.at, state.from);
    else {
      const p = centeredAt(kind, state.at);
      addNode(kind, { x: snap(p.x), y: snap(p.y) });
    }
  };

  // Keep the menu inside the canvas.
  const parent = box.current?.parentElement?.getBoundingClientRect();
  const left = Math.min(state.anchor.x, (parent?.width ?? 9999) - 288);
  const top = Math.min(state.anchor.y, (parent?.height ?? 9999) - 340);

  return (
    <div
      ref={box}
      className="pop-in absolute z-20 w-[272px] overflow-hidden rounded-lg border border-line bg-surface shadow-pop"
      style={{ left: Math.max(8, left), top: Math.max(8, top) }}
    >
      <Command
        loop
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.stopPropagation();
            close();
          }
        }}
      >
        <div className="flex items-center gap-2 border-b border-line px-3">
          <Command.Input
            autoFocus
            placeholder={fromPort ? `Add node for ${PORT_TYPE_LABELS[fromPort.type]} ${state.from?.side === "source" ? "output" : "input"}…` : "Add node…"}
            className="h-9 min-w-0 flex-1 bg-transparent outline-none placeholder:text-subtle"
          />
        </div>
        <Command.List className="max-h-[288px] overflow-y-auto p-1">
          <Command.Empty className="px-2 py-3 text-muted">No compatible nodes.</Command.Empty>
          {CATEGORY_ORDER.map((cat) => {
            const group = items.filter((d) => d.category === cat);
            if (!group.length) return null;
            return (
              <Command.Group key={cat} heading={CATEGORY_LABELS[cat]}>
                {group.map((d) => {
                  const Icon = nodeIcon(d.icon, d.kind);
                  return (
                    <Command.Item
                      key={d.kind}
                      value={`${d.label} ${d.kind}`}
                      keywords={nodeSearchKeywords(d)}
                      onSelect={() => pick(d.kind)}
                      className="cmd-item"
                    >
                      <span className="flow-node-icon grid size-5 place-items-center rounded-[5px]" data-category={d.category}>
                        <Icon size={12} />
                      </span>
                      <span className="truncate">{d.label}</span>
                    </Command.Item>
                  );
                })}
              </Command.Group>
            );
          })}
        </Command.List>
      </Command>
    </div>
  );
}
