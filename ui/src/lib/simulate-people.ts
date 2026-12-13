// People and customer IDs for the browser simulator, as flow-store's
// people.rs keeps them (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1).
import type { CustomerIdFormat, ForgetCounts, JsonValue, MatchBy, PeopleSettings, Person } from "./types";

export const PEOPLE_KEY = "minicoder.dev.people";
export const DEFAULT_PEOPLE: PeopleSettings = { matchBy: "email", customerId: false };

interface StoredPerson {
  id: string;
  customerId: string;
  name: string;
  email: string | null;
  phone: string | null;
  createdAt: number;
  updatedAt: number;
}

interface Db {
  people: StoredPerson[];
  /** Every customer ID given out: never reused. */
  numbers: string[];
  prefix: string;
  width: number;
  next: number;
}

function load(): Db {
  try {
    const db = JSON.parse(localStorage.getItem(PEOPLE_KEY) ?? "null");
    if (db && Array.isArray(db.people)) return db;
  } catch {
    // A broken entry starts over.
  }
  return { people: [], numbers: [], prefix: "C-", width: 4, next: 1 };
}
const store = (db: Db) => localStorage.setItem(PEOPLE_KEY, JSON.stringify(db));

export const normalEmail = (v: string) => v.trim().toLowerCase() || null;
export function normalPhone(v: string): string | null {
  const digits = v.replace(/\D/g, "");
  if (!digits) return null;
  return v.trim().startsWith("+") ? `+${digits}` : digits;
}
export const normalName = (v: string) => v.trim().split(/\s+/).filter(Boolean).join(" ");

type Field = { name?: string; label?: string; type?: string };
const keyOf = (f: Field) => (f.name?.trim() || (f.label ?? "").trim().toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_|_$/g, ""));

/** The keys of the fields holding the name, email and phone. */
export function contactFields(fields: JsonValue, settings: PeopleSettings): [string | null, string | null, string | null] {
  const list = (Array.isArray(fields) ? fields : []) as Field[];
  const ofType = (t: string) => { const f = list.find((f) => f.type === t); return f ? keyOf(f) : null; };
  const texts = list.filter((f) => (f.type ?? "text") === "text");
  const named = texts.find((f) => [keyOf(f), f.label ?? ""].some((s) => s.toLowerCase().includes("name"))) ?? texts[0];
  return [settings.nameField ?? (named ? keyOf(named) : null), settings.emailField ?? ofType("email"), settings.phoneField ?? ofType("phone")];
}

function nextId(db: Db): string {
  for (;;) {
    const id = `${db.prefix}${String(db.next++).padStart(db.width, "0")}`;
    if (!db.numbers.includes(id)) {
      db.numbers.push(id);
      return id;
    }
  }
}

/** Finds or makes a record's person, as `link` in people.rs. */
export function link(fields: JsonValue, settings: PeopleSettings | undefined, values: Record<string, JsonValue>, at: number): { id: string; customerId: string } | null {
  const people = settings ?? DEFAULT_PEOPLE;
  const [n, e, p] = contactFields(fields, people);
  const text = (k: string | null) => (k == null ? "" : String(values[k] ?? ""));
  const name = normalName(text(n));
  const email = normalEmail(text(e));
  const phone = normalPhone(text(p));
  const db = load();
  const by: Record<MatchBy, () => StoredPerson | undefined | null> = {
    email: () => (email ? db.people.find((x) => x.email === email) : phone ? db.people.find((x) => x.phone === phone) : null),
    name_and_email: () => (email && name ? db.people.find((x) => x.email === email && x.name.toLowerCase() === name.toLowerCase()) : null),
    phone: () => (phone ? db.people.find((x) => x.phone === phone) : null),
    dont_match: () => (name || email || phone ? undefined : null),
  };
  const found = by[people.matchBy]();
  if (found === null) return null;
  if (found) {
    found.name ||= name;
    found.email ??= email;
    found.phone ??= phone;
    found.updatedAt = at;
    store(db);
    return { id: found.id, customerId: found.customerId };
  }
  const person: StoredPerson = { id: crypto.randomUUID(), customerId: nextId(db), name, email, phone, createdAt: at, updatedAt: at };
  db.people.push(person);
  store(db);
  return { id: person.id, customerId: person.customerId };
}

export function list(search: string | null | undefined, records: (id: string) => number): Person[] {
  const q = search?.trim().toLowerCase();
  return load()
    .people.filter((p) => !q || [p.customerId, p.name, p.email ?? "", p.phone ?? ""].some((s) => s.toLowerCase().includes(q)))
    .sort((a, b) => b.createdAt - a.createdAt)
    .map((p) => ({ ...p, records: records(p.id) }));
}

export function find(id: string): StoredPerson {
  const p = load().people.find((x) => x.id === id || x.customerId === id);
  if (!p) throw `Nobody has the id \`${id}\``;
  return p;
}

export function remove(id: string) {
  const db = load();
  db.people = db.people.filter((p) => p.id !== id);
  store(db);
}

export function format(): CustomerIdFormat {
  const db = load();
  return { prefix: db.prefix, width: db.width, locked: db.numbers.length > 0, next: `${db.prefix}${String(db.next).padStart(db.width, "0")}` };
}

export function saveFormat(prefix: string, width: number): CustomerIdFormat {
  const db = load();
  if (db.numbers.length) throw "Customer IDs have already been given out, so their format can't change";
  if (/\s/.test(prefix) || prefix.trim().length > 12) throw "Use a short prefix with no spaces, such as C-";
  if (width < 1 || width > 9) throw "Customer IDs have 1 to 9 digits";
  store({ ...db, prefix: prefix.trim(), width });
  return format();
}

export const NO_COUNTS: ForgetCounts = { records: 0, lists: 0, runs: 0, tests: 0, emails: 0 };
