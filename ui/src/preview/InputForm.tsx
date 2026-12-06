import { useMemo, useRef, useLayoutEffect } from "react";
import { Play, RotateCcw, Square } from "lucide-react";
import clsx from "clsx";
import { useGraph } from "../store/graph";
import { CopilotErrorView, SparkButton } from "../components/Copilot";
import { loadTestInputs, useAssist } from "../store/copilot";
import type { InputSet } from "../lib/types";
import {
  fieldError,
  fieldsOf,
  fieldValue,
  runFromForm,
  triggerOf,
  usePreview,
  type FormField,
} from "../store/preview";
import { isActive, useRun } from "../store/run";
import { useWorkflows } from "../store/workflows";

/** Fills the form with one generated input set. */
export function applyInputSet(set: InputSet, index: number) {
  const fields = fieldsOf(triggerOf(useGraph.getState().nodes));
  const p = usePreview.getState();
  for (const f of fields) {
    const v = set.values[f.name];
    if (v === undefined || v === null) continue;
    p.setValue(f.name, typeof v === "boolean" ? v : String(v));
  }
  useAssist.setState({ applied: index });
}

/** Asks the copilot for test inputs and fills the form with the first set. */
export async function generateTestInputs() {
  const sets = await loadTestInputs();
  if (sets?.[0]) applyInputSet(sets[0], 0);
}

const humanize = (name: string) => {
  const spaced = name.replace(/[_-]+/g, " ").replace(/([a-z])([A-Z])/g, "$1 $2").trim();
  return spaced.charAt(0).toUpperCase() + spaced.slice(1);
};

/** The form built from the Manual trigger's input fields. Values are typed
 * per field (numbers, switches), validated, and kept per workflow. */
export function InputForm() {
  const trigger = useGraph((s) => triggerOf(s.nodes));
  const webhooks = useGraph((s) => s.nodes).filter((n) => n.data.kind === "trigger.webhook");
  const fields = useMemo(() => fieldsOf(trigger), [trigger]);
  const wf = useWorkflows((s) => s.currentId);
  const typed = usePreview((s) => (wf ? s.values[wf] : undefined));
  const running = useRun((s) => isActive(s.status));
  const nodeCount = useGraph((s) => s.nodes.length);
  const errors = fields.map((f) => fieldError(f, fieldValue(f, typed)));
  const generated = useAssist((s) => s.inputs);
  const applied = useAssist((s) => s.applied);
  const invalid = errors.some(Boolean);

  return (
    <form
      className="flex flex-col gap-3 p-4"
      onSubmit={(e) => {
        e.preventDefault();
        runFromForm();
      }}
    >
      <div className="flex items-center">
        <h3 className="section-title !mb-0 flex-1">Inputs</h3>
        {fields.length > 0 && (
          <span className="mr-2">
            <SparkButton onClick={() => void generateTestInputs()} busy={generated?.state === "loading"} title="Have the copilot write test inputs">
              Generate
            </SparkButton>
          </span>
        )}
        {typed && Object.keys(typed).length > 0 && (
          <button
            type="button"
            onClick={() => usePreview.getState().resetValues()}
            className="flex items-center gap-1 text-[11.5px] text-subtle transition-colors hover:text-text"
            title="Back to the trigger's test values"
          >
            <RotateCcw size={11} /> Reset
          </button>
        )}
      </div>
      {generated?.state === "error" && <CopilotErrorView error={generated.error} compact />}
      {generated?.state === "done" && fields.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {generated.value.map((set, i) => (
            <button
              type="button"
              key={i}
              className="chip pop-in"
              aria-pressed={applied === i}
              style={applied === i ? { borderColor: "var(--accent)", color: "var(--text)", background: "color-mix(in srgb, var(--accent) 8%, transparent)" } : undefined}
              onClick={() => applyInputSet(set, i)}
              title="Fill the form with this case"
            >
              {set.label}
            </button>
          ))}
        </div>
      )}
      {!trigger && webhooks.length > 0 ? (
        <div className="text-[12px] text-muted">
          Preview simulates a webhook request. Edit the trigger’s test body in Editor to change the sample.
          {webhooks.map((n) => <pre key={n.id} className="mt-2 whitespace-pre-wrap break-all">{String(n.data.config.testBody || "(empty body)")}</pre>)}
        </div>
      ) : !trigger ? (
        <p className="text-[12px] text-muted">
          This workflow has no manual input fields.
        </p>
      ) : fields.length === 0 ? (
        <p className="text-[12px] text-muted">The Manual trigger has no input fields. Add some in the editor.</p>
      ) : (
        fields.map((f, i) => <Field key={f.name} field={f} value={fieldValue(f, typed)} error={errors[i]} />)
      )}
      <button
        type="submit"
        disabled={(!running && invalid) || nodeCount === 0}
        className={clsx("run-button", running && "is-running")}
        title={running ? "Stop the run (⌘.)" : "Run with these inputs (⌘↵)"}
      >
        {running ? (
          <>
            <span className="run-mark" data-status="running" /> Stop
            <Square size={10} fill="currentColor" className="ml-auto opacity-60" />
          </>
        ) : (
          <>
            <Play size={12} fill="currentColor" /> Run
            <kbd className="ml-auto text-[11px] font-normal opacity-70">⌘↵</kbd>
          </>
        )}
      </button>
    </form>
  );
}

function Field({ field, value, error }: { field: FormField; value: string | boolean; error: string | null }) {
  const set = (v: string | boolean) => usePreview.getState().setValue(field.name, v);
  const id = `in-${field.name}`;
  if (field.type === "boolean") {
    return (
      <label htmlFor={id} className="flex items-center justify-between gap-3">
        <span className="text-[12px] font-medium">{humanize(field.name)}</span>
        <button
          id={id}
          type="button"
          role="switch"
          aria-checked={!!value}
          onClick={() => set(!value)}
          className="switch"
        >
          <span />
        </button>
      </label>
    );
  }
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={id} className="flex items-baseline gap-2 text-[12px] font-medium">
        {humanize(field.name)}
        <span className="font-normal text-subtle">{field.type === "text" ? "" : field.type}</span>
      </label>
      {field.type === "text" ? (
        <AutoTextarea id={id} value={String(value)} onChange={set} invalid={!!error} />
      ) : (
        <input
          id={id}
          className={clsx("field", error && "is-invalid")}
          inputMode={field.type === "number" ? "decimal" : undefined}
          placeholder={field.type === "file" ? "/path/to/file" : field.type === "number" ? "0" : ""}
          value={String(value)}
          spellCheck={false}
          onChange={(e) => set(e.target.value)}
          aria-invalid={!!error}
        />
      )}
      {error && <span className="text-[11.5px] text-[var(--danger)]">{error}</span>}
    </div>
  );
}

/** Grows with its content up to a few lines. Enter runs; ⇧Enter is a newline. */
function AutoTextarea({ id, value, onChange, invalid }: { id: string; value: string; onChange: (v: string) => void; invalid: boolean }) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight + 2, 160)}px`;
  }, [value]);
  return (
    <textarea
      id={id}
      ref={ref}
      rows={1}
      className={clsx("field resize-none py-[5px]", invalid && "is-invalid")}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !e.shiftKey && !e.metaKey && !e.ctrlKey) {
          e.preventDefault();
          e.currentTarget.form?.requestSubmit();
        }
      }}
    />
  );
}
