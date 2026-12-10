// A form's fields, read from a Form or Manual trigger's config and checked
// the way the Rust side (`flow-nodes/src/nodes/form.rs`) checks a
// submission, so Preview and the shared page agree on what's valid.
import type { JsonValue } from "./types";

export const FIELD_TYPES = ["text", "long_text", "number", "email", "phone", "select", "checkbox", "date", "multiple", "rating", "url", "hidden"] as const;
export type FieldType = (typeof FIELD_TYPES)[number] | "file";

export const FIELD_TYPE_LABELS: Record<FieldType, string> = {
  text: "Short text",
  long_text: "Long text",
  number: "Number",
  email: "Email",
  phone: "Phone",
  select: "Choice",
  checkbox: "Checkbox",
  date: "Date",
  multiple: "Multiple choice",
  rating: "Rating",
  url: "Web address",
  hidden: "Hidden",
  file: "File path",
};

/** Keys the served page uses for itself; a field can't start with this. */
export const RESERVED_PREFIX = "_mc_";
/** The highest rating (the lowest is 1). */
export const RATING_MAX = 5;

/** A field's value as the form holds it: text, a switch, or (multiple
 * choice) the options picked. */
export type FieldValue = string | boolean | string[];

/** One field, as the Preview form and the editor see it. */
export interface FormField {
  /** The answer's key in the run's input. */
  name: string;
  label: string;
  type: FieldType;
  required: boolean;
  nonnegativeInteger?: boolean;
  options: string[];
  /** What a page shows for each option (`optionLabels`), when that isn't
   * the option itself: a mini app's events, whose options are their ids. */
  optionLabels?: string[];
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
    if (!name || name.startsWith(RESERVED_PREFIX) || seen.has(name)) continue;
    seen.add(name);
    const t = str(o.type);
    const type: FieldType = (FIELD_TYPES as readonly string[]).includes(t) ? (t as FieldType) : t === "boolean" ? "checkbox" : "text";
    out.push({
      name,
      label: label || humanize(name),
      type,
      // No one can fill in a hidden field, so it can't be required.
      required: type !== "hidden" && (o.required === true || (typeof o.required === "string" && truthyText(o.required))),
      nonnegativeInteger: o.nonnegativeInteger === true,
      options: optionList(o.options),
      ...(Array.isArray(o.optionLabels) && o.optionLabels.length === optionList(o.options).length
        ? { optionLabels: o.optionLabels.map((l) => String(l ?? "")) }
        : {}),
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

/** The value a field starts with: checkboxes as booleans, multiple
 * choices as a list (a test value names one choice per line). */
export function initialValue(f: FormField, v: FieldValue): FieldValue {
  if (f.type === "checkbox") return typeof v === "boolean" ? v : truthyText(String(v));
  if (f.type === "multiple") return Array.isArray(v) ? v : String(v).split("\n");
  return Array.isArray(v) ? v.join("\n") : String(v);
}

function isEmail(s: string): boolean {
  const at = s.indexOf("@");
  if (at < 1 || /\s/.test(s)) return false;
  const domain = s.slice(at + 1);
  return domain.includes(".") && !domain.startsWith(".") && !domain.endsWith(".");
}
const isNumber = (s: string) => /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(s) && Number.isFinite(Number(s));
function isUrl(s: string): boolean {
  const rest = s.startsWith("https://") ? s.slice(8) : s.startsWith("http://") ? s.slice(7) : null;
  if (rest == null || /\s/.test(s)) return false;
  return rest.split(/[/?#]/)[0] !== "";
}
/** Digits with the spaces, dots, dashes and brackets people type, an
 * optional leading `+`, and 7 to 15 digits. */
function isPhone(s: string): boolean {
  const rest = s.startsWith("+") ? s.slice(1) : s;
  const digits = rest.replace(/\D/g, "").length;
  return /^[0-9 .()-]*$/.test(rest) && digits >= 7 && digits <= 15;
}
const URL_ERROR = "Enter a web address starting with http:// or https://";
const RATING_ERROR = `Choose a rating from 1 to ${RATING_MAX}`;

/** A multiple choice's picks, trimmed, blanks and repeats dropped. */
function picks(v: FieldValue): string[] {
  const list = Array.isArray(v) ? v : typeof v === "string" ? v.split("\n") : [];
  return [...new Set(list.map((p) => p.trim()).filter(Boolean))];
}

const isDate = (s: string) => /^\d{4}-\d{2}-\d{2}$/.test(s) && !Number.isNaN(Date.parse(`${s}T00:00:00Z`)) && new Date(`${s}T00:00:00Z`).toISOString().startsWith(s);

/** What's wrong with an answer, in the words the shared page uses; null if fine. */
export function fieldError(f: FormField, v: FieldValue): string | null {
  if (f.type === "checkbox") return f.required && v !== true ? "Tick this to continue" : null;
  if (f.type === "multiple") {
    const chosen = picks(v);
    if (chosen.some((p) => !f.options.includes(p))) return "Choose from the options";
    return f.required && !chosen.length ? "Choose at least one" : null;
  }
  const s = (Array.isArray(v) ? v.join("\n") : String(v)).trim();
  if (!s) return f.required ? "Required" : null;
  if (f.type === "number") {
    if (f.nonnegativeInteger && (!isNumber(s) || !Number.isSafeInteger(Number(s)) || Number(s) < 0 || Number(s) >= Number.MAX_SAFE_INTEGER)) {
      return "Enter a whole number of zero or more";
    }
    if (!isNumber(s)) return "Enter a number";
  }
  if (f.type === "rating" && !(/^[+-]?\d+$/.test(s) && Number(s) >= 1 && Number(s) <= RATING_MAX)) return RATING_ERROR;
  if (f.type === "url" && !isUrl(s)) return URL_ERROR;
  if (f.type === "email" && !isEmail(s)) return "Enter an email address";
  if (f.type === "phone" && !isPhone(s)) return "Enter a phone number";
  if (f.type === "date" && !isDate(s)) return "Enter a date as YYYY-MM-DD";
  if (f.type === "select" && !f.options.includes(s)) return "Choose one of the options";
  return null;
}

/** An answer, typed as a run's input carries it. */
export function typedValue(f: FormField, v: FieldValue): JsonValue {
  if (f.type === "checkbox") return v === true;
  if (f.type === "multiple") return picks(v);
  const s = (Array.isArray(v) ? v.join("\n") : String(v)).trim();
  if (f.type === "number" || f.type === "rating") return s ? Number(s) : null;
  if ((f.type === "date" || f.type === "select") && !s) return null;
  return s;
}

/** An answer checked and typed, as a submission is: `{ ok }` with the
 * typed value or `{ error }` with what's wrong. */
export function checkAnswer(f: FormField, v: FieldValue): { ok: JsonValue } | { error: string } {
  const error = fieldError(f, v);
  return error ? { error } : { ok: typedValue(f, v) };
}
