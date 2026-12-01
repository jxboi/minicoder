import { ChevronRight, Play } from "lucide-react";
import clsx from "clsx";
import { useApp, type Mode } from "../store/app";

const MODES: { value: Mode; label: string }[] = [
  { value: "editor", label: "Editor" },
  { value: "preview", label: "Preview" },
];

export function Topbar() {
  const mode = useApp((s) => s.mode);
  const setMode = useApp((s) => s.setMode);

  return (
    <header
      data-tauri-drag-region
      className="grid h-11 shrink-0 grid-cols-[1fr_auto_1fr] items-center border-b border-line bg-bg px-3"
    >
      <div data-tauri-drag-region className="flex min-w-0 items-center gap-1 text-muted">
        <span>Workflows</span>
        <ChevronRight size={13} className="text-subtle" />
        <span className="truncate text-text">Untitled workflow</span>
      </div>

      <div className="flex rounded-md bg-hover p-0.5">
        {MODES.map(({ value, label }) => (
          <button
            key={value}
            onClick={() => setMode(value)}
            className={clsx(
              "h-6 rounded-[5px] px-3 font-medium transition-colors",
              mode === value
                ? "bg-surface text-text shadow-[0_0_0_1px_var(--line)]"
                : "text-muted hover:text-text",
            )}
          >
            {label}
          </button>
        ))}
      </div>

      <div data-tauri-drag-region className="flex justify-end">
        <button
          disabled
          title="Running workflows arrives with the engine (M2)"
          className="flex h-7 items-center gap-1.5 rounded-md bg-accent px-2.5 font-medium text-accent-fg transition-colors hover:bg-accent-hover disabled:opacity-50"
        >
          <Play size={12} fill="currentColor" />
          Run
        </button>
      </div>
    </header>
  );
}
