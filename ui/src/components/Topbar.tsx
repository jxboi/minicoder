import { ChevronRight, Command as CommandIcon, Play, Redo2, Undo2 } from "lucide-react";
import clsx from "clsx";
import { useApp, type Mode } from "../store/app";
import { useEditor } from "../store/editor";
import { useGraph } from "../store/graph";
import { useWorkflows, type SaveState } from "../store/workflows";
import { InlineName } from "./InlineName";

const MODES: { value: Mode; label: string }[] = [
  { value: "editor", label: "Editor" },
  { value: "preview", label: "Preview" },
];

const SAVE_LABEL: Record<SaveState, string> = {
  saved: "Saved",
  pending: "Edited",
  saving: "Saving…",
  error: "Not saved",
};

export function Topbar() {
  const mode = useApp((s) => s.mode);
  const setMode = useApp((s) => s.setMode);
  const name = useWorkflows((s) => s.list.find((w) => w.id === s.currentId)?.name ?? "");
  const currentId = useWorkflows((s) => s.currentId);
  const saveState = useWorkflows((s) => s.saveState);
  const canUndo = useGraph((s) => s.past.length > 0);
  const canRedo = useGraph((s) => s.future.length > 0);
  const renaming = useEditor((s) => s.renaming);

  return (
    <header
      data-tauri-drag-region
      className="grid h-11 shrink-0 grid-cols-[1fr_auto_1fr] items-center gap-3 border-b border-line bg-bg px-3"
    >
      <div data-tauri-drag-region className="flex min-w-0 items-center gap-1 text-muted">
        <span>Workflows</span>
        <ChevronRight size={13} className="shrink-0 text-subtle" />
        <InlineName
          value={name}
          editing={renaming}
          onEditingChange={(v) => useEditor.setState({ renaming: v })}
          onCommit={(n) => currentId && void useWorkflows.getState().rename(currentId, n)}
          className="text-text"
        />
        <span
          className={clsx(
            "ml-2 flex shrink-0 items-center gap-1.5 text-[11.5px] transition-opacity",
            saveState === "error" ? "text-[var(--danger)]" : "text-subtle",
          )}
          title={saveState === "error" ? "The last save failed; it will retry on your next edit." : undefined}
        >
          <span className="save-dot" data-state={saveState} />
          {SAVE_LABEL[saveState]}
        </span>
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

      <div data-tauri-drag-region className="flex items-center justify-end gap-1">
        <IconButton title="Undo (⌘Z)" disabled={!canUndo} onClick={() => useGraph.getState().undo()}>
          <Undo2 size={14} />
        </IconButton>
        <IconButton title="Redo (⇧⌘Z)" disabled={!canRedo} onClick={() => useGraph.getState().redo()}>
          <Redo2 size={14} />
        </IconButton>
        <button
          onClick={() => useEditor.getState().setPaletteOpen(true)}
          className="mx-1 flex h-7 items-center gap-1.5 rounded-md border border-line px-2 text-muted transition-colors hover:bg-hover hover:text-text"
          title="Command menu"
        >
          <CommandIcon size={12} />
          <span className="text-[12px]">K</span>
        </button>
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

function IconButton({
  children,
  ...props
}: React.ButtonHTMLAttributes<HTMLButtonElement> & { children: React.ReactNode }) {
  return (
    <button
      {...props}
      className="grid size-7 place-items-center rounded-md text-muted transition-colors hover:bg-hover hover:text-text disabled:pointer-events-none disabled:opacity-35"
    >
      {children}
    </button>
  );
}
