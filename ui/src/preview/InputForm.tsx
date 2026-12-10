import { useMemo, useRef, useLayoutEffect, useState } from "react";
import { Play, RotateCcw, Square } from "lucide-react";
import clsx from "clsx";
import { useGraph } from "../store/graph";
import { updateConfig } from "../canvas/commands";
import { CopilotErrorView, SparkButton } from "../components/Copilot";
import { loadTestInputs, useAssist } from "../store/copilot";
import type { InputSet } from "../lib/types";
import { FIELD_TYPE_LABELS, RATING_MAX, type FieldValue } from "../lib/form-fields";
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

/** The form built from the Form or Manual trigger's fields. Values are typed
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
        <div className="flex flex-col gap-3 text-[12px] text-muted">
          <p>Preview simulates a webhook request with this sample. Changing it changes only the test sample, not the live link.</p>
          {webhooks.map((n) => (
            <WebhookSample key={n.id} nodeId={n.id} body={String(n.data.config.testBody ?? "")} disabled={running} />
          ))}
        </div>
      ) : !trigger ? (
        <p className="text-[12px] text-muted">
          This workflow has no manual input fields.
        </p>
      ) : fields.length === 0 ? (
        <p className="text-[12px] text-muted">The trigger has no input fields. Add some in the editor.</p>
      ) : (
        fields.map((f, i) => (
          <FieldInput
            key={f.name}
            field={f}
            value={fieldValue(f, typed)}
            error={errors[i]}
            onChange={(v) => usePreview.getState().setValue(f.name, v)}
          />
        ))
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

/** One field of a form: its label, control, help and error. The form
 * editor's live preview uses it too. */
export function FieldInput({
  field,
  value,
  error,
  onChange,
  idPrefix = "in",
}: {
  field: FormField;
  value: FieldValue;
  error: string | null;
  onChange: (v: FieldValue) => void;
  idPrefix?: string;
}) {
  const id = `${idPrefix}-${field.name}`;
  const star = field.required ? (
    <span className="text-[var(--danger)]" aria-hidden>
      *
    </span>
  ) : null;
  const help = field.help ? <span className="text-[11.5px] text-subtle">{field.help}</span> : null;
  const shownError = error && <span className="text-[11.5px] text-[var(--danger)]">{error}</span>;
  if (field.type === "checkbox") {
    return (
      <div className="flex flex-col gap-1">
        <label htmlFor={id} className="flex items-center justify-between gap-3">
          <span className="text-[12px] font-medium">
            {field.label} {star}
          </span>
          <button id={id} type="button" role="switch" aria-checked={value === true} onClick={() => onChange(value !== true)} className="switch">
            <span />
          </button>
        </label>
        {help}
        {shownError}
      </div>
    );
  }
  if (field.type === "multiple" || field.type === "rating") {
    const picked = Array.isArray(value) ? value : [String(value)];
    const choices = field.type === "rating" ? Array.from({ length: RATING_MAX }, (_, i) => String(i + 1)) : field.options;
    return (
      <fieldset className="flex flex-col gap-1.5" aria-invalid={!!error}>
        <legend className="mb-1.5 flex items-baseline gap-2 text-[12px] font-medium">
          <span>
            {field.label} {star}
          </span>
          <span className="font-normal text-subtle">{FIELD_TYPE_LABELS[field.type].toLowerCase()}</span>
        </legend>
        <div className={clsx("flex gap-1.5", field.type === "multiple" && "flex-col")} role={field.type === "rating" ? "radiogroup" : "group"}>
          {choices.map((o) =>
            field.type === "rating" ? (
              <button
                key={o}
                type="button"
                role="radio"
                aria-checked={picked[0] === o}
                className={clsx("chip min-w-[28px] justify-center", picked[0] === o && "is-on")}
                style={picked[0] === o ? { borderColor: "var(--accent)", color: "var(--text)", background: "color-mix(in srgb, var(--accent) 10%, transparent)" } : undefined}
                onClick={() => onChange(picked[0] === o ? "" : o)}
              >
                {o}
              </button>
            ) : (
              <label key={o} className="flex items-center gap-2 text-[12px]">
                <input
                  id={`${id}-${o}`}
                  type="checkbox"
                  checked={picked.includes(o)}
                  onChange={(e) => onChange(e.target.checked ? [...picked.filter(Boolean), o] : picked.filter((p) => p !== o))}
                />
                {o}
              </label>
            ),
          )}
        </div>
        {help}
        {shownError}
      </fieldset>
    );
  }
  const text = Array.isArray(value) ? value.join("\n") : String(value);
  const kind = ["text", "long_text", "select"].includes(field.type) ? "" : FIELD_TYPE_LABELS[field.type].toLowerCase();
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={id} className="flex items-baseline gap-2 text-[12px] font-medium">
        <span>
          {field.label} {star}
        </span>
        <span className="font-normal text-subtle">{kind}</span>
      </label>
      {field.type === "text" || field.type === "long_text" ? (
        <AutoTextarea id={id} value={text} onChange={onChange} invalid={!!error} placeholder={field.placeholder} long={field.type === "long_text"} />
      ) : field.type === "select" ? (
        <select id={id} className={clsx("field", error && "is-invalid")} value={text} onChange={(e) => onChange(e.target.value)} aria-invalid={!!error}>
          <option value="">Choose…</option>
          {text && !field.options.includes(text) && <option value={text}>{text}</option>}
          {field.options.map((o, i) => (
            <option key={o} value={o}>
              {field.optionLabels?.[i] || o}
            </option>
          ))}
        </select>
      ) : (
        <input
          id={id}
          type={field.type === "date" ? "date" : field.type === "email" ? "email" : field.type === "url" ? "url" : field.type === "phone" ? "tel" : "text"}
          className={clsx("field", error && "is-invalid")}
          inputMode={field.type === "number" ? "decimal" : field.type === "phone" ? "tel" : undefined}
          placeholder={field.type === "hidden" ? "Set by the link, e.g. ?" + field.name + "=…" : field.placeholder}
          value={text}
          spellCheck={false}
          onChange={(e) => onChange(e.target.value)}
          aria-invalid={!!error}
        />
      )}
      {help}
      {shownError}
    </div>
  );
}

/** Grows with its content up to a few lines. Enter runs; ⇧Enter is a
 * newline. Long text starts taller, and Enter is a newline there. */
function AutoTextarea({
  id,
  value,
  onChange,
  invalid,
  placeholder,
  long,
}: {
  id: string;
  value: string;
  onChange: (v: string) => void;
  invalid: boolean;
  placeholder?: string;
  long?: boolean;
}) {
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
      rows={long ? 3 : 1}
      placeholder={placeholder}
      aria-invalid={invalid || undefined}
      className={clsx("field resize-none py-[5px]", invalid && "is-invalid")}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      onKeyDown={(e) => {
        if (!long && e.key === "Enter" && !e.shiftKey && !e.metaKey && !e.ctrlKey) {
          e.preventDefault();
          e.currentTarget.form?.requestSubmit();
        }
      }}
    />
  );
}

type SampleValue = string | number | boolean | null;

/** A sample body as plain fields, when it's a flat JSON object of simple
 * values; null when it needs raw JSON (#324). */
export function sampleFields(body: string): Record<string, SampleValue> | null {
  if (!body.trim()) return null;
  try {
    const v: unknown = JSON.parse(body);
    if (!v || typeof v !== "object" || Array.isArray(v)) return null;
    const entries = Object.entries(v as Record<string, unknown>);
    if (entries.length === 0) return null;
    if (!entries.every(([, x]) => x === null || ["string", "number", "boolean"].includes(typeof x))) return null;
    return v as Record<string, SampleValue>;
  } catch {
    return null;
  }
}

/** The webhook's test request in Preview, editable in place (#324). Edits go
 * to the trigger's Test body only. */
function WebhookSample({ nodeId, body, disabled }: { nodeId: string; body: string; disabled: boolean }) {
  const [editing, setEditing] = useState(false);
  const [raw, setRaw] = useState(false);
  const fields = sampleFields(body);
  const showRaw = raw || !fields;
  let rawError: string | null = null;
  if (showRaw && body.trim()) {
    try {
      JSON.parse(body);
    } catch {
      rawError = "This isn't valid JSON yet; it's sent as plain text.";
    }
  }
  const setField = (key: string, prev: SampleValue, text: string) => {
    let next: SampleValue = text;
    if (typeof prev === "number") next = text.trim() === "" || Number.isNaN(Number(text)) ? text : Number(text);
    updateConfig(nodeId, "testBody", JSON.stringify({ ...fields, [key]: next }, null, 2));
  };
  return (
    <section className="flex flex-col gap-2" data-webhook-sample>
      <div className="flex items-center gap-2">
        <span className="text-[11.5px] font-medium text-muted">Sample request</span>
        <span className="flex-1" />
        <button
          type="button"
          className="text-[11.5px] text-accent hover:underline disabled:opacity-50"
          disabled={disabled}
          onClick={() => setEditing((v) => !v)}
          data-edit-sample
        >
          {editing ? "Done" : "Edit sample request"}
        </button>
      </div>
      {!editing ? (
        <pre className="whitespace-pre-wrap break-all" data-sample-body>{body || "(empty body)"}</pre>
      ) : (
        <>
          {!showRaw && fields && (
            <div className="flex flex-col gap-2" data-sample-fields>
              {Object.entries(fields).map(([key, v]) =>
                typeof v === "boolean" ? (
                  <label key={key} className="flex items-center gap-2 text-[12.5px] text-text">
                    <input
                      type="checkbox"
                      checked={v}
                      onChange={(e) => updateConfig(nodeId, "testBody", JSON.stringify({ ...fields, [key]: e.target.checked }, null, 2))}
                    />
                    {key}
                  </label>
                ) : (
                  <label key={key} className="flex flex-col gap-1">
                    <span className="text-[11.5px] font-medium text-muted">{key}</span>
                    <input
                      className="field"
                      type={typeof v === "number" ? "number" : "text"}
                      value={v === null ? "" : String(v)}
                      onChange={(e) => setField(key, v, e.target.value)}
                    />
                  </label>
                ),
              )}
            </div>
          )}
          {showRaw && (
            <label className="flex flex-col gap-1">
              <span className="text-[11.5px] font-medium text-muted">Raw JSON</span>
              <textarea
                className="field min-h-[120px] font-mono text-[12px]"
                spellCheck={false}
                value={body}
                onChange={(e) => updateConfig(nodeId, "testBody", e.target.value)}
                data-sample-raw
              />
              {rawError && <span className="text-[11.5px] text-[var(--warning-fg,inherit)]">{rawError}</span>}
            </label>
          )}
          {fields && (
            <button type="button" className="self-start text-[11.5px] text-subtle hover:text-text" onClick={() => setRaw((v) => !v)}>
              {raw ? "Back to simple fields" : "Edit raw JSON (advanced)"}
            </button>
          )}
        </>
      )}
    </section>
  );
}
