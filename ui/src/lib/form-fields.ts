// A form's fields, read from a Form or Manual trigger's config and checked
// the way the Rust side (`flow-nodes/src/nodes/form.rs`) checks a
// submission, so Preview and the shared page agree on what's valid.
import type { JsonValue } from "./types";

export const FIELD_TYPES = ["text", "long_text", "number", "email", "select", "checkbox", "date"] as const;
export type FieldType = (typeof FIELD_TYPES)[number] | "file";

export const FIELD_TYPE_LABELS: Record<FieldType, string> = {
  text: "Short text",
  long_text: "Long text",
  number: "Number",
  email: "Email",
  select: "Choice",
  checkbox: "Checkbox",
  date: "Date",
  file: "File path",
};

/** One field, as the Preview form and the editor see it. */
export interface FormField {
  /** The answer's key in the run's input. */
  name: string;
  label: string;
  type: FieldType;
  required: boolean;
  options: string[];
  placeholder: string;
  help: string;
  /** The test value: the form's starting value. */
  value: string;
}

/** `Your name` → `your_name`: a field's key when only its label is set. */
export function nameFromLabel(label: string): string {
  return label
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, "_")
    .replace(/^_+|_+$/g, "");
}

export function humanize(name: string): string {
  const spaced = name.replace(/[_-]+/g, " ").replace(/([a-z])([A-Z])/g, "$1 $2").trim();
  return spaced.charAt(0).toUpperCase() + spaced.slice(1);
}

const asObj = (f: JsonValue): Record<string, JsonValue> => (f && typeof f === "object" && !Array.isArray(f) ? f : {});
const str = (v: JsonValue | undefined) => (v == null ? "" : String(v)).trim();
const truthyText = (s: string) => /^(true|yes|on|1)$/i.test(s.trim());

export function optionList(v: JsonValue | undefined): string[] {
  const list = Array.isArray(v) ? v.map((o) => String(o ?? "")) : typeof v === "string" ? v.split("\n") : [];
  return list.map((o) => o.trim()).filter(Boolean);
}

/** A Form trigger's fields, skipping blank and repeated keys. */
export function formFields(raw: JsonValue | undefined): FormField[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: FormField[] = [];
  for (const item of raw) {
    const o = asObj(item);
    const label = str(o.label);
    const name = str(o.name) || nameFromLabel(label);
    if (!name || seen.has(name)) continue;
    seen.add(name);
    const t = str(o.type);
    const type: FieldType = (FIELD_TYPES as readonly string[]).includes(t) ? (t as FieldType) : t === "boolean" ? "checkbox" : "text";
    out.push({
      name,
      label: label || humanize(name),
      type,
      required: o.required === true || (typeof o.required === "string" && truthyText(o.required)),
      options: optionList(o.options),
      placeholder: str(o.placeholder),
      help: str(o.help),
      value: o.value == null ? "" : String(o.value),
    });
  }
  return out;
}

/** A Manual trigger's fields (name, type, test value) in the same shape. */
export function manualFields(raw: JsonValue | undefined): FormField[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .map((item) => {
      const o = asObj(item);
      const name = str(o.name);
      const t = String(o.type);
      const type: FieldType = t === "number" ? "number" : t === "boolean" ? "checkbox" : t === "file" ? "file" : "text";
      return {
        name,
        label: humanize(name),
        type,
        required: type === "number",
        options: [],
        placeholder: type === "file" ? "/path/to/file" : type === "number" ? "0" : "",
        help: "",
        value: o.value == null ? "" : String(o.value),
      };
    })
    .filter((f) => f.name);
}

/** The value a field starts with: checkboxes as booleans. */
export function initialValue(f: FormField, v: string | boolean): string | boolean {
  if (f.type === "checkbox") return typeof v === "boolean" ? v : truthyText(v);
  return String(v);
}

function isEmail(s: string): boolean {
  const at = s.indexOf("@");
  if (at < 1 || /\s/.test(s)) return false;
  const domain = s.slice(at + 1);
  return domain.includes(".") && !domain.startsWith(".") && !domain.endsWith(".");
}
const isDate = (s: string) => /^\d{4}-\d{2}-\d{2}$/.test(s) && !Number.isNaN(Date.parse(`${s}T00:00:00Z`)) && new Date(`${s}T00:00:00Z`).toISOString().startsWith(s);

/** What's wrong with an answer, in the words the shared page uses; null if fine. */
export function fieldError(f: FormField, v: string | boolean): string | null {
  if (f.type === "checkbox") return f.required && v !== true ? "Tick this to continue" : null;
  const s = String(v).trim();
  if (!s) return f.required ? "Required" : null;
  if (f.type === "number" && !Number.isFinite(Number(s))) return "Enter a number";
  if (f.type === "email" && !isEmail(s)) return "Enter an email address";
  if (f.type === "date" && !isDate(s)) return "Enter a date as YYYY-MM-DD";
  if (f.type === "select" && !f.options.includes(s)) return "Choose one of the options";
  return null;
}

/** An answer, typed as a run's input carries it. */
export function typedValue(f: FormField, v: string | boolean): JsonValue {
  if (f.type === "checkbox") return v === true;
  const s = String(v);
  if (f.type === "number") return s.trim() ? Number(s) : null;
  if ((f.type === "date" || f.type === "select") && !s.trim()) return null;
  return s;
}
