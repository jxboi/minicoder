// The mini app builder's edits (docs/MINI-APPS-PLAN.md, Phase 2), kept
// apart from React so `ui/tests/mini-app-builder.test.mjs` can check them:
// adding a field of a type at a slot, moving one, duplicating and
// removing, and the undo history. A field list is the Form trigger's
// format, unchanged, so a saved revision is exactly what the page checks.
import type { JsonValue } from "./types";
import { FIELD_TYPE_LABELS, RESERVED_PREFIX, nameFromLabel, optionList, type FieldType } from "./form-fields";
import { EVENT_FIELD_TYPE } from "./events";

export type Field = Record<string, JsonValue>;

/** What the left column offers, in the plan's order. */
export const PALETTE: { type: FieldType | typeof EVENT_FIELD_TYPE; label: string; hint: string }[] = [
  { type: "text", label: FIELD_TYPE_LABELS.text, hint: "One line" },
  { type: "long_text", label: FIELD_TYPE_LABELS.long_text, hint: "Several lines" },
  { type: "email", label: FIELD_TYPE_LABELS.email, hint: "An email address" },
  { type: "phone", label: FIELD_TYPE_LABELS.phone, hint: "A phone number" },
  { type: "number", label: FIELD_TYPE_LABELS.number, hint: "Any number" },
  { type: "date", label: FIELD_TYPE_LABELS.date, hint: "A day" },
  { type: "checkbox", label: FIELD_TYPE_LABELS.checkbox, hint: "Yes or no" },
  { type: "select", label: FIELD_TYPE_LABELS.select, hint: "One of a list" },
  { type: "multiple", label: FIELD_TYPE_LABELS.multiple, hint: "Several of a list" },
  { type: "rating", label: FIELD_TYPE_LABELS.rating, hint: "1 to 5 stars" },
  { type: "url", label: FIELD_TYPE_LABELS.url, hint: "http:// or https://" },
  { type: "hidden", label: FIELD_TYPE_LABELS.hidden, hint: "Set by the link" },
  { type: EVENT_FIELD_TYPE, label: "Event", hint: "Pick one of your events" },
];

/** A field type's name in the builder. */
export function typeLabel(type: string): string {
  return type === EVENT_FIELD_TYPE ? "Event" : (FIELD_TYPE_LABELS as Record<string, string>)[type] ?? type;
}

const text = (v: JsonValue | undefined) => (v == null ? "" : String(v));

export const asFields = (v: JsonValue | undefined): Field[] =>
  Array.isArray(v) ? v.map((x) => (x && typeof x === "object" && !Array.isArray(x) ? (x as Field) : {})) : [];

/** A field's key: its own, or the one its label gives. */
export const fieldKey = (f: Field) => text(f.name).trim() || nameFromLabel(text(f.label));

export const isEventField = (f: Field) => f.type === EVENT_FIELD_TYPE;

export function isFieldRequired(f: Field): boolean {
  if (text(f.type) === "hidden") return false;
  return f.required === true || (typeof f.required === "string" && /^(true|yes|on|1)$/i.test(f.required.trim()));
}

/** Required Choice / Multiple choice fields must offer at least one option (#172). */
export function fieldChoiceError(f: Field): string | null {
  const type = text(f.type) || "text";
  if ((type === "select" || type === "multiple") && isFieldRequired(f) && optionList(f.options).length === 0) {
    return "Add at least one choice for a required field.";
  }
  return null;
}

/** Validates builder fields before saving a Mini App revision (#172). */
export function validateMiniAppFields(raw: JsonValue | undefined): string | null {
  const seen = new Set<string>();
  for (const f of asFields(raw)) {
    const key = fieldKey(f);
    if (key && !key.startsWith(RESERVED_PREFIX)) {
      if (seen.has(key)) return `Use a unique key for each field. “${key}” appears more than once.`;
      seen.add(key);
    }
    if (fieldChoiceError(f)) {
      const label = text(f.label).trim() || text(f.name).trim() || typeLabel(text(f.type) || "select");
      return `Add at least one choice for required field “${label}”`;
    }
  }
  return null;
}

/** `label`, or `label 2`, `label 3`… so no two fields share a key. */
function freshLabel(fields: Field[], label: string): string {
  const taken = new Set(fields.map(fieldKey));
  if (!taken.has(nameFromLabel(label))) return label;
  for (let n = 2; ; n++) if (!taken.has(nameFromLabel(`${label} ${n}`))) return `${label} ${n}`;
}

/** A new field of `type`, labelled after its type. */
export function newField(fields: Field[], type: string): Field {
  if (type === EVENT_FIELD_TYPE) {
    const label = freshLabel(fields, "Event");
    return { label, name: nameFromLabel(label), type, required: true };
  }
  const label = freshLabel(fields, type === "text" || type === "long_text" ? "Question" : typeLabel(type));
  const field: Field = { label, name: nameFromLabel(label), type, required: false };
  if (type === "select" || type === "multiple") field.options = "Option 1\nOption 2";
  return field;
}

/** Whether a field of `type` may be added: a form has one Event field at most. */
export function canAdd(fields: Field[], type: string): boolean {
  return type !== EVENT_FIELD_TYPE || !fields.some(isEventField);
}

const clamp = (n: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, n));

/** Adds a new field of `type` at slot `at` (0 is first, `fields.length`
 * the end). Answers the list and the new field's index. */
export function insertField(fields: Field[], type: string, at = fields.length): { fields: Field[]; index: number } {
  const index = clamp(at, 0, fields.length);
  return { fields: [...fields.slice(0, index), newField(fields, type), ...fields.slice(index)], index };
}

/** Moves the field at `from` to slot `to`, a slot counted in the list as it
 * is (the drop indicator's slot: 0 is above the first field, `length`
 * below the last). Answers the list and where the field ends up. */
export function moveToSlot(fields: Field[], from: number, to: number): { fields: Field[]; index: number } {
  if (from < 0 || from >= fields.length) return { fields, index: from };
  const slot = clamp(to, 0, fields.length);
  const index = slot > from ? slot - 1 : slot;
  if (index === from) return { fields, index };
  const next = [...fields];
  const [f] = next.splice(from, 1);
  next.splice(index, 0, f);
  return { fields: next, index };
}

/** Moves the field at `from` up (`-1`) or down (`1`): Alt+Up / Alt+Down. */
export function moveBy(fields: Field[], from: number, by: -1 | 1): { fields: Field[]; index: number } {
  const to = from + by;
  if (to < 0 || to >= fields.length) return { fields, index: from };
  return moveToSlot(fields, from, by < 0 ? to : to + 1);
}

/** A copy of the field at `i` right below it, with its own key. An Event
 * field isn't copied: a form has one. */
export function duplicateField(fields: Field[], i: number): { fields: Field[]; index: number } {
  const f = fields[i];
  if (!f || isEventField(f)) return { fields, index: i };
  const label = freshLabel(fields, `${text(f.label) || typeLabel(text(f.type))} copy`);
  const copy = { ...f, label, name: nameFromLabel(label) };
  return { fields: [...fields.slice(0, i + 1), copy, ...fields.slice(i + 1)], index: i + 1 };
}

/** Removes the field at `i`; answers the field to select next (the one
 * below, else the one above, else none). */
export function removeField(fields: Field[], i: number): { fields: Field[]; index: number | null } {
  if (i < 0 || i >= fields.length) return { fields, index: null };
  const next = fields.filter((_, j) => j !== i);
  return { fields: next, index: next.length ? Math.min(i, next.length - 1) : null };
}

/** Whether a field's key was set by hand rather than following its label (#280). */
export function keyIsCustom(f: Field): boolean {
  const name = text(f.name);
  return !!name && name !== nameFromLabel(text(f.label));
}

/** Sets a field's label; its key follows until it's edited on its own. */
export function relabel(f: Field, label: string): Field {
  const name = text(f.name);
  const follows = !name || name === nameFromLabel(text(f.label));
  return follows ? { ...f, label, name: nameFromLabel(label) } : { ...f, label };
}

/** Changes a field's type, keeping what still applies. */
export function retype(f: Field, type: string): Field {
  const next: Field = { ...f, type };
  if ((type === "select" || type === "multiple") && !optionList(f.options).length) next.options = "Option 1\nOption 2";
  if (type === "hidden") next.required = false;
  delete next.value;
  return next;
}

// Undo and redo. The history keeps earlier and later field lists; the
// current one is the draft's. Typing in one box (the same `group`) within
// a second and a half makes one step, so undo takes back a word, not a
// letter.

export interface History {
  past: Field[][];
  future: Field[][];
  group: string | null;
  at: number;
}

export const emptyHistory = (): History => ({ past: [], future: [], group: null, at: 0 });

/** The most steps kept. */
export const HISTORY_LIMIT = 200;
const GROUP_MS = 1500;

/** Records a change from `before`. `group` names a run of edits that make
 * one step (`label:3` for typing in field 3's label). */
export function record(h: History, before: Field[], group: string | null = null, now = Date.now()): History {
  if (group && h.group === group && now - h.at < GROUP_MS) return { ...h, future: [], at: now };
  return { past: [...h.past, before].slice(-HISTORY_LIMIT), future: [], group, at: now };
}

/** Steps back from `current`: the list to show, or null with nothing to undo. */
export function undo(h: History, current: Field[]): { history: History; fields: Field[] } | null {
  if (!h.past.length) return null;
  return {
    history: { past: h.past.slice(0, -1), future: [current, ...h.future], group: null, at: 0 },
    fields: h.past[h.past.length - 1],
  };
}

export function redo(h: History, current: Field[]): { history: History; fields: Field[] } | null {
  if (!h.future.length) return null;
  return {
    history: { past: [...h.past, current], future: h.future.slice(1), group: null, at: 0 },
    fields: h.future[0],
  };
}
