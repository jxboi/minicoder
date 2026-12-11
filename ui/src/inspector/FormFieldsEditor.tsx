// The Form trigger's field list: add, edit, reorder and remove fields,
// with a read-only look at the form below.
import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight, ChevronUp, Copy, Plus, X } from "lucide-react";
import clsx from "clsx";
import type { JsonValue } from "../lib/types";
import { FIELD_TYPES, FIELD_TYPE_LABELS, RATING_MAX, formFields, initialValue, nameFromLabel, optionList } from "../lib/form-fields";
import { useApp } from "../store/app";
import { FieldInput } from "../preview/InputForm";

type Item = Record<string, JsonValue>;

const asItems = (v: JsonValue): Item[] =>
  Array.isArray(v) ? v.map((x) => (x && typeof x === "object" && !Array.isArray(x) ? (x as Item) : {})) : [];

const s = (v: JsonValue | undefined) => (v == null ? "" : String(v));

/** A label no other field uses yet: "Question 2", "Question 3"… */
function freshLabel(items: Item[]): string {
  const taken = new Set(items.map((i) => nameFromLabel(s(i.label)) || s(i.name)));
  for (let n = items.length + 1; ; n++) if (!taken.has(`question_${n}`)) return `Question ${n}`;
}

export function FormFieldsEditor({ value, onChange }: { value: JsonValue; onChange: (v: JsonValue) => void }) {
  const items = asItems(value);
  const [open, setOpen] = useState<number | null>(null);
  const set = (next: Item[]) => onChange(next as JsonValue);
  const update = (i: number, patch: Item) => set(items.map((it, j) => (j === i ? { ...it, ...patch } : it)));
  const move = (i: number, by: number) => {
    const j = i + by;
    if (j < 0 || j >= items.length) return;
    const next = [...items];
    [next[i], next[j]] = [next[j], next[i]];
    set(next);
    if (open === i) setOpen(j);
    else if (open === j) setOpen(i);
  };
  const keys = items.map((it) => s(it.name).trim() || nameFromLabel(s(it.label)));
  const dupes = new Set(keys.filter((k, i) => k && keys.indexOf(k) !== i));

  return (
    <div className="flex flex-col gap-2" data-form-fields>
      {items.length === 0 && <p className="text-[12px] text-subtle">No fields yet: the form only has its button.</p>}
      {items.map((it, i) => {
        const type = s(it.type) || "text";
        const expanded = open === i;
        const key = keys[i];
        return (
          <div key={i} className={clsx("form-field-card", expanded && "is-open")} data-field={key}>
            <div className="flex items-center gap-1">
              <button
                type="button"
                className="form-field-icon"
                onClick={() => setOpen(expanded ? null : i)}
                title={expanded ? "Collapse" : "Edit this field's details"}
                aria-expanded={expanded}
              >
                {expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
              </button>
              <input
                aria-label="Field label"
                className="field h-[28px] min-w-0 flex-1 py-0 text-[12px]"
                value={s(it.label)}
                placeholder="Label"
                onChange={(e) => {
                  const label = e.target.value;
                  const name = s(it.name);
                  // The key follows the label until it's edited on its own.
                  const follows = !name || name === nameFromLabel(s(it.label));
                  update(i, follows ? { label, name: nameFromLabel(label) } : { label });
                }}
              />
              <button type="button" className="form-field-icon" disabled={i === 0} onClick={() => move(i, -1)} title="Move up">
                <ChevronUp size={13} />
              </button>
              <button type="button" className="form-field-icon" disabled={i === items.length - 1} onClick={() => move(i, 1)} title="Move down">
                <ChevronDown size={13} />
              </button>
              <button
                type="button"
                className="form-field-icon"
                onClick={() => {
                  set(items.filter((_, j) => j !== i));
                  if (open !== null && open >= i) setOpen(open === i ? null : open - 1);
                }}
                title="Remove this field"
              >
                <X size={13} />
              </button>
            </div>
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1 pl-[26px] text-[11px] text-subtle">
              <select
                aria-label="Field type"
                className="field h-[24px] py-0 text-[11.5px]"
                style={{ width: 108, flex: "none" }}
                value={type}
                onChange={(e) => update(i, { type: e.target.value, value: e.target.value === "checkbox" ? "false" : "" })}
              >
                {FIELD_TYPES.map((t) => (
                  <option key={t} value={t}>
                    {FIELD_TYPE_LABELS[t]}
                  </option>
                ))}
                {/* A mini app's Event field (Phase 1b), added from its Settings. */}
                {!(FIELD_TYPES as readonly string[]).includes(type) && <option value={type}>{type === "event" ? "Event" : type}</option>}
              </select>
              {/* A key that just follows its label is in the details; show custom, missing or clashing ones (#376). */}
              {(!key || dupes.has(key) || (s(it.name).trim() !== "" && s(it.name).trim() !== nameFromLabel(s(it.label)))) && (
                <code className={clsx(dupes.has(key) && "text-[var(--danger)]")} data-field-key>{key || "no key"}</code>
              )}
              {it.required === true && <span>required</span>}
              {(type === "select" || type === "multiple") && <span>{optionList(it.options).length} options</span>}
              {dupes.has(key) && <span className="text-[var(--danger)]">key used twice: only the first counts</span>}
            </div>
            {expanded && (
              <Details
                item={it}
                type={type}
                onPatch={(p) => update(i, p)}
                onDuplicate={() => {
                  const label = `${s(it.label)} copy`;
                  set([...items.slice(0, i + 1), { ...it, label, name: nameFromLabel(label) }, ...items.slice(i + 1)]);
                  setOpen(i + 1);
                }}
              />
            )}
          </div>
        );
      })}
      <button
        type="button"
        onClick={() => {
          const label = freshLabel(items);
          set([...items, { label, name: nameFromLabel(label), type: "text", required: false, value: "" }]);
          setOpen(items.length);
        }}
        className="flex h-7 items-center gap-1.5 self-start rounded-md px-1.5 text-muted transition-colors hover:bg-hover hover:text-text"
      >
        <Plus size={13} /> Add field
      </button>
      <FormPreview value={value} />
    </div>
  );
}

function Details({ item, type, onPatch, onDuplicate }: { item: Item; type: string; onPatch: (p: Item) => void; onDuplicate: () => void }) {
  const row = (label: string, control: React.ReactNode) => (
    <label className="grid grid-cols-[78px_1fr] items-center gap-2 text-[11.5px] text-muted">
      <span>{label}</span>
      {control}
    </label>
  );
  const input = (k: string, placeholder = "") => (
    <input className="field h-[26px] py-0 text-[12px]" value={s(item[k])} placeholder={placeholder} onChange={(e) => onPatch({ [k]: e.target.value })} spellCheck={false} />
  );
  const options = optionList(item.options);
  return (
    <div className="flex flex-col gap-1.5 pl-[26px] pt-1">
      {row("Key", input("name", nameFromLabel(s(item.label)) || "answer_key"))}
      {type !== "hidden" && row(
        "Required",
        <button type="button" role="switch" aria-checked={item.required === true} onClick={() => onPatch({ required: item.required !== true })} className="switch justify-self-start">
          <span />
        </button>,
      )}
      {type === "number" && (
        <label className="flex items-center gap-2 text-[11.5px] text-muted">
          <input type="checkbox" checked={item.nonnegativeInteger === true} onChange={(event) => onPatch({ nonnegativeInteger: event.target.checked })} />
          Whole numbers, zero or more
        </label>
      )}
      {(type === "select" || type === "multiple") &&
        row(
          "Options",
          <textarea
            className="field resize-y py-1 text-[12px]"
            rows={3}
            value={Array.isArray(item.options) ? options.join("\n") : s(item.options)}
            placeholder={"One per line\nGreat\nOkay"}
            onChange={(e) => onPatch({ options: e.target.value })}
          />,
        )}
      {!["checkbox", "select", "multiple", "rating", "hidden"].includes(type) && row("Placeholder", input("placeholder"))}
      {type === "multiple" && (
        <p className="text-[11.5px] text-subtle" data-multiple-link-help>
          A link ticks several choices by repeating the key:
          <br />
          <code className="break-all">
            ?{s(item.name) || "key"}={options[0] ?? "A"}&amp;{s(item.name) || "key"}={options[1] ?? "B"}
          </code>
        </p>
      )}
      {type === "hidden" && <p className="text-[11.5px] text-subtle">Not shown on the page. A link sets it with ?{s(item.name) || "key"}=…, else it's the test value.</p>}
      {row("Help text", input("help", "Shown under the field"))}
      {row(
        "Test value",
        type === "checkbox" ? (
          <button
            type="button"
            role="switch"
            aria-checked={/^(true|yes|on|1)$/i.test(s(item.value))}
            onClick={() => onPatch({ value: /^(true|yes|on|1)$/i.test(s(item.value)) ? "false" : "true" })}
            className="switch justify-self-start"
          >
            <span />
          </button>
        ) : type === "multiple" ? (
          <textarea
            className="field resize-y py-1 text-[12px]"
            rows={2}
            value={s(item.value)}
            placeholder="Choices ticked, one per line"
            onChange={(e) => onPatch({ value: e.target.value })}
          />
        ) : type === "rating" ? (
          <select className="field h-[26px] py-0 text-[12px]" value={s(item.value)} onChange={(e) => onPatch({ value: e.target.value })}>
            <option value="">None</option>
            {Array.from({ length: RATING_MAX }, (_, i) => (
              <option key={i}>{i + 1}</option>
            ))}
          </select>
        ) : type === "select" ? (
          <select className="field h-[26px] py-0 text-[12px]" value={s(item.value)} onChange={(e) => onPatch({ value: e.target.value })}>
            <option value="">None</option>
            {options.map((o) => (
              <option key={o}>{o}</option>
            ))}
          </select>
        ) : (
          input("value", "Used when you press Run")
        ),
      )}
      <button type="button" onClick={onDuplicate} className="flex h-6 items-center gap-1 self-start rounded px-1 text-[11.5px] text-subtle hover:bg-hover hover:text-text">
        <Copy size={11} /> Duplicate
      </button>
    </div>
  );
}

/** The form as people will see it, read-only: answers are typed and run
 * from the Preview tab (#370). Hidden fields are left out, as on the real
 * page: their test value is set in the field's details. */
function FormPreview({ value }: { value: JsonValue }) {
  const all = useMemo(() => formFields(value), [value]);
  const fields = all.filter((f) => f.type !== "hidden");
  const hidden = all.length - fields.length;
  if (all.length === 0) return null;
  return (
    <div className="form-preview" data-form-preview>
      <div className="mb-2 flex items-center text-[11px] font-medium uppercase tracking-wide text-subtle">
        <span className="flex-1">How it looks</span>
        <button
          type="button"
          className="text-[11.5px] font-normal normal-case tracking-normal text-[var(--accent)] hover:underline"
          onClick={() => useApp.getState().setMode("preview")}
          data-form-preview-open
        >
          Fill in and run in Preview
        </button>
      </div>
      {hidden > 0 && (
        <p className="mb-2 text-[11.5px] text-subtle" data-form-preview-hidden>
          {hidden === 1 ? "1 hidden field isn't" : `${hidden} hidden fields aren't`} shown to respondents.
        </p>
      )}
      <fieldset disabled className="flex flex-col gap-3" aria-label="Form preview (read-only)">
        {fields.map((f) => (
          <FieldInput key={f.name} idPrefix="form-preview" field={f} value={initialValue(f, f.value)} error={null} onChange={() => {}} />
        ))}
      </fieldset>
    </div>
  );
}
