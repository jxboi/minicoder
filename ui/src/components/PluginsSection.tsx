import { useEffect, useRef, useState } from "react";
import { AlertTriangle, Puzzle, Upload } from "lucide-react";
import clsx from "clsx";
import { realBackend } from "../lib/ipc";
import { nodeIcon } from "../lib/icons";
import { CATEGORY_LABELS, type PluginInfo } from "../lib/types";
import { usePlugins } from "../store/plugins";

/** Settings → Plugins: installed plugins and their nodes, any that failed
 * to load, and installing one from a `.wasm` file. */
export function PluginsSection() {
  const list = usePlugins((s) => s.list);
  const loaded = usePlugins((s) => s.loaded);
  const busy = usePlugins((s) => s.busy);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    void usePlugins.getState().load();
  }, []);
  if (!loaded) return <div className="h-40" />;
  return (
    <div className="flex flex-col gap-6">
      <p className="text-[12.5px] leading-relaxed text-muted">
        {realBackend
          ? "Plugins add node types without updating the app. Each is a sandboxed WebAssembly component: it can reach the network only through a connection you choose, and files only in Minicoder's folders. A plugin that crashes or runs too long fails its node, never the app."
          : "Browser preview: plugins run on the real backend. Use pnpm dev:ui or the desktop app to install them."}
      </p>
      <div className="flex flex-col gap-3">
        {list.map((p) => (
          <PluginCard key={p.id} plugin={p} />
        ))}
        <input
          ref={input}
          type="file"
          accept=".wasm,application/wasm"
          className="hidden"
          data-plugin-file
          onChange={(e) => {
            const file = e.target.files?.[0];
            e.target.value = "";
            if (file) void usePlugins.getState().install(file);
          }}
        />
        <button
          onClick={() => input.current?.click()}
          disabled={busy || !realBackend}
          className="btn h-9 justify-center gap-1.5 border-dashed text-muted disabled:opacity-50"
        >
          <Upload size={14} /> {busy ? "Checking the plugin…" : "Install from a .wasm file"}
        </button>
      </div>
    </div>
  );
}

function PluginCard({ plugin }: { plugin: PluginInfo }) {
  const [confirming, setConfirming] = useState(false);
  const failed = !!plugin.error;
  return (
    <section className="rounded-lg border border-line" data-plugin={plugin.id}>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">{failed ? <AlertTriangle size={13} /> : <Puzzle size={13} />}</span>
        <div className="min-w-0 flex-1">
          <div className="flex items-baseline gap-2">
            <span className="truncate text-[13px] font-medium">{plugin.name}</span>
            {plugin.version && <span className="font-mono text-[11px] text-subtle">v{plugin.version}</span>}
          </div>
          <div className="truncate text-[12px] text-muted">
            {failed ? plugin.file : plugin.description || plugin.id}
          </div>
        </div>
        <span className="key-status" data-ready={!failed}>
          <span className="key-status-dot" />
          {failed ? "Didn't load" : `${plugin.nodes.length} node${plugin.nodes.length === 1 ? "" : "s"}`}
        </span>
      </div>
      <div className="flex flex-col gap-2 border-t border-line px-4 py-3">
        {failed ? (
          <div className="rounded-md bg-hover px-3 py-2 text-[12px] text-[var(--danger)]" data-plugin-error>
            {plugin.error}
          </div>
        ) : (
          <ul className="flex flex-col gap-1.5">
            {plugin.nodes.map((n) => {
              const Icon = nodeIcon(n.icon, n.kind);
              return (
                <li key={n.kind} className="flex items-start gap-2.5 text-[12px]">
                  <span className="flow-node-icon mt-px grid size-5 shrink-0 place-items-center rounded-[5px]" data-category={n.category}>
                    <Icon size={12} />
                  </span>
                  <div className="min-w-0">
                    <div>
                      <span className="font-medium">{n.label}</span>
                      <span className="text-subtle"> · {CATEGORY_LABELS[n.category]}</span>
                    </div>
                    <div className="truncate font-mono text-[11px] text-subtle">{n.kind}</div>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
        <div className="flex items-center justify-between gap-2 pt-1">
          <span className="truncate font-mono text-[11px] text-subtle">
            {plugin.file || "in memory"} · {formatSize(plugin.size)}
          </span>
          <button
            onClick={() => (confirming ? void usePlugins.getState().remove(plugin.id) : setConfirming(true))}
            onBlur={() => setConfirming(false)}
            className={clsx("btn h-[30px]", confirming ? "text-[var(--danger)]" : "text-muted")}
          >
            {confirming ? "Click again to remove" : "Remove"}
          </button>
        </div>
      </div>
    </section>
  );
}

function formatSize(bytes: number): string {
  return bytes >= 1 << 20 ? `${(bytes / (1 << 20)).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`;
}
