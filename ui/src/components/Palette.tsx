import { useMemo, useState, type DragEvent } from "react";
import { useReactFlow } from "@xyflow/react";
import { Search } from "lucide-react";
import { addAtCenter } from "../canvas/actions";
import { NODE_WIDTH } from "../canvas/layout";
import { nodeIcon } from "../lib/icons";
import { nodeSearchKeywords } from "../lib/node-search";
import { CATEGORY_LABELS, CATEGORY_ORDER, type NodeDescriptor } from "../lib/types";
import { useCatalog } from "../store/catalog";
import type { FlowEdge, FlowNode } from "../store/graph";

/** The kind being dragged from the palette (dataTransfer is unreadable
 * during dragover, and the canvas wants to preview edge insertion). */
export const draggedKind: { current: string | null } = { current: null };

/** A drag ghost that looks like the node header, not a palette row. */
function setGhost(e: DragEvent, d: NodeDescriptor, source: HTMLElement) {
  const ghost = document.createElement("div");
  ghost.className = "drag-ghost";
  ghost.dataset.category = d.category;
  ghost.style.width = `${NODE_WIDTH}px`;
  const icon = source.querySelector("svg")?.cloneNode(true);
  const tile = document.createElement("span");
  tile.className = "flow-node-icon";
  if (icon) tile.append(icon);
  const label = document.createElement("span");
  label.textContent = d.label;
  ghost.append(tile, label);
  document.body.append(ghost);
  e.dataTransfer.setDragImage(ghost, NODE_WIDTH / 2, 20);
  requestAnimationFrame(() => ghost.remove());
}

const words = (s: string) => s.toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);

export function Palette() {
  const nodes = useCatalog((s) => s.list);
  const error = useCatalog((s) => s.error);
  const [query, setQuery] = useState("");
  const rf = useReactFlow<FlowNode, FlowEdge>();

  const index = useMemo(
    () => nodes.map((n) => ({ node: n, words: words([n.label, ...nodeSearchKeywords(n)].join(" ")) })),
    [nodes],
  );

  const groups = useMemo(() => {
    // Every typed word must start some word of the node, so "ai" finds the
    // AI category rather than "w-ai-t" or "Rh-ai".
    const terms = words(query);
    const hits = index
      .filter(({ words: ws }) => terms.every((t) => ws.some((w) => w.startsWith(t))))
      .map(({ node }) => node);
    return CATEGORY_ORDER.map((cat) => ({
      cat,
      items: hits.filter((n) => n.category === cat),
    })).filter((g) => g.items.length > 0);
  }, [index, query]);

  return (
    <aside className="flex w-[248px] shrink-0 flex-col border-r border-line bg-surface">
      <div className="p-2">
        <label className="flex h-8 items-center gap-2 rounded-md border border-line bg-bg px-2 text-subtle focus-within:border-line-strong">
          <Search size={13} />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search nodes"
            spellCheck={false}
            autoCorrect="off"
            autoCapitalize="off"
            className="min-w-0 flex-1 bg-transparent text-text outline-none placeholder:text-subtle"
          />
        </label>
      </div>

      <div className="flex-1 overflow-y-auto px-2 pb-3">
        {error && <p className="px-2 py-4 text-muted">{error}</p>}
        {!error && nodes.length > 0 && groups.length === 0 && (
          <p className="px-2 py-4 text-muted">No nodes match “{query}”.</p>
        )}
        {groups.map(({ cat, items }) => (
          <section key={cat} className="pt-2">
            <h3 className="px-2 pb-1 text-[11px] font-medium text-subtle">
              {CATEGORY_LABELS[cat]}
            </h3>
            {items.map((n) => {
              const Icon = nodeIcon(n.icon, n.kind);
              const plugin = n.kind.startsWith("plugin.");
              return (
                <div
                  key={n.kind}
                  data-kind={n.kind}
                  title={n.description}
                  draggable
                  data-category={n.category}
                  onDragStart={(e) => {
                    draggedKind.current = n.kind;
                    e.dataTransfer.effectAllowed = "copy";
                    e.dataTransfer.setData("application/x-minicoder-node", n.kind);
                    setGhost(e, n, e.currentTarget);
                  }}
                  onDragEnd={() => (draggedKind.current = null)}
                  onClick={() => addAtCenter(rf, n.kind)}
                  className="group flex h-8 cursor-grab items-center gap-2.5 rounded-md px-2 transition-colors hover:bg-hover active:cursor-grabbing"
                >
                  <span className="flow-node-icon grid size-5 place-items-center rounded-[5px]">
                    <Icon size={12} />
                  </span>
                  <span className="truncate">{n.label}</span>
                  {plugin && (
                    <span className="ml-auto shrink-0 rounded px-1 text-[10px] text-subtle ring-1 ring-line" title="From a plugin (Settings → Plugins)">
                      Plugin
                    </span>
                  )}
                </div>
              );
            })}
          </section>
        ))}
      </div>
    </aside>
  );
}
