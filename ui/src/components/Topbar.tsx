import { useEffect, useRef, useState } from "react";
import { ChevronRight, Command as CommandIcon, Download, MoreHorizontal, Play, Redo2, Square, Undo2 } from "lucide-react";
import { useBundles } from "../store/bundles";
import { formatDuration } from "../canvas/FlowNode";
import { modalOpen } from "../lib/modal";
import { isActive, useRun, useStaleResult } from "../store/run";
import { runFromForm, usePreview } from "../store/preview";
import clsx from "clsx";
import { useApp, type Mode } from "../store/app";
import { useEditor } from "../store/editor";
import { useGraph } from "../store/graph";
import { useWorkflows, type SaveState } from "../store/workflows";
import { InlineName } from "./InlineName";
import { RoutineButton } from "./Routine";
import { TriggerToggle } from "./Triggers";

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
    <div className="topbar-shell shrink-0">
      <header
        data-tauri-drag-region
        className="topbar grid h-11 grid-cols-[1fr_auto_1fr] items-center gap-3 border-b border-line bg-bg px-3"
      >
      <div data-tauri-drag-region className="topbar-left flex min-w-0 items-center gap-1 text-muted">
        <span className="topbar-crumb shrink-0">Workflows</span>
        <ChevronRight size={13} className="topbar-crumb shrink-0 text-subtle" />
        <InlineName
          value={name}
          editing={renaming}
          onEditingChange={(v) => useEditor.setState({ renaming: v })}
          onCommit={(n) => currentId && void useWorkflows.getState().rename(currentId, n)}
          className="text-text"
        />
        <span
          className={clsx(
            "ml-1.5 flex shrink-0 items-center gap-1.5 text-[11.5px] transition-opacity",
            saveState === "error" ? "text-[var(--danger)]" : "text-subtle",
          )}
          title={SAVE_LABEL[saveState]}
        >
          <span className="save-dot" data-state={saveState} aria-label={SAVE_LABEL[saveState]} />
          <span className="topbar-save-label whitespace-nowrap">{SAVE_LABEL[saveState]}</span>
          {saveState === "error" && (
            <button className="whitespace-nowrap underline" onClick={() => void useWorkflows.getState().flush()}>Retry save</button>
          )}
        </span>
      </div>

      <div className="topbar-modes flex shrink-0 rounded-md bg-hover p-0.5">
        {MODES.map(({ value, label }) => (
          <button
            key={value}
            onClick={() => setMode(value)}
            className={clsx(
              "topbar-mode-btn h-6 whitespace-nowrap rounded-[5px] px-3 font-medium transition-colors",
              mode === value
                ? "bg-surface text-text shadow-[0_0_0_1px_var(--line)]"
                : "text-muted hover:text-text",
            )}
          >
            {label}
          </button>
        ))}
      </div>

      <div data-tauri-drag-region className="topbar-right flex shrink-0 items-center justify-end gap-1">
        <ContinueSetupButton currentId={currentId} />
        <span className="topbar-inline-actions flex items-center gap-1">
          <IconButton title="Undo (⌘Z)" disabled={!canUndo} onClick={() => useGraph.getState().undo()}>
            <Undo2 size={14} />
          </IconButton>
          <IconButton title="Redo (⇧⌘Z)" disabled={!canRedo} onClick={() => useGraph.getState().redo()}>
            <Redo2 size={14} />
          </IconButton>
          <IconButton
            title="Export as a .minicoder file (saved tests stay on this machine)"
            disabled={!currentId}
            onClick={() => currentId && void useBundles.getState().exportWorkflow(currentId)}
          >
            <Download size={14} />
          </IconButton>
        </span>
        <OverflowActions currentId={currentId} canUndo={canUndo} canRedo={canRedo} />
        <button
          onClick={() => useEditor.getState().setPaletteOpen(true)}
          className="topbar-cmd mx-0.5 flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border border-line px-2 text-muted transition-colors hover:bg-hover hover:text-text"
          title="Command menu (⌘K)"
          aria-label="Command menu"
        >
          <CommandIcon size={12} />
          <span className="topbar-wide-label text-[12px]">K</span>
        </button>
        <TriggerToggle />
        <RoutineButton />
        <RunControl />
      </div>
      </header>
    </div>
  );
}

/** Compact overflow menu for lower-priority editing/export actions when
 * the top bar is narrow (e.g. at the 960 px minimum window width). */
function OverflowActions({
  currentId,
  canUndo,
  canRedo,
}: {
  currentId: string | null;
  canUndo: boolean;
  canRedo: boolean;
}) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => !root.current?.contains(e.target as Node) && setOpen(false);
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || modalOpen()) return;
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
      trigger.current?.focus();
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [open]);

  return (
    <div ref={root} className="topbar-overflow relative">
      <button
        ref={trigger}
        type="button"
        aria-expanded={open}
        aria-haspopup="menu"
        aria-label="More workflow actions"
        title="More workflow actions"
        onClick={() => setOpen((v) => !v)}
        className="grid size-7 place-items-center rounded-md text-muted transition-colors hover:bg-hover hover:text-text"
      >
        <MoreHorizontal size={14} />
      </button>
      {open && (
        <div role="menu" aria-label="Workflow actions" className="trigger-popover topbar-overflow-menu pop-in flex flex-col gap-0.5 p-1">
          <button
            type="button"
            role="menuitem"
            disabled={!canUndo}
            onClick={() => {
              setOpen(false);
              useGraph.getState().undo();
            }}
            className="topbar-menu-item"
          >
            <Undo2 size={13} />
            <span className="flex-1 text-left">Undo</span>
            <kbd className="kbd">⌘Z</kbd>
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!canRedo}
            onClick={() => {
              setOpen(false);
              useGraph.getState().redo();
            }}
            className="topbar-menu-item"
          >
            <Redo2 size={13} />
            <span className="flex-1 text-left">Redo</span>
            <kbd className="kbd">⇧⌘Z</kbd>
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!currentId}
            onClick={() => {
              setOpen(false);
              if (currentId) void useBundles.getState().exportWorkflow(currentId);
            }}
            className="topbar-menu-item"
          >
            <Download size={13} />
            <span className="flex-1 text-left">Export .minicoder…</span>
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!currentId}
            onClick={() => {
              setOpen(false);
              if (currentId) void useBundles.getState().reviewTests(currentId);
            }}
            className="topbar-menu-item"
          >
            <Download size={13} />
            <span className="flex-1 text-left">Export with saved tests…</span>
          </button>
        </div>
      )}
    </div>
  );
}

const RESULT_LABEL = { succeeded: "Succeeded", failed: "Failed", cancelled: "Cancelled" } as const;

/** The top bar's Run: primary in the Editor, quiet in Preview, where the
 * Inputs pane's Run is the one primary action (#277). Same action and ⌘↵. */
export function TopRunButtonView({ quiet, disabled, onRun }: { quiet: boolean; disabled: boolean; onRun: () => void }) {
  return (
    <button
      onClick={onRun}
      disabled={disabled}
      title="Run the workflow (⌘↵)"
      data-top-run={quiet ? "quiet" : "primary"}
      className={
        quiet
          ? "flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border border-line-strong bg-surface px-2.5 font-medium transition-colors hover:bg-hover disabled:opacity-50"
          : "flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md bg-accent px-2.5 font-medium text-accent-fg transition-colors hover:bg-accent-hover disabled:opacity-50"
      }
    >
      <Play size={12} fill="currentColor" className={quiet ? "text-muted" : undefined} />
      Run
      <kbd className="topbar-wide-label ml-0.5 text-[11px] font-normal opacity-70">⌘↵</kbd>
    </button>
  );
}

/** Run / Stop, and the last run's outcome. */
function RunControl() {
  const status = useRun((s) => s.status);
  const durationMs = useRun((s) => s.durationMs);
  const error = useRun((s) => s.error);
  const nodeCount = useGraph((s) => s.nodes.length);
  const running = isActive(status);
  const stale = useStaleResult();
  // Preview's Inputs pane has its own primary Run, so this one steps back
  // there; the Editor keeps it primary (#277).
  const quiet = useApp((s) => s.mode === "preview");

  const showFailure = () => {
    const failed = Object.entries(useRun.getState().nodes).find(([, n]) => n.status === "failed");
    if (!failed) {
      if (error) useApp.getState().setMode("preview");
      return;
    }
    if (useApp.getState().mode === "preview") usePreview.setState({ selected: failed[0], opened: null });
    else useGraph.getState().setSelection([failed[0]]);
  };

  return (
    <div className="topbar-run flex shrink-0 items-center gap-2">
      {stale && (
        <span role="status" className="whitespace-nowrap text-[12px] text-muted" title="Run the edited workflow to refresh its results">
          Draft changed<span className="topbar-wide-label"> since last run</span>
        </span>
      )}
      {/* Preview's result header already shows success and its duration, so
          the top bar repeats only outcomes it can act on there (#332). */}
      {!stale && status in RESULT_LABEL && !(quiet && status === "succeeded") && (
        <button
          onClick={showFailure}
          title={error ?? undefined}
          className="run-result pop-in flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md px-2 text-[12px] text-muted hover:bg-hover"
          data-status={status}
        >
          <span className="run-mark" data-status={status === "succeeded" ? "done" : status} />
          {RESULT_LABEL[status as keyof typeof RESULT_LABEL]}
          <span className="topbar-wide-label text-subtle tabular-nums">{formatDuration(durationMs)}</span>
        </button>
      )}
      {status === "waiting" && (
        <button
          onClick={() => {
            useApp.getState().setMode("preview");
            usePreview.setState({ opened: null, comparing: null });
          }}
          title="The run is paused on an approval or a webhook; answer it in Preview"
          className="run-result pop-in flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md px-2 text-[12px] text-muted hover:bg-hover"
        >
          <span className="run-mark" data-status="waiting" />
          Waiting
        </button>
      )}
      {running ? (
        <button
          onClick={() => void useRun.getState().cancel()}
          title="Stop the run (⌘.)"
          className="flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border border-line-strong bg-surface px-2.5 font-medium transition-colors hover:bg-hover"
        >
          <span className="run-mark" data-status="running" />
          Stop
          <Square size={10} fill="currentColor" className="text-muted" />
        </button>
      ) : (
        <TopRunButtonView quiet={quiet} disabled={nodeCount === 0} onRun={runFromForm} />
      )}
    </div>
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

/** **Continue setup** while an imported workflow's checklist is open (#318). */
function ContinueSetupButton({ currentId }: { currentId: string | null }) {
  const pending = useBundles((s) => (currentId ? s.pendingSetup[currentId] : undefined));
  const showing = useBundles((s) => !!s.report);
  if (!currentId || !pending || showing) return null;
  const left = pending.templateId === "register-patron" ? 3 - pending.done.length : null;
  return (
    <button
      className="btn h-7 shrink-0 whitespace-nowrap text-[12px]"
      onClick={() => useBundles.getState().continueSetup(currentId)}
      title="Reopen this workflow's setup checklist"
      data-continue-setup
    >
      Continue setup{left != null && left > 0 ? ` · ${left} left` : ""}
    </button>
  );
}
