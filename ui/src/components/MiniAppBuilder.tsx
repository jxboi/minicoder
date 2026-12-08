// A mini app's Fields tab (docs/MINI-APPS-PLAN.md, Phase 2): a three-column
// builder. Field types on the left, the form in the middle as guests will
// see it, and the selected field's settings on the right. Drag a type onto
// the form or click it to add it at the end; drag a field to move it, or
// use Alt+Up / Alt+Down. Delete, Backspace and ⌘D act on the selected
// field, and ⌘Z / ⇧⌘Z undo and redo. The fields stay the Form trigger's
// format, and saving writes a new revision, so earlier records keep their
// answers. The edits themselves are `lib/builder.ts`.
import { useEffect, useMemo, useRef, useState, type DragEvent, type KeyboardEvent, type ReactNode } from "react";
import {
  AlignLeft,
  ArrowDown,
  ArrowUp,
  BookmarkPlus,
  CalendarDays,
  Calendar,
  CircleDot,
  Copy,
  Ellipsis,
  Eye,
  EyeOff,
  GripVertical,
  Hash,
  Link,
  ListChecks,
  Mail,
  Phone,
  Redo2,
  Sparkles,
  SquareCheck,
  Star,
  Trash2,
  Type,
  Undo2,
  X,
} from "lucide-react";
import clsx from "clsx";
import { api } from "../lib/ipc";
import { FIELD_TYPES, fieldError, formFields, initialValue, nameFromLabel, optionList, typedValue, type FieldValue, type FormField } from "../lib/form-fields";
import { EVENT_FIELD_TYPE, eventWhen, pickOptions, seatsText } from "../lib/events";
import {
  PALETTE,
  asFields,
  canAdd,
  duplicateField,
  fieldChoiceError,
  fieldKey,
  insertField,
  isEventField,
  moveBy,
  moveToSlot,
  relabel,
  removeField,
  retype,
  typeLabel,
  type Field,
} from "../lib/builder";
import type { JsonValue } from "../lib/types";
import { FieldInput } from "../preview/InputForm";
import { EventPicker } from "./MiniAppEventPicker";
import { DEFAULT_SETTINGS, useMiniApps } from "../store/miniApps";
import { useEvents } from "../store/events";
import { useApp } from "../store/app";
import { toast } from "../store/toast";

const ICONS: Record<string, typeof Type> = {
  text: Type,
  long_text: AlignLeft,
  email: Mail,
  phone: Phone,
  number: Hash,
  date: Calendar,
  checkbox: SquareCheck,
  select: CircleDot,
  multiple: ListChecks,
  rating: Star,
  url: Link,
  hidden: EyeOff,
  [EVENT_FIELD_TYPE]: CalendarDays,
};

/** What each type accepts, shown under its settings. */
const RULES: Record<string, string> = {
  text: "Any text on one line.",
  long_text: "Any text, over several lines.",
  email: "An address like name@example.com.",
  phone: "Digits with spaces, dots, dashes or brackets, and an optional + in front: 7 to 15 digits.",
  number: "Any number, decimals allowed.",
  date: "A day, sent as YYYY-MM-DD.",
  checkbox: "Ticked or not. Required means it must be ticked.",
  select: "One of the choices.",
  multiple: "Any of the choices. Required means at least one.",
  rating: "A whole number from 1 to 5.",
  url: "A web address starting with http:// or https://.",
  hidden: "Not shown on the page. A link sets it with ?key=…, else it's the value below.",
  [EVENT_FIELD_TYPE]: "One of the events ticked below that still takes sign-ups. Each record takes a seat.",
};

/** What's being dragged: a type from the left, or a field of the form.
 * (dataTransfer can't be read during dragover.) */
type Dragging = { type: string } | { index: number } | null;
const FIELD_MIME = "application/x-minicoder-field";

const s = (v: JsonValue | undefined) => (v == null ? "" : String(v));

/** One field as the page shows it; an Event field is the parsed field
 * with its own type. */
function parsed(f: Field): FormField | null {
  return formFields([f])[0] ?? null;
}

/** `compact` drops the settings column, for when **Try it** takes the
 * right side. */
export function MiniAppBuilder({ compact = false }: { compact?: boolean }) {
  const draft = useMiniApps((st) => st.draft)!;
  const history = useMiniApps((st) => st.history[st.draft?.id ?? ""]);
  const fields = useMemo(() => asFields(draft.fields), [draft.fields]);
  const [selected, setSelected] = useState<number | null>(() => {
    const invalid = fields.findIndex((f) => fieldChoiceError(f) !== null);
    return invalid !== -1 ? invalid : fields.length ? 0 : null;
  });
  const [guest, setGuest] = useState(false);
  const [slot, setSlot] = useState<number | null>(null);
  const [menu, setMenu] = useState<number | null>(null);
  const [saveAs, setSaveAs] = useState(false);
  const [drafting, setDrafting] = useState(false);
  const [suggestion, setSuggestion] = useState<Field[] | null>(null);
  const dragging = useRef<Dragging>(null);
  const list = useRef<HTMLDivElement>(null);
  const events = useEvents((st) => st.list);
  useEffect(() => {
    void useEvents.getState().refresh();
  }, []);

  const sel = selected != null && selected < fields.length ? selected : null;
  // A field's menu closes on a click anywhere else.
  useEffect(() => {
    if (menu == null) return;
    const close = (e: MouseEvent) => {
      if (!(e.target as HTMLElement | null)?.closest(".builder-menu, .builder-menu-button")) setMenu(null);
    };
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [menu]);
  const edit = (next: Field[], group?: string) => useMiniApps.getState().editFields(next, group);
  const focusField = (i: number | null) =>
    requestAnimationFrame(() => {
      if (i == null) list.current?.focus();
      else list.current?.querySelector<HTMLElement>(`[data-index="${i}"]`)?.focus();
    });
  const apply = (r: { fields: Field[]; index: number | null }, focus = false) => {
    if (r.fields !== fields) edit(r.fields);
    setSelected(r.index);
    if (focus) focusField(r.index);
  };

  const add = (type: string, at?: number) => {
    if (!canAdd(fields, type)) {
      toast("A form has one Event field.");
      return;
    }
    apply(insertField(fields, type, at));
  };

  // ⌘Z and ⇧⌘Z, except where a text box has its own undo.
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.key.toLowerCase() !== "z") return;
      const t = e.target as HTMLElement | null;
      if (t?.closest("input, textarea, select, [contenteditable=true]")) return;
      e.preventDefault();
      const st = useMiniApps.getState();
      if (e.shiftKey) st.redoFields();
      else st.undoFields();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const onFieldKey = (e: KeyboardEvent, i: number) => {
    const mod = e.metaKey || e.ctrlKey;
    if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      apply(moveBy(fields, i, e.key === "ArrowUp" ? -1 : 1), true);
    } else if (!mod && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      const j = Math.max(0, Math.min(fields.length - 1, i + (e.key === "ArrowUp" ? -1 : 1)));
      setSelected(j);
      focusField(j);
    } else if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      apply(removeField(fields, i), true);
    } else if (mod && e.key.toLowerCase() === "d") {
      e.preventDefault();
      apply(duplicateField(fields, i), true);
    } else if (e.key === "Enter") {
      e.preventDefault();
      document.querySelector<HTMLInputElement>("[data-builder-label]")?.focus();
    } else if (e.key === "Escape") {
      setMenu(null);
    }
  };

  // Drag and drop: the slot under the pointer, between two fields.
  const slotAt = (y: number) => {
    const cards = [...(list.current?.querySelectorAll<HTMLElement>("[data-index]") ?? [])];
    const i = cards.findIndex((c) => {
      const r = c.getBoundingClientRect();
      return y < r.top + r.height / 2;
    });
    return i === -1 ? cards.length : i;
  };
  const onDragOver = (e: DragEvent) => {
    const d = dragging.current;
    if (!d) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "type" in d ? "copy" : "move";
    const at = slotAt(e.clientY);
    // A field dropped where it is goes nowhere: no indicator.
    setSlot("index" in d && (at === d.index || at === d.index + 1) ? null : at);
  };
  const onDrop = (e: DragEvent) => {
    const d = dragging.current;
    if (!d) return;
    e.preventDefault();
    const at = slotAt(e.clientY);
    if ("type" in d) add(d.type, at);
    else apply(moveToSlot(fields, d.index, at));
    dragging.current = null;
    setSlot(null);
  };
  const endDrag = () => {
    dragging.current = null;
    setSlot(null);
  };

  const link = draft.settings.event ?? DEFAULT_SETTINGS.event;
  const options = useMemo(() => pickOptions(events, link, Date.now()), [events, link]);
  const canUndo = !!history?.past.length;
  const canRedo = !!history?.future.length;

  return (
    <div className="builder" data-builder>
      <aside className="builder-palette" aria-label="Field types">
        <div className="builder-heading">Add a field</div>
        <p className="mb-2 px-1 text-[11px] text-subtle">Drag one onto the form, or click to add it at the end.</p>
        {PALETTE.map((p) => {
          const Icon = ICONS[p.type] ?? Type;
          const ok = canAdd(fields, p.type);
          return (
            <button
              key={p.type}
              type="button"
              className="builder-type"
              draggable={ok && !guest}
              disabled={!ok || guest}
              data-type={p.type}
              title={ok ? `${p.hint}. Click to add at the end, or drag onto the form.` : "This form has its Event field"}
              onClick={() => add(p.type)}
              onDragStart={(e) => {
                dragging.current = { type: p.type };
                e.dataTransfer.setData(FIELD_MIME, p.type);
                e.dataTransfer.effectAllowed = "copy";
              }}
              onDragEnd={endDrag}
            >
              <Icon size={13} className="shrink-0 text-subtle" />
              <span className="truncate">{p.label}</span>
            </button>
          );
        })}
      </aside>

      <section className="builder-form" aria-label="The form">
        <div className="builder-toolbar">
          <button type="button" className="builder-tool" onClick={() => useMiniApps.getState().undoFields()} disabled={!canUndo} title="Undo (⌘Z)" aria-label="Undo">
            <Undo2 size={13} />
          </button>
          <button type="button" className="builder-tool" onClick={() => useMiniApps.getState().redoFields()} disabled={!canRedo} title="Redo (⇧⌘Z)" aria-label="Redo">
            <Redo2 size={13} />
          </button>
          <span className="mx-1 h-4 w-px bg-[var(--line)]" />
          <button
            type="button"
            className={clsx("builder-tool gap-1.5 px-2", guest && "is-on")}
            aria-pressed={guest}
            onClick={() => {
              setGuest((g) => !g);
              setMenu(null);
            }}
            title="Check the draft's fields and answers"
          >
            <Eye size={13} /> Preview as guest
          </button>
          <span className="flex-1" />
          <button type="button" className="builder-tool gap-1.5 px-2" onClick={() => setDrafting(true)} title="Describe the form and let the copilot suggest its fields" aria-label="Draft with copilot">
            <Sparkles size={13} /> {!compact && "Draft with copilot"}
          </button>
          <button type="button" className="builder-tool gap-1.5 px-2" onClick={() => setSaveAs(true)} title="Keep these fields and settings as a template for new mini apps" aria-label="Save as template">
            <BookmarkPlus size={13} /> {!compact && "Save as template"}
          </button>
        </div>
        <div className="builder-canvas">
          {drafting && (
            <CopilotDraft
              onClose={() => setDrafting(false)}
              onSuggest={(f) => {
                setSuggestion(f);
                setDrafting(false);
              }}
            />
          )}
          {suggestion && (
            <Suggestion
              fields={suggestion}
              onUse={(replace) => {
                const next = replace ? suggestion : [...fields, ...suggestion];
                edit(uniqueKeys(next));
                setSelected(replace ? 0 : fields.length);
                setSuggestion(null);
              }}
              onDismiss={() => setSuggestion(null)}
            />
          )}
          <div className="builder-page">
            <h2 className="text-[15px] font-semibold">{draft.name || "Untitled"}</h2>
            {draft.settings.description && <p className="mt-1 whitespace-pre-wrap text-[12.5px] text-muted">{draft.settings.description}</p>}
            {guest ? (
              <GuestPreview fields={fields} options={options} />
            ) : (
              <>
                <div
                  ref={list}
                  role="listbox"
                  aria-label="Form fields"
                  tabIndex={fields.length ? -1 : 0}
                  className="builder-fields"
                  onDragOver={onDragOver}
                  onDragLeave={(e) => {
                    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setSlot(null);
                  }}
                  onDrop={onDrop}
                >
                  {fields.length === 0 && (
                    <div className="builder-empty" data-drop-empty>
                      {slot != null ? "Drop it here" : "No fields yet. Drag a field type here, or click one on the left."}
                    </div>
                  )}
                  {fields.map((f, i) => (
                    <div key={i} className="contents">
                      {slot === i && <div className="builder-drop" data-drop-slot={i} />}
                      <FieldCard
                        field={f}
                        index={i}
                        count={fields.length}
                        duplicateKey={fields.some((other, j) => j !== i && fieldKey(other) === fieldKey(f))}
                        selected={sel === i}
                        focusable={sel === i || (sel == null && i === 0)}
                        menu={menu === i}
                        options={options}
                        onSelect={() => setSelected(i)}
                        onKeyDown={(e) => onFieldKey(e, i)}
                        onMenu={(open) => setMenu(open ? i : null)}
                        onAction={(a) => {
                          setMenu(null);
                          if (a === "up" || a === "down") apply(moveBy(fields, i, a === "up" ? -1 : 1), true);
                          else if (a === "duplicate") apply(duplicateField(fields, i), true);
                          else apply(removeField(fields, i), true);
                        }}
                        onDragStart={(e) => {
                          dragging.current = { index: i };
                          e.dataTransfer.setData(FIELD_MIME, String(i));
                          e.dataTransfer.effectAllowed = "move";
                          setSelected(i);
                        }}
                        onDragEnd={endDrag}
                      />
                    </div>
                  ))}
                  {fields.length > 0 && slot === fields.length && <div className="builder-drop" data-drop-slot={fields.length} />}
                </div>
                <div className="mt-4">
                  <button type="button" className="btn-primary pointer-events-none" tabIndex={-1}>
                    {draft.settings.submitLabel || "Submit"}
                  </button>
                </div>
              </>
            )}
          </div>
          {!guest && (
            <p className="mt-3 text-center text-[11px] text-subtle">
              ↑↓ pick a field · Alt+↑↓ move it · ⌘D duplicate · Delete remove · ⌘Z undo
            </p>
          )}
        </div>
      </section>

      {!compact && (
        <aside className="builder-settings" aria-label="Field settings">
          {sel == null ? (
          <div className="p-4 text-[12px] text-muted">
            <p className="font-medium text-text">No field selected</p>
            <p className="mt-1">Pick a field on the form to edit its label, key and rules.</p>
            <p className="mt-3 text-[11.5px] text-subtle">
              Changing a label keeps the key, so earlier records keep their answers. Saving makes a new revision.
            </p>
          </div>
        ) : (
          <FieldSettings
            key={sel}
            index={sel}
            fields={fields}
            onPatch={(next, group) => edit(fields.map((f, j) => (j === sel ? next : f)), group)}
            onAction={(a) => {
              if (a === "up" || a === "down") apply(moveBy(fields, sel, a === "up" ? -1 : 1));
              else if (a === "duplicate") apply(duplicateField(fields, sel));
              else apply(removeField(fields, sel));
            }}
          />
        )}
        </aside>
      )}
      {saveAs && <SaveAsTemplate onClose={() => setSaveAs(false)} />}
    </div>
  );
}

type Action = "up" | "down" | "duplicate" | "delete";

function FieldCard({
  field,
  index,
  count,
  duplicateKey,
  selected,
  focusable,
  menu,
  options,
  onSelect,
  onKeyDown,
  onMenu,
  onAction,
  onDragStart,
  onDragEnd,
}: {
  field: Field;
  index: number;
  count: number;
  duplicateKey: boolean;
  selected: boolean;
  focusable: boolean;
  menu: boolean;
  options: ReturnType<typeof pickOptions>;
  onSelect: () => void;
  onKeyDown: (e: KeyboardEvent) => void;
  onMenu: (open: boolean) => void;
  onAction: (a: Action) => void;
  onDragStart: (e: DragEvent) => void;
  onDragEnd: () => void;
}) {
  const key = fieldKey(field);
  const type = s(field.type) || "text";
  const f = parsed(field);
  const choiceError = fieldChoiceError(field);
  let body: ReactNode;
  if (!f) body = <p className="text-[12px] text-[var(--danger)]">This field has no label or key.</p>;
  else if (isEventField(field))
    body = <EventPicker id={`builder-${key}`} label={f.label} required={f.required} options={options} value="" error={null} onChange={() => {}} />;
  else if (type === "hidden")
    body = (
      <p className="text-[12px] text-muted">
        <EyeOff size={11} className="mr-1 inline" />
        <span className="font-medium text-text">{f.label}</span> · hidden, set by the link with <code>?{f.name}=…</code>
      </p>
    );
  else body = <FieldInput idPrefix="builder" field={f} value={initialValue(f, f.type === "checkbox" ? false : "")} error={choiceError} onChange={() => {}} />;
  return (
    <div
      role="option"
      aria-selected={selected}
      aria-label={`${f?.label || key || "Field"}, ${typeLabel(type)}, ${index + 1} of ${count}${duplicateKey ? ", duplicate key" : ""}`}
      tabIndex={focusable ? 0 : -1}
      data-index={index}
      data-field={key}
      className="builder-field"
      draggable
      onDragStart={onDragStart}
      onDragEnd={onDragEnd}
      onClick={onSelect}
      onFocus={onSelect}
      onKeyDown={onKeyDown}
    >
      <span className="builder-grip" aria-hidden>
        <GripVertical size={13} />
      </span>
      <div className="min-w-0 flex-1" inert>
        {body}
        {duplicateKey && <p className="mt-1 text-[11.5px] text-danger">Duplicate key “{key}”</p>}
      </div>
      <div className="relative">
        <button
          type="button"
          className="builder-menu-button"
          aria-label="Field menu"
          aria-haspopup="menu"
          aria-expanded={menu}
          tabIndex={-1}
          onClick={(e) => {
            e.stopPropagation();
            onMenu(!menu);
          }}
        >
          <Ellipsis size={13} />
        </button>
        {menu && (
          <div role="menu" className="builder-menu" onClick={(e) => e.stopPropagation()}>
            <MenuItem icon={<ArrowUp size={12} />} label="Move up" hint="Alt+↑" disabled={index === 0} onClick={() => onAction("up")} />
            <MenuItem icon={<ArrowDown size={12} />} label="Move down" hint="Alt+↓" disabled={index === count - 1} onClick={() => onAction("down")} />
            <MenuItem icon={<Copy size={12} />} label="Duplicate" hint="⌘D" disabled={isEventField(field)} onClick={() => onAction("duplicate")} />
            <MenuItem icon={<Trash2 size={12} />} label="Delete" hint="⌫" danger onClick={() => onAction("delete")} />
          </div>
        )}
      </div>
    </div>
  );
}

function MenuItem({ icon, label, hint, disabled, danger, onClick }: { icon: ReactNode; label: string; hint: string; disabled?: boolean; danger?: boolean; onClick: () => void }) {
  return (
    <button type="button" role="menuitem" className={clsx("builder-menu-item", danger && "text-[var(--danger)]")} disabled={disabled} onClick={onClick}>
      {icon}
      <span className="flex-1 text-left">{label}</span>
      <span className="text-subtle">{hint}</span>
    </button>
  );
}

/** The right column: the selected field's label, key, rules and choices. */
export function FieldSettings({
  index,
  fields,
  onPatch,
  onAction,
}: {
  index: number;
  fields: Field[];
  onPatch: (f: Field, group?: string) => void;
  onAction: (a: Action) => void;
}) {
  const f = fields[index];
  const type = s(f.type) || "text";
  const event = isEventField(f);
  const key = fieldKey(f);
  const taken = fields.some((g, j) => j !== index && fieldKey(g) === key);
  const missingChoices = fieldChoiceError(f);
  const Icon = ICONS[type] ?? Type;
  const row = (label: string, control: ReactNode, hint?: ReactNode) => (
    <label className="flex flex-col gap-1">
      <span className="text-[11.5px] font-medium text-muted">{label}</span>
      {control}
      {hint && <span className="text-[11px] text-subtle">{hint}</span>}
    </label>
  );
  const input = (k: string, placeholder = "") => (
    <input
      className="field"
      value={s(f[k])}
      placeholder={placeholder}
      spellCheck={false}
      onChange={(e) => onPatch({ ...f, [k]: e.target.value }, `${k}:${index}`)}
    />
  );
  return (
    <div className="flex flex-col gap-3 p-4" data-field-settings={key}>
      <div className="flex items-center gap-2">
        <Icon size={14} className="text-subtle" />
        <span className="text-[13px] font-semibold">{typeLabel(type)}</span>
        <span className="flex-1" />
        <span className="text-[11px] text-subtle">
          {index + 1} of {fields.length}
        </span>
      </div>
      {row(
        "Label",
        <input
          data-builder-label
          className="field"
          value={s(f.label)}
          onChange={(e) => onPatch(relabel(f, e.target.value), `label:${index}`)}
        />,
      )}
      {row(
        "Key",
        <input
          className={clsx("field font-mono text-[12px]", taken && "is-invalid")}
          value={s(f.name)}
          placeholder={nameFromLabel(s(f.label)) || "answer_key"}
          spellCheck={false}
          onChange={(e) => onPatch({ ...f, name: e.target.value }, `name:${index}`)}
        />,
        taken ? "Another field has this key: only the first counts." : "Names the answer in records and workflows. It follows the label until you edit it.",
      )}
      {!event &&
        row(
          "Type",
          <select className="field" value={type} onChange={(e) => onPatch(retype(f, e.target.value))}>
            {FIELD_TYPES.map((t) => (
              <option key={t} value={t}>
                {typeLabel(t)}
              </option>
            ))}
          </select>,
        )}
      {type !== "hidden" && (
        <div className="flex items-center justify-between">
          <span className="text-[11.5px] font-medium text-muted">Required</span>
          <button type="button" role="switch" aria-label="Required" aria-checked={f.required === true} onClick={() => onPatch({ ...f, required: f.required !== true })} className="switch">
            <span />
          </button>
        </div>
      )}
      {["text", "long_text", "email", "phone", "number", "url"].includes(type) && row("Placeholder", input("placeholder"))}
      {type !== "hidden" && row("Help text", input("help", "Shown under the field"))}
      {(type === "select" || type === "multiple") &&
        row(
          "Choices",
          <textarea
            className={clsx("field h-auto resize-y py-1.5", missingChoices && "is-invalid")}
            aria-invalid={!!missingChoices || undefined}
            rows={5}
            value={Array.isArray(f.options) ? optionList(f.options).join("\n") : s(f.options)}
            placeholder={"One per line"}
            onChange={(e) => onPatch({ ...f, options: e.target.value }, `options:${index}`)}
          />,
          missingChoices ? (
            <span className="text-[11.5px] text-[var(--danger)]" data-choice-error>
              {missingChoices}
            </span>
          ) : (
            `${optionList(f.options).length} choices, one per line.`
          ),
        )}
      {type === "hidden" && row("Value", input("value"), "Used when the link doesn't set it.")}
      {event && <EventChoices />}
      <div className="rounded-md bg-[var(--bg)] p-2.5 text-[11.5px] text-muted" data-field-rules>
        <span className="font-medium text-text">Accepts: </span>
        {RULES[type] ?? RULES.text}
      </div>
      <div className="flex flex-wrap gap-1.5 border-t border-line pt-3">
        <button type="button" className="btn h-7" disabled={index === 0} onClick={() => onAction("up")} title="Move up (Alt+↑)">
          <ArrowUp size={12} /> Up
        </button>
        <button type="button" className="btn h-7" disabled={index === fields.length - 1} onClick={() => onAction("down")} title="Move down (Alt+↓)">
          <ArrowDown size={12} /> Down
        </button>
        <button type="button" className="btn h-7" disabled={event} onClick={() => onAction("duplicate")} title="Duplicate (⌘D)">
          <Copy size={12} /> Duplicate
        </button>
        <button type="button" className="btn h-7 text-[var(--danger)]" onClick={() => onAction("delete")} title="Delete (⌫)">
          <Trash2 size={12} /> Delete
        </button>
      </div>
    </div>
  );
}

/** The Event field's events: the ones guests may pick. */
function EventChoices() {
  const draft = useMiniApps((st) => st.draft)!;
  const events = useEvents((st) => st.list);
  const link = draft.settings.event ?? DEFAULT_SETTINGS.event;
  const tick = (id: string, on: boolean) =>
    useMiniApps.getState().edit({
      settings: {
        ...draft.settings,
        event: { ...link, mode: "guest_picks", eventIds: on ? [...link.eventIds.filter((x) => x !== id), id] : link.eventIds.filter((x) => x !== id) },
      },
    });
  return (
    <div className="flex flex-col gap-1.5" role="group" aria-label="Events guests may pick" data-builder-events>
      <span className="text-[11.5px] font-medium text-muted">Events guests may pick</span>
      {events.length === 0 ? (
        <p className="text-[12px] text-muted">
          No events yet.{" "}
          <button type="button" className="text-accent underline" onClick={() => useApp.getState().setEvents(true)}>
            Make one in Events
          </button>
          .
        </p>
      ) : (
        events.map((e) => (
          <label key={e.id} className="flex items-center gap-2 text-[12px]">
            <input type="checkbox" checked={link.eventIds.includes(e.id)} onChange={(x) => tick(e.id, x.target.checked)} />
            <span className="min-w-0 flex-1 truncate">
              <span className="font-medium">{e.name}</span> <span className="text-subtle">{eventWhen(e).split(" – ")[0]}</span>
            </span>
            <span className="shrink-0 tabular-nums text-[11px] text-subtle">{seatsText(e)}</span>
          </label>
        ))
      )}
    </div>
  );
}

/** Field validation for the unsaved draft. */
function GuestPreview({ fields, options }: { fields: Field[]; options: ReturnType<typeof pickOptions> }) {
  const all = useMemo(() => formFields(fields as JsonValue), [fields]);
  const shown = all.filter((f) => f.type !== "hidden");
  const events = new Set(fields.filter(isEventField).map(fieldKey));
  const [typed, setTyped] = useState<Record<string, FieldValue>>({});
  const [tried, setTried] = useState(false);
  const [checked, setChecked] = useState(false);
  const value = (f: FormField) => initialValue(f, Object.hasOwn(typed, f.name) ? typed[f.name] : f.type === "checkbox" ? false : "");
  const errors = shown.map((f) => fieldError(f, value(f)));
  return (
    <form
      className="mt-4 flex flex-col gap-3"
      noValidate
      data-guest-preview
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        setChecked(!errors.some(Boolean));
      }}
    >
      <p className="text-[12px] text-muted">Checks field answers only. Event availability is checked in Try it.</p>
      {shown.length === 0 && <p className="text-[12px] text-muted">This form has no fields yet.</p>}
      {shown.map((f, i) =>
        events.has(f.name) ? (
          <EventPicker
            key={f.name}
            id={`guest-${f.name}`}
            label={f.label}
            required={f.required}
            options={options}
            value={String(value(f) ?? "")}
            error={tried ? errors[i] : null}
            onChange={(v) => {
              setChecked(false);
              setTyped((t) => ({ ...t, [f.name]: v }));
            }}
          />
        ) : (
          <FieldInput
            key={f.name}
            idPrefix="guest"
            field={f}
            value={value(f)}
            error={tried ? errors[i] : null}
            onChange={(v) => {
              setChecked(false);
              setTyped((t) => ({ ...t, [f.name]: v }));
            }}
          />
        ),
      )}
      {checked && (
        <p className="mini-app-thanks mt-0 text-[12.5px]" role="status">
          Field answers pass validation: {shown.map((f) => `${f.label} ${JSON.stringify(typedValue(f, value(f)))}`).join(", ")}.
        </p>
      )}
      <div className="flex items-center gap-2">
        <button type="submit" className="btn-primary">
          Check answers
        </button>
        <span className="text-[11px] text-subtle">Preview: nothing is saved.</span>
      </div>
    </form>
  );
}

/** Keys made unique by `_2`, `_3`… so suggested fields don't clash. */
function uniqueKeys(fields: Field[]): Field[] {
  const seen = new Set<string>();
  return fields.map((f) => {
    let key = fieldKey(f);
    const base = key;
    for (let n = 2; seen.has(key); n++) key = `${base}_${n}`;
    seen.add(key);
    return key === fieldKey(f) ? f : { ...f, name: key };
  });
}

/** **Draft with copilot**: describe the form; the copilot drafts a Form
 * trigger, and its fields come back as a suggestion. */
function CopilotDraft({ onClose, onSuggest }: { onClose: () => void; onSuggest: (fields: Field[]) => void }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const run = async () => {
    if (!text.trim()) return;
    setBusy(true);
    try {
      const draft = await api.copilotDescribe(
        `Make a form people fill in: ${text.trim()}. Start with a Form trigger (trigger.form) whose fields are the form's questions; only its fields matter.`,
        () => {},
      );
      const form = draft.nodes.find((n) => n.kind === "trigger.form");
      const raw = asFields((form?.config as Record<string, JsonValue> | undefined)?.fields);
      const fields = raw.filter((f) => (FIELD_TYPES as readonly string[]).includes(s(f.type) || "text") && fieldKey(f));
      if (!fields.length) toast("The copilot didn't suggest any fields. Try describing the questions.");
      else onSuggest(fields.map((f) => ({ ...f, type: s(f.type) || "text" })));
    } catch (e) {
      const err = e as { message?: string } | string;
      toast(`The copilot couldn't draft it: ${typeof err === "string" ? err : (err.message ?? String(e))}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="builder-callout" data-copilot-draft>
      <div className="flex items-center gap-2">
        <Sparkles size={13} className="text-accent" />
        <span className="text-[12.5px] font-medium">Describe the form</span>
        <span className="flex-1" />
        <button type="button" className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text" onClick={onClose} aria-label="Close">
          <X size={13} />
        </button>
      </div>
      <textarea
        autoFocus
        className="field mt-2 h-auto w-full resize-y py-1.5"
        rows={2}
        placeholder="An RSVP form with dietary needs"
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) void run();
          if (e.key === "Escape") onClose();
        }}
      />
      <div className="mt-2 flex items-center gap-2">
        <button type="button" className="btn-primary h-7" disabled={busy || !text.trim()} onClick={() => void run()}>
          {busy ? "Drafting…" : "Suggest fields"}
        </button>
        <span className="text-[11px] text-subtle">You'll see the fields before anything changes.</span>
      </div>
    </div>
  );
}

function Suggestion({ fields, onUse, onDismiss }: { fields: Field[]; onUse: (replace: boolean) => void; onDismiss: () => void }) {
  return (
    <div className="builder-callout" data-copilot-suggestion>
      <div className="flex items-center gap-2">
        <Sparkles size={13} className="text-accent" />
        <span className="text-[12.5px] font-medium">The copilot suggests {fields.length} fields</span>
      </div>
      <ul className="mt-2 flex flex-col gap-1 text-[12px]">
        {fields.map((f, i) => (
          <li key={i} className="flex items-center gap-2">
            <span className="font-medium">{s(f.label) || fieldKey(f)}</span>
            <span className="text-subtle">{typeLabel(s(f.type))}</span>
            {f.required === true && <span className="text-subtle">· required</span>}
          </li>
        ))}
      </ul>
      <div className="mt-2 flex gap-2">
        <button type="button" className="btn-primary h-7" onClick={() => onUse(true)}>
          Use these fields
        </button>
        <button type="button" className="btn h-7" onClick={() => onUse(false)}>
          Add to the end
        </button>
        <button type="button" className="btn h-7" onClick={onDismiss}>
          Dismiss
        </button>
      </div>
    </div>
  );
}

/** **Save as template**: the fields and settings as they are now, for
 * **New mini app**'s gallery under **Yours**. */
function SaveAsTemplate({ onClose }: { onClose: () => void }) {
  const draft = useMiniApps((st) => st.draft)!;
  const [name, setName] = useState(draft.name);
  const [busy, setBusy] = useState(false);
  const save = async () => {
    setBusy(true);
    try {
      const t = await api.saveMiniAppTemplate(name, draft.fields, draft.settings);
      toast(`Saved “${t.name}” as a template. New mini app offers it under Yours.`);
      onClose();
    } catch (e) {
      toast(`Couldn't save the template: ${e}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-[var(--overlay)] p-6" onMouseDown={onClose}>
      <form
        role="dialog"
        aria-modal="true"
        aria-label="Save as template"
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => e.key === "Escape" && onClose()}
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
        className="pop-in flex w-[400px] max-w-full flex-col gap-3 rounded-xl border border-line bg-surface p-5 shadow-pop"
      >
        <h2 className="text-[14px] font-semibold">Save as template</h2>
        <p className="text-[12.5px] text-muted">
          Keeps these {asFields(draft.fields).length} fields and the form's settings. The events it links aren't kept: a new app asks for them.
        </p>
        <label className="flex flex-col gap-1">
          <span className="text-[11.5px] font-medium text-muted">Template name</span>
          <input className="field" autoFocus value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <div className="flex justify-end gap-2">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn-primary" disabled={busy || !name.trim()}>
            Save template
          </button>
        </div>
      </form>
    </div>
  );
}
