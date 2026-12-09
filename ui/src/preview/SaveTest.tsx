import { useEffect, useMemo, useState } from "react";
import { EyeOff, FlaskConical, GitBranch, Lock, Monitor, Pencil, X } from "lucide-react";
import clsx from "clsx";
import { ModalDialog } from "../components/ModalDialog";
import type { Expectation, JsonValue, TestCase } from "../lib/types";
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
            <b>Hide in saved test</b> replaces the original value with <code className="test-code">[redacted]</code> in
            this saved test, including exact matches in expected results. The original run in History stays
            unchanged. Request headers are hidden by default.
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
                  <span className="test-redact" title="Replace this value with [redacted] in the saved test">
                    <input type="checkbox" checked={hidden} onChange={() => toggle(f.path)} />
                    <EyeOff size={11} /> Hide in saved test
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
            {redact.size ? `${redact.size} value${redact.size === 1 ? "" : "s"} hidden · ` : ""}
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

export interface InputLeaf {
  path: string;
  value: JsonValue;
}

function escapePointer(key: string): string {
  return key.replace(/~/g, "~0").replace(/\//g, "~1");
}

function unescapePointer(token: string): string {
  return token.replace(/~1/g, "/").replace(/~0/g, "~");
}

/** Collects leaf JSON pointers matching Rust `cases::leaves`. */
export function collectInputLeaves(value: JsonValue, path = "", out: InputLeaf[] = []): InputLeaf[] {
  if (value !== null && typeof value === "object") {
    if (Array.isArray(value)) {
      if (value.length > 0) {
        value.forEach((v, i) => collectInputLeaves(v, `${path}/${i}`, out));
        return out;
      }
    } else {
      const entries = Object.entries(value);
      if (entries.length > 0) {
        for (const [k, v] of entries) collectInputLeaves(v, `${path}/${escapePointer(k)}`, out);
        return out;
      }
    }
  }
  out.push({ path, value });
  return out;
}

export function updateJsonPointer(root: JsonValue, path: string, nextValue: JsonValue): JsonValue {
  if (path === "") return nextValue;
  const parts = path.slice(1).split("/").map(unescapePointer);
  const clone = structuredClone(root);
  let cursor: JsonValue = clone;
  for (let i = 0; i < parts.length - 1; i++) {
    const part = parts[i];
    if (Array.isArray(cursor)) cursor = cursor[Number(part)] ?? null;
    else if (cursor && typeof cursor === "object") cursor = (cursor as Record<string, JsonValue>)[part] ?? null;
  }
  const last = parts[parts.length - 1];
  if (Array.isArray(cursor)) cursor[Number(last)] = nextValue;
  else if (cursor && typeof cursor === "object") (cursor as Record<string, JsonValue>)[last] = nextValue;
  return clone;
}

function parseEditedValue(raw: string, original: JsonValue): JsonValue {
  if (typeof original === "number") {
    const trimmed = raw.trim();
    const num = Number(trimmed);
    if (trimmed !== "" && Number.isFinite(num)) return num;
    return raw;
  }
  if (typeof original === "string") return raw;
  try {
    return JSON.parse(raw) as JsonValue;
  } catch {
    return raw;
  }
}

function formatEditableValue(v: JsonValue): string {
  return typeof v === "string" ? v : JSON.stringify(v);
}

/** Compute human-readable diff lines for Edit test (#243). */
export function summarizeTestChanges(
  original: TestCase,
  nextName: string,
  nextInput: JsonValue,
  nextRedact: Set<string>,
  nextExpectations: { kept: boolean; exp: Expectation }[],
  label: (id: string) => string,
): string[] {
  const changes: string[] = [];
  if (nextName.trim() !== original.name) {
    changes.push(`Name: “${original.name}” → “${nextName.trim() || "(empty)"}”`);
  }
  const origLeaves = collectInputLeaves(original.input);
  const nextLeaves = collectInputLeaves(nextInput);
  const origRedact = new Set(original.redacted);
  for (let i = 0; i < origLeaves.length; i++) {
    const leaf = origLeaves[i];
    const updated = nextLeaves[i];
    if (!updated) continue;
    const fieldName = leaf.path || "(whole input)";
    if (!origRedact.has(leaf.path) && nextRedact.has(leaf.path)) {
      changes.push(`Hide input ${fieldName} in saved test`);
    } else if (JSON.stringify(leaf.value) !== JSON.stringify(updated.value)) {
      changes.push(`Input ${fieldName}: ${valueText(leaf.value)} → ${valueText(updated.value)}`);
    }
  }
  original.expectations.forEach((origExp, i) => {
    const item = nextExpectations[i];
    if (!item?.kept) {
      changes.push(`Remove check: ${expectationText(origExp, label)}`);
    } else if (JSON.stringify(origExp) !== JSON.stringify(item.exp)) {
      changes.push(`Check “${label(origExp.node)}”: ${expectationText(origExp, label)} → ${expectationText(item.exp, label)}`);
    }
  });
  return changes;
}

/** Edit saved workflow test in place (#243). */
export function EditTestDialog() {
  const editing = useTests((s) => s.editing);
  const preset = useTests((s) => s.editPreset);
  if (!editing) return null;
  return <EditTestModal key={`${editing.id}:${JSON.stringify(preset)}`} test={editing} preset={preset} />;
}

function EditTestModal({ test, preset }: { test: TestCase; preset: Expectation | null }) {
  const label = useNodeLabel();
  const nodes = useGraph((s) => s.nodes);
  const catalog = useCatalog((s) => s.byKind);
  const running = useTests((s) => !!s.running[test.workflowId]);
  const portsForNode = (nodeId: string): string[] => {
    const node = nodes.find((n) => n.id === nodeId);
    const desc = node ? catalog[node.data.kind] : undefined;
    return desc?.outputs.map((p) => p.id) ?? [];
  };
  return (
    <EditTestView
      test={test}
      preset={preset}
      running={running}
      label={label}
      portsForNode={portsForNode}
      onClose={() => useTests.getState().closeEdit()}
      onSave={(next) => useTests.getState().update(test, next)}
    />
  );
}

export function EditTestView({
  test,
  preset = null,
  running,
  label,
  portsForNode,
  onClose,
  onSave,
}: {
  test: TestCase;
  /** **Use actual as expected**: replaces the matching check's value; only Save & run test saves it (#258). */
  preset?: Expectation | null;
  running: boolean;
  label: (id: string) => string;
  portsForNode: (nodeId: string) => string[];
  onClose: () => void;
  onSave: (next: { name: string; input: JsonValue; redact: string[]; expectations: Expectation[] }) => Promise<boolean>;
}) {
  const origLeaves = useMemo(() => collectInputLeaves(test.input), [test.input]);
  const originalRedacted = useMemo(() => new Set(test.redacted), [test.redacted]);

  const [name, setName] = useState(test.name);
  const [input, setInput] = useState<JsonValue>(() => structuredClone(test.input));
  const [redact, setRedact] = useState<Set<string>>(() => new Set(test.redacted));
  const [draftExps, setDraftExps] = useState<{ kept: boolean; exp: Expectation; valueText: string }[]>(() =>
    test.expectations.map((orig) => {
      const exp = preset && preset.kind === orig.kind && preset.node === orig.node ? preset : orig;
      return {
        kept: true,
        exp: structuredClone(exp),
        valueText: exp.kind === "shown" ? formatEditableValue(exp.value) : exp.port,
      };
    }),
  );
  const [saving, setSaving] = useState(false);

  const leaves = useMemo(() => collectInputLeaves(input), [input]);
  const nextExpectations = useMemo(
    () =>
      draftExps.map((item) => {
        if (item.exp.kind === "branch") {
          return { kept: item.kept, exp: { ...item.exp, port: item.valueText.trim() || item.exp.port } };
        }
        const origExp = test.expectations.find((e) => e.kind === "shown" && e.node === item.exp.node);
        const origVal = origExp && origExp.kind === "shown" ? origExp.value : item.exp.value;
        return {
          kept: item.kept,
          exp: { ...item.exp, value: parseEditedValue(item.valueText, origVal) },
        };
      }),
    [draftExps, test.expectations],
  );
  const keptExpectations = nextExpectations.filter((item) => item.kept).map((item) => item.exp);
  const changes = useMemo(
    () => summarizeTestChanges(test, name, input, redact, nextExpectations, label),
    [test, name, input, redact, nextExpectations, label],
  );
  const canSave = name.trim() !== "" && keptExpectations.length > 0 && changes.length > 0 && !saving && !running;

  const save = async () => {
    if (!canSave) return;
    setSaving(true);
    await onSave({
      name: name.trim(),
      input,
      redact: [...redact],
      expectations: keptExpectations,
    });
    setSaving(false);
  };

  const toggleRedact = (path: string) => {
    if (originalRedacted.has(path)) return;
    setRedact((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  return (
    <ModalDialog label="Edit test" width={620} onClose={onClose}>
      <header className="flex h-12 shrink-0 items-center justify-between border-b border-line pl-5 pr-3">
        <h2 className="flex items-center gap-2 text-[14px] font-medium">
          <Pencil size={14} className="text-subtle" />
          Edit test
        </h2>
        <button
          type="button"
          onClick={onClose}
          title="Close (Esc)"
          className="grid size-7 place-items-center rounded-md text-subtle transition-colors hover:bg-hover hover:text-text"
        >
          <X size={15} />
        </button>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4 text-[12.5px]">
        <label className="section-title block" htmlFor="edit-test-name">
          Name
        </label>
        <input
          id="edit-test-name"
          data-modal-initial
          className="field mb-4 w-full"
          value={name}
          autoFocus
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && void save()}
        />

        <div className="section-title flex items-baseline gap-2">
          Input
          <span className="font-normal text-subtle">starts at “{label(test.triggerNode)}”</span>
        </div>
        <p className="mb-2 text-[11.5px] text-muted">
          Revise visible test values or hide more of them. Hidden values are saved as <code className="test-code">[redacted]</code>, including exact matches in expected results; the original run in History stays unchanged.
        </p>
        <div className="mb-4 flex flex-col gap-1.5">
          {leaves.map((leaf, i) => {
            const locked = originalRedacted.has(leaf.path);
            const hidden = redact.has(leaf.path);
            const origLeaf = origLeaves[i];
            return (
              <div key={leaf.path || "__root"} className={clsx("test-field items-center", hidden && "is-redacted")}>
                <span className="test-path" title={leaf.path}>
                  {leaf.path || "(whole input)"}
                </span>
                <div className="min-w-0 flex-1">
                  {locked || hidden ? (
                    <span className="test-value block font-mono text-[11.5px]">[redacted]</span>
                  ) : typeof origLeaf?.value === "boolean" ? (
                    <label className="flex items-center gap-1.5 text-[12px]">
                      <input
                        type="checkbox"
                        checked={Boolean(leaf.value)}
                        onChange={(e) => setInput((prev) => updateJsonPointer(prev, leaf.path, e.target.checked))}
                      />
                      <span>{leaf.value ? "true" : "false"}</span>
                    </label>
                  ) : (
                    <input
                      aria-label={`Input ${leaf.path || "value"}`}
                      className="field h-7 w-full text-[12px]"
                      value={formatEditableValue(leaf.value)}
                      onChange={(e) => {
                        const parsed = parseEditedValue(e.target.value, origLeaf?.value ?? "");
                        setInput((prev) => updateJsonPointer(prev, leaf.path, parsed));
                      }}
                    />
                  )}
                </div>
                {locked ? (
                  <span className="test-redact text-subtle" title="Original redaction is preserved">
                    <Lock size={11} /> Hidden
                  </span>
                ) : (
                  <label className="test-redact cursor-pointer" title="Replace this value with [redacted] in the saved test">
                    <input type="checkbox" checked={hidden} onChange={() => toggleRedact(leaf.path)} />
                    <EyeOff size={11} /> Hide in saved test
                  </label>
                )}
              </div>
            );
          })}
        </div>

        <div className="section-title">What it checks</div>
        <div className="mb-4 flex flex-col gap-2">
          {draftExps.map((item, i) => {
            const ports = item.exp.kind === "branch" ? portsForNode(item.exp.node) : [];
            const canToggle = keptExpectations.length > 1 || !item.kept;
            return (
              <div key={i} className="rounded-md border border-line bg-bg px-3 py-2">
                <div className="flex items-center gap-2">
                  <input
                    type="checkbox"
                    checked={item.kept}
                    disabled={!canToggle}
                    aria-label={`Keep check on ${label(item.exp.node)}`}
                    onChange={() =>
                      setDraftExps((prev) => prev.map((x, j) => (j === i ? { ...x, kept: !x.kept } : x)))
                    }
                  />
                  {item.exp.kind === "branch" ? (
                    <GitBranch size={12} className="shrink-0 text-subtle" />
                  ) : (
                    <Monitor size={12} className="shrink-0 text-subtle" />
                  )}
                  <span className="min-w-0 flex-1 truncate font-medium">
                    {label(item.exp.node)}
                    <span className="ml-1.5 font-normal text-subtle">
                      {item.exp.kind === "branch" ? "takes branch" : "shows"}
                    </span>
                  </span>
                </div>
                {item.kept && (
                  <div className="mt-2 pl-5">
                    {item.exp.kind === "branch" ? (
                      ports.length > 0 ? (
                        <select
                          aria-label={`Expected branch for ${label(item.exp.node)}`}
                          className="field h-7 w-48 text-[12px]"
                          value={item.valueText}
                          onChange={(e) =>
                            setDraftExps((prev) =>
                              prev.map((x, j) => (j === i ? { ...x, valueText: e.target.value } : x)),
                            )
                          }
                        >
                          {!ports.includes(item.valueText) && <option value={item.valueText}>{item.valueText}</option>}
                          {ports.map((p) => (
                            <option key={p} value={p}>
                              {p}
                            </option>
                          ))}
                        </select>
                      ) : (
                        <input
                          aria-label={`Expected branch for ${label(item.exp.node)}`}
                          className="field h-7 w-48 text-[12px]"
                          value={item.valueText}
                          onChange={(e) =>
                            setDraftExps((prev) =>
                              prev.map((x, j) => (j === i ? { ...x, valueText: e.target.value } : x)),
                            )
                          }
                        />
                      )
                    ) : (
                      <textarea
                        aria-label={`Expected output for ${label(item.exp.node)}`}
                        className="field w-full py-1.5 text-[12px]"
                        rows={2}
                        value={item.valueText}
                        onChange={(e) =>
                          setDraftExps((prev) =>
                            prev.map((x, j) => (j === i ? { ...x, valueText: e.target.value } : x)),
                          )
                        }
                      />
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>

        {preset && (
          <p className="mb-2 text-[11.5px] text-muted" data-use-actual-note>
            The check on “{label(preset.node)}” now expects what the last run produced. Review the change below; nothing
            is saved until you choose Save &amp; run test.
          </p>
        )}
        <div className="section-title">Changes</div>
        {changes.length > 0 ? (
          <ul className="flex flex-col gap-1 rounded-md border border-line bg-bg px-3 py-2 text-[11.5px] text-muted" data-edit-test-changes>
            {changes.map((c, idx) => (
              <li key={idx}>{c}</li>
            ))}
          </ul>
        ) : (
          <p className="text-[11.5px] text-subtle">No changes yet.</p>
        )}
      </div>
      <footer className="flex shrink-0 items-center justify-end gap-2 border-t border-line px-5 py-3">
        <span className="mr-auto text-[11.5px] text-muted">
          {redact.size ? `${redact.size} hidden · ` : ""}
          Saves in place and reruns against the draft.
        </span>
        <button type="button" className="btn" onClick={onClose}>
          Cancel
        </button>
        <button type="button" className="btn-primary gap-1.5" disabled={!canSave} onClick={() => void save()} data-save-edited-test>
          <FlaskConical size={12} /> {saving ? "Saving…" : "Save & run test"}
        </button>
      </footer>
    </ModalDialog>
  );
}
