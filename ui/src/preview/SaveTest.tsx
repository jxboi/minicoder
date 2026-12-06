import { useEffect, useMemo, useState } from "react";
import { EyeOff, FlaskConical, GitBranch, Monitor, X } from "lucide-react";
import clsx from "clsx";
import type { Expectation, JsonValue } from "../lib/types";
import { useCatalog } from "../store/catalog";
import { useGraph } from "../store/graph";
import { useTests } from "../store/tests";

/** A node's label in the open workflow, else its id. */
export function useNodeLabel(): (id: string) => string {
  const nodes = useGraph((s) => s.nodes);
  const catalog = useCatalog((s) => s.byKind);
  return useMemo(() => {
    const labels = new Map(nodes.map((n) => [n.id, n.data.label?.trim() || catalog[n.data.kind]?.label || "Unnamed step"]));
    return (id: string) => labels.get(id) ?? "Missing step";
  }, [nodes, catalog]);
}

export function valueText(v: JsonValue | undefined): string {
  if (v === undefined || v === null) return "—";
  return typeof v === "string" ? v : JSON.stringify(v);
}

/** What an expectation checks, in words. */
export function expectationText(e: Expectation, label: (id: string) => string): string {
  return e.kind === "branch"
    ? `“${label(e.node)}” takes ${portName(e.port)}`
    : `“${label(e.node)}” shows ${valueText(e.value)}`;
}

export const portName = (port: string) => `“${port.charAt(0).toUpperCase()}${port.slice(1)}”`;

/** Save as test: review the run's input (redact what shouldn't be kept)
 * and what it did, then save it as a test case. */
export function SaveTestDialog() {
  const draft = useTests((s) => s.draft);
  if (!draft) return null;
  return <Review key={draft.runId} />;
}

function Review() {
  const draft = useTests((s) => s.draft)!;
  const label = useNodeLabel();
  const [name, setName] = useState(draft.name);
  const [redact, setRedact] = useState<Set<string>>(
    () => new Set(draft.fields.filter((f) => f.suggestRedact).map((f) => f.path)),
  );
  const [kept, setKept] = useState<boolean[]>(() => draft.expectations.map(() => true));
  const [saving, setSaving] = useState(false);
  const close = () => useTests.getState().closeDraft();

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        close();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const expectations = draft.expectations.filter((_, i) => kept[i]);
  const canSave = name.trim() !== "" && expectations.length > 0 && !saving;
  const save = async () => {
    if (!canSave) return;
    setSaving(true);
    await useTests.getState().save(name.trim(), [...redact], expectations);
    setSaving(false);
  };
  const toggle = (path: string) =>
    setRedact((r) => {
      const next = new Set(r);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-[var(--overlay)] p-6" onMouseDown={close}>
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Save as test"
        onMouseDown={(e) => e.stopPropagation()}
        style={{ width: 600 }}
        className="pop-in flex max-h-[calc(100vh-48px)] max-w-full flex-col overflow-hidden rounded-xl border border-line bg-surface shadow-pop"
      >
        <header className="flex h-12 shrink-0 items-center justify-between border-b border-line pl-5 pr-3">
          <h2 className="flex items-center gap-2 text-[14px] font-medium">
            <FlaskConical size={15} className="text-subtle" />
            Save as test
          </h2>
          <button
            onClick={close}
            title="Close (Esc)"
            className="grid size-7 place-items-center rounded-md text-subtle transition-colors hover:bg-hover hover:text-text"
          >
            <X size={15} />
          </button>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4 text-[12.5px]">
          <label className="section-title block" htmlFor="test-name">
            Name
          </label>
          <input
            id="test-name"
            className="field mb-4"
            value={name}
            autoFocus
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && void save()}
          />

          <div className="section-title flex items-baseline gap-2">
            Input
            <span className="font-normal text-subtle">
              sent to “{draft.triggerLabel}”
            </span>
          </div>
          <p className="mb-2 text-[11.5px] text-muted">
            Redacted values are saved as <code className="test-code">[redacted]</code>, in the input and in what the
            test expects. Headers start out redacted.
          </p>
          <div className="test-fields mb-4">
            {draft.fields.map((f) => {
              const hidden = redact.has(f.path);
              return (
                <label key={f.path} className={clsx("test-field", hidden && "is-redacted")}>
                  <span className="test-path" title={f.path}>
                    {f.path || "(whole input)"}
                  </span>
                  <span className="test-value" title={hidden ? undefined : valueText(f.value)}>
                    {hidden ? "[redacted]" : valueText(f.value)}
                  </span>
                  <span className="test-redact" title="Don't keep this value in the test">
                    <input type="checkbox" checked={hidden} onChange={() => toggle(f.path)} />
                    <EyeOff size={11} /> Redact
                  </span>
                </label>
              );
            })}
          </div>

          <div className="section-title">What it checks</div>
          <div className="flex flex-col gap-1">
            {draft.expectations.map((e, i) => (
              <label key={i} className="test-check">
                <input
                  type="checkbox"
                  checked={kept[i]}
                  onChange={() => setKept((k) => k.map((v, j) => (j === i ? !v : v)))}
                />
                {e.kind === "branch" ? (
                  <GitBranch size={12} className="shrink-0 text-subtle" />
                ) : (
                  <Monitor size={12} className="shrink-0 text-subtle" />
                )}
                <span className="min-w-0 truncate">{expectationText(e, label)}</span>
              </label>
            ))}
          </div>
        </div>
        <footer className="flex shrink-0 items-center justify-end gap-2 border-t border-line px-5 py-3">
          <span className="mr-auto text-[11.5px] text-muted">
            {redact.size ? `${redact.size} value${redact.size === 1 ? "" : "s"} redacted · ` : ""}
            Runs against the draft; never saved to History.
          </span>
          <button className="btn" onClick={close}>
            Cancel
          </button>
          <button className="btn-primary gap-1.5" disabled={!canSave} onClick={() => void save()}>
            <FlaskConical size={12} /> Save test
          </button>
        </footer>
      </div>
    </div>
  );
}
