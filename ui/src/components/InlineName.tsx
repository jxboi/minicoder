import { useEffect, useRef, useState } from "react";
import clsx from "clsx";

/** Text that turns into an input on double-click (or when `editing`). */
export function InlineName({
  value,
  onCommit,
  onActivate,
  className,
  editing: editingProp,
  onEditingChange,
}: {
  value: string;
  onCommit: (v: string) => void;
  onActivate?: () => void;
  className?: string;
  editing?: boolean;
  onEditingChange?: (editing: boolean) => void;
}) {
  const [editingState, setEditingState] = useState(false);
  const editing = editingProp ?? editingState;
  const setEditing = (v: boolean) => (onEditingChange ? onEditingChange(v) : setEditingState(v));
  const [draft, setDraft] = useState(value);
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (editing) {
      setDraft(value);
      requestAnimationFrame(() => input.current?.select());
    }
  }, [editing, value]);

  if (!editing) {
    if (onActivate) {
      return (
        <button
          type="button"
          title={value}
          className={clsx("truncate rounded text-left focus-visible:ring-2 focus-visible:ring-accent", className)}
          onClick={(e) => {
            e.stopPropagation();
            onActivate();
          }}
          onDoubleClick={() => setEditing(true)}
        >
          {value}
        </button>
      );
    }
    return (
      <span title={value} className={clsx("truncate", className)} onDoubleClick={() => setEditing(true)}>
        {value}
      </span>
    );
  }
  const commit = () => {
    setEditing(false);
    if (draft.trim() && draft !== value) onCommit(draft);
  };
  return (
    <input
      ref={input}
      value={draft}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Enter") commit();
        if (e.key === "Escape") setEditing(false);
      }}
      spellCheck={false}
      className={clsx("min-w-0 rounded bg-hover px-1 outline-none ring-1 ring-accent", className)}
    />
  );
}
