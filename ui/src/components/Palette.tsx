import { useEffect, useMemo, useState } from "react";
import { Search } from "lucide-react";
import { getNodeCatalog } from "../lib/ipc";
import { nodeIcon } from "../lib/icons";
import { CATEGORY_LABELS, CATEGORY_ORDER, type NodeDescriptor } from "../lib/types";

const words = (s: string) => s.toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);

export function Palette() {
  const [nodes, setNodes] = useState<NodeDescriptor[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");

  useEffect(() => {
    getNodeCatalog().then(setNodes, (e: Error) => setError(e.message));
  }, []);

  const index = useMemo(
    () => nodes.map((n) => ({ node: n, words: words(`${n.label} ${n.description} ${CATEGORY_LABELS[n.category]}`) })),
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
              const Icon = nodeIcon(n.icon);
              return (
                <div
                  key={n.kind}
                  title={n.description}
                  className="group flex h-8 items-center gap-2.5 rounded-md px-2 transition-colors hover:bg-hover"
                >
                  <span className="grid size-5 place-items-center rounded-[5px] border border-line bg-bg text-muted group-hover:text-text">
                    <Icon size={12} />
                  </span>
                  <span className="truncate">{n.label}</span>
                </div>
              );
            })}
          </section>
        ))}
      </div>
    </aside>
  );
}
