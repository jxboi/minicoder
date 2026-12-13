import { slugify } from "./mini-app-slug";
export { slugify } from "./mini-app-slug";
// The browser simulator's mini apps (docs/MINI-APPS-PLAN.md, Phase 1):
// the same commands as `flow-app`'s `MiniApps`, kept in localStorage under
// `minicoder.dev.miniApps`. Submissions are checked with the shared field
// rules (`form-fields.ts`), which agree with the Rust check. An app linked
// to events takes seats through `simulate-events.ts`.
import { checkAnswer, formFields, initialValue, type FieldValue } from "./form-fields";
import { validateMiniAppFields } from "./builder";
import { recordColumns, recordsCsv } from "./csv";
import { summarize } from "./overview";
import { eventField, fillThanks, fullMessage, matchEvent, seatsFor } from "./events";
import * as events from "./simulate-events";
import * as people from "./simulate-people";
import type {
  AppShare,
  JsonValue,
  MiniApp,
  MiniAppDeleteResult,
  MiniAppDeleteState,
  MiniAppDraft,
  MiniAppRecord,
  MiniAppSettings,
  MiniAppSummary,
  RecordPage,
  RecordQuery,
  RecordSource,
  Submitted,
  MiniAppOverview,
  SummaryQuery,
  ImportRow,
  RecordImport,
  EventAppCount,
  Event,
  RecordStatus,
  FullReason,
  RoutineSettings,
  ListMember,
  ForgetCounts,
  Person,
  PersonDetail,
} from "./types";

export const MINI_APPS_KEY = "minicoder.dev.miniApps";

interface StoredApp {
  id: string;
  name: string;
  slug: string;
  revision: number;
  revisions: { revision: number; fields: JsonValue; settings: MiniAppSettings }[];
  nextNumber: number;
  numbers: string[];
  createdAt: number;
  updatedAt: number;
  /** The **Published** switch (Phase 5). */
  published?: boolean;
}

interface Db {
  apps: StoredApp[];
  records: MiniAppRecord[];
}

export const DEFAULT_SETTINGS: MiniAppSettings = {
  description: "",
  submitLabel: "Submit",
  thanks: "Thanks, your answers were sent. Your confirmation number is {{confirmation}}.",
  respond: "right away",
  accessCode: "",
  maxPerMinute: 0,
  confirmation: { prefix: "", style: "random" },
  event: { mode: "none", eventId: null, eventIds: [], whenFull: "tell", carryOver: true },
  countBy: null,
  people: people.DEFAULT_PEOPLE,
  gate: { listId: null, message: "" },
};

function load(): Db {
  try {
    const db = JSON.parse(localStorage.getItem(MINI_APPS_KEY) ?? "null");
    if (db && Array.isArray(db.apps) && Array.isArray(db.records)) return db;
  } catch {
    // A broken entry starts over.
  }
  return { apps: [], records: [] };
}
const store = (db: Db) => localStorage.setItem(MINI_APPS_KEY, JSON.stringify(db));
const newId = () => crypto.randomUUID();

export function defaultPrefix(name: string): string {
  const p = (name.trim().split(/\s+/)[0] ?? "").replace(/[^A-Za-z0-9]/g, "").slice(0, 6).toUpperCase();
  return p || "APP";
}

const RANDOM = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const randomCode = () => Array.from(crypto.getRandomValues(new Uint8Array(5)), (b) => RANDOM[b % RANDOM.length]).join("");

function current(a: StoredApp) {
  return a.revisions.find((r) => r.revision === a.revision)!;
}

function view(db: Db, a: StoredApp): MiniApp {
  const rev = current(a);
  return {
    id: a.id,
    name: a.name,
    slug: a.slug,
    revision: a.revision,
    fields: rev.fields,
    settings: rev.settings,
    records: db.records.filter((r) => r.appId === a.id).length,
    createdAt: a.createdAt,
    updatedAt: a.updatedAt,
    published: !!a.published,
  };
}

function find(db: Db, id: string): StoredApp {
  const a = db.apps.find((x) => x.id === id);
  if (!a) throw `mini app \`${id}\` not found`;
  return a;
}

function slugTaken(db: Db, slug: string, except: string | null) {
  const other = db.apps.find((a) => a.slug === slug && a.id !== except);
  if (other) throw `The URL slug \`${slug}\` is taken by “${other.name}”`;
}

export async function list(): Promise<MiniAppSummary[]> {
  const db = load();
  return db.apps
    .slice()
    .sort((a, b) => b.updatedAt - a.updatedAt)
    .map((a) => ({ id: a.id, name: a.name, slug: a.slug, revision: a.revision, records: view(db, a).records, updatedAt: a.updatedAt, published: !!a.published }));
}

export async function get(id: string): Promise<MiniApp> {
  const db = load();
  return view(db, find(db, id));
}

export async function save(draft: MiniAppDraft): Promise<MiniApp> {
  const db = load();
  const name = draft.name.trim();
  if (!name) throw "Give the mini app a name";
  const fieldProblem = validateMiniAppFields(draft.fields);
  if (fieldProblem) throw fieldProblem;
  if (draft.settings.event?.mode === "one" && !draft.settings.event.eventId?.trim()) {
    throw "Pick an event in Settings, or set Event to None";
  }
  const fields = Array.isArray(draft.fields) ? draft.fields : [];
  const now = Date.now();
  if (!draft.id) {
    let slug = slugify(draft.slug);
    if (slug) slugTaken(db, slug, null);
    else {
      const base = slugify(name) || "app";
      slug = base;
      for (let n = 2; db.apps.some((a) => a.slug === slug); n++) slug = `${base}-${n}`;
    }
    const app: StoredApp = {
      id: newId(),
      name,
      slug,
      revision: 1,
      revisions: [{ revision: 1, fields, settings: draft.settings }],
      nextNumber: 1,
      numbers: [],
      createdAt: now,
      updatedAt: now,
    };
    db.apps.push(app);
    store(db);
    return view(db, app);
  }
  const app = find(db, draft.id);
  const slug = slugify(draft.slug);
  if (!slug) throw "Give the mini app a URL slug";
  slugTaken(db, slug, app.id);
  const rev = current(app);
  if (JSON.stringify(rev.fields) !== JSON.stringify(fields) || JSON.stringify(rev.settings) !== JSON.stringify(draft.settings)) {
    app.revision += 1;
    app.revisions.push({ revision: app.revision, fields, settings: draft.settings });
  }
  Object.assign(app, { name, slug, updatedAt: now });
  store(db);
  return view(db, app);
}

/** The **Published** switch. The browser preview has no runner, so the
 * page isn't served here; the Share panel says so. */
export async function setPublished(id: string, published: boolean): Promise<MiniApp> {
  const db = load();
  const app = find(db, id);
  app.published = published;
  store(db);
  return view(db, app);
}

/** Where the page would be, as the runner works it out (`share_of`). */
export function share(app: MiniApp, settings: Partial<RoutineSettings>): AppShare {
  const port = settings.webhookPort ?? 8788;
  const path = `/apps/${app.slug}`;
  const base = (settings.publicUrl ?? "").trim().replace(/\/+$/, "");
  const respondNote =
    app.settings.respond === "with the result"
      ? "No published routine listens to this mini app, so the page shows the thank-you message."
      : null;
  return {
    published: app.published,
    publishedWebhooks: settings.publishedWebhooks ?? true,
    runnerOnline: false,
    registrationNote: null,
    localUrl: `http://127.0.0.1:${port}${path}`,
    localNetwork: !!settings.localNetwork,
    // The browser can't see the computer's network address.
    networkUrl: null,
    networkAddress: null,
    publicUrl: base ? `${base}${path}` : null,
    routines: [],
    respondNote,
  };
}

function deletionState(db: Db, id: string): MiniAppDeleteState {
  return { issued: find(db, id).numbers.length, records: db.records.filter((r) => r.appId === id).length };
}

export function deleteState(id: string): MiniAppDeleteState {
  return deletionState(load(), id);
}

export async function remove(id: string, confirmed: MiniAppDeleteState): Promise<MiniAppDeleteResult> {
  const db = load();
  const current = deletionState(db, id);
  if (current.records !== confirmed.records || current.issued !== confirmed.issued) return { status: "changed", current };
  for (const r of db.records) if (r.appId === id && r.eventId && r.seats > 0) events.takeSeats(r.eventId, -r.seats);
  store({ apps: db.apps.filter((a) => a.id !== id), records: db.records.filter((r) => r.appId !== id) });
  return { status: "deleted", records: current.records };
}

export async function submit(id: string, values: Record<string, JsonValue>, source: RecordSource = "practice", at = Date.now()): Promise<Submitted> {
  const db = load();
  const app = find(db, id);
  const rev = current(app);
  const fields = formFields(rev.fields);
  const typed: Record<string, JsonValue> = {};
  const wrong: string[] = [];
  for (const f of fields) {
    const raw = values[f.name];
    const given: FieldValue = raw == null ? (f.type === "checkbox" ? false : "") : Array.isArray(raw) ? raw.map(String) : typeof raw === "boolean" ? raw : String(raw);
    const got = checkAnswer(f, initialValue(f, given));
    if ("error" in got) wrong.push(`${f.label}: ${got.error}`);
    else typed[f.name] = got.ok;
  }
  if (wrong.length) throw wrong.join("; ");
  // Who can submit (Phase 3), as `add_record` checks it.
  const gate = rev.settings.gate;
  if (gate?.listId) {
    const [, emailKey, phoneKey] = people.contactFields(rev.fields, rev.settings.people ?? people.DEFAULT_PEOPLE);
    const email = emailKey ? people.normalEmail(String(typed[emailKey] ?? "")) : null;
    const phone = phoneKey ? people.normalPhone(String(typed[phoneKey] ?? "")) : null;
    const lists = await import("./simulate-lists");
    const list = (await lists.all()).find((l) => l.id === gate.listId);
    const on = (await lists.members(gate.listId, false)).some((m) => (email && m.person.email === email) || (phone && m.person.phone === phone));
    if (!on) throw gate.message.trim() || `Sorry, this form is only for people on the ${list?.name ?? ""} list`;
  }

  // Seats, as `add_record` takes them in its transaction.
  let event: Event | null = null;
  const link = rev.settings.event ?? DEFAULT_SETTINGS.event;
  if (link.mode === "one") {
    const eventId = link.eventId?.trim();
    if (!eventId) throw "No event is selected for this form; pick one in its Settings";
    try {
      event = events.get(eventId);
    } catch {
      throw "This form's event was deleted; pick another in its Settings";
    }
  } else if (link.mode === "guest_picks") {
    const field = eventField(rev.fields);
    if (!field) throw "This form lets guests pick an event but has no event field; add one in its Settings";
    const answer = String(typed[field.name] ?? "").trim();
    if (answer) {
      const allowed = (await events.list()).filter((e) => link.eventIds.includes(e.id));
      try {
        event = matchEvent(answer, allowed);
      } catch (e) {
        throw `${field.label}: ${e}`;
      }
      typed[field.name] = event.name;
    }
  }
  let status: RecordStatus | null = null;
  let reason: FullReason | null = null;
  let seats = 0;
  if (event) {
    const want = seatsFor(event.seatsBy, typed);
    if (!event.open) [status, reason] = ["full", "closed"];
    else if (event.quota != null && event.seatsTaken + want > event.quota) [status, reason] = ["full", "no_seats"];
    else [status, seats] = ["confirmed", want];
    const waits = !!event.overflowList && reason === "no_seats";
    if (status === "full" && !waits && link.whenFull === "refuse" && (source === "page" || source === "practice")) throw fullMessage(event.name, reason);
  }

  const { prefix, style } = rev.settings.confirmation;
  const p = prefix.trim() || defaultPrefix(app.name);
  let confirmation = "";
  do {
    confirmation = style === "in_order" ? `${p}-${String(app.nextNumber++).padStart(4, "0")}` : `${p}-${randomCode()}`;
  } while (app.numbers.includes(confirmation));
  app.numbers.push(confirmation);
  // Its person, as `add_record` links them; practice runs are the organiser's.
  const person = source === "practice" ? null : people.link(rev.fields, rev.settings.people, typed, at);
  if (person && rev.settings.people?.customerId) typed.customer_id = person.customerId;
  // Past the quota with a waitlist, it waits in line (Phase 4).
  const overflow = event && status === "full" && reason === "no_seats" && event.overflowList && person ? event.overflowList : null;
  if (overflow) status = "waitlisted";
  const record: MiniAppRecord = {
    id: newId(),
    appId: id,
    revision: app.revision,
    values: typed,
    source,
    sourceRun: null,
    confirmation,
    eventId: event?.id ?? null,
    status,
    reason,
    seats,
    createdAt: at,
    personId: person?.id ?? null,
  };
  db.records.push(record);
  store(db);
  if (event && seats) events.takeSeats(event.id, seats);
  if (overflow && person) (await import("./simulate-lists")).joinOverflow(overflow, person.id, record.id);
  const after = event ? events.get(event.id) : null;
  const message = status === "waitlisted" && after
    ? `${after.name} is full, so you're on the waitlist.`
    : status === "full" && after ? fullMessage(after.name, reason) : fillThanks(rev.settings.thanks, record, after);
  return { record, event: after, message };
}

/** The name of a mini app whose current revision links `eventId`. */
export function linkedApp(eventId: string): string | null {
  const db = load();
  for (const a of db.apps) {
    const link = current(a).settings.event;
    if (link && (link.eventId === eventId || link.eventIds.includes(eventId))) return a.name;
  }
  return null;
}

function matching(db: Db, id: string, q: RecordQuery): MiniAppRecord[] {
  const search = q.search?.trim().toLowerCase();
  const texts = (v: JsonValue): string[] =>
    typeof v === "string" ? [v] : Array.isArray(v) ? v.flatMap(texts) : v && typeof v === "object" ? Object.values(v).flatMap(texts) : [];
  return db.records
    .filter(
      (r) =>
        r.appId === id &&
        (q.source == null || (q.source === "exclude_practice" ? r.source !== "practice" : r.source === q.source)) &&
        (q.from == null || r.createdAt >= q.from) &&
        (q.to == null || r.createdAt < q.to) &&
        (q.eventId == null || r.eventId === q.eventId) &&
        (!search || r.confirmation.toLowerCase().includes(search) || texts(r.values).some((t) => t.toLowerCase().includes(search))),
    )
    .reverse()
    .sort((a, b) => b.createdAt - a.createdAt);
}

function recordedFieldHistory(db: Db, app: StoredApp): JsonValue[] {
  const recorded = new Set(db.records.filter((record) => record.appId === app.id).map((record) => record.revision));
  return app.revisions.filter((rev) => rev.revision < app.revision && recorded.has(rev.revision))
    .sort((a, b) => b.revision - a.revision).map((rev) => rev.fields);
}

export async function records(id: string, q: RecordQuery): Promise<RecordPage> {
  const db = load();
  const app = find(db, id);
  const all = matching(db, id, q);
  const columns = recordColumns(current(app).fields, recordedFieldHistory(db, app));
  const limit = Math.min(Math.max(q.limit ?? 50, 1), 500);
  const start = q.after ? all.findIndex((r) => r.id === q.after) + 1 : 0;
  const page = all.slice(start, start + limit);
  return { records: page, columns, next: start + limit < all.length ? page[page.length - 1].id : null, total: all.length };
}

export async function csv(id: string, q: RecordQuery): Promise<string> {
  const db = load();
  const app = find(db, id);
  return recordsCsv(current(app).fields, matching(db, id, q), recordedFieldHistory(db, app));
}

export async function removeRecord(id: string): Promise<void> {
  const db = load();
  const r = db.records.find((x) => x.id === id);
  if (!r) throw `record \`${id}\` not found`;
  if (r.status === "waitlisted") (await import("./simulate-lists")).settle(id, "left", "sign-up deleted");
  if (r.eventId && r.seats > 0) events.takeSeats(r.eventId, -r.seats);
  store({ ...db, records: db.records.filter((r) => r.id !== id) });
  if (r.eventId && r.seats > 0) await promote(r.eventId);
}

/** Overview, counted the way `MiniApps::summary` counts it. */
export async function summary(id: string, q: SummaryQuery): Promise<MiniAppOverview> {
  const db = load();
  return summarize(view(db, find(db, id)), db.records, await events.list(), q);
}

/** Adds records that arrived earlier, with source `import`, oldest first. */
export async function importRecords(id: string, rows: ImportRow[]): Promise<RecordImport> {
  const out: RecordImport = { added: [], problems: [] };
  const sorted = rows.map((r, i) => ({ ...r, i })).sort((a, b) => (a.receivedAt ?? Infinity) - (b.receivedAt ?? Infinity));
  for (const r of sorted) {
    if (r.receivedAt != null && r.receivedAt > Date.now()) {
      out.problems.push(`Row ${r.i + 1}: A record can't arrive in the future`);
      continue;
    }
    try {
      out.added.push((await submit(id, r.values, "import", r.receivedAt ?? Date.now())).record);
    } catch (e) {
      out.problems.push(`Row ${r.i + 1}: ${e}`);
    }
  }
  return out;
}

/** An event's records per mini app, most first. */
export async function eventApps(eventId: string): Promise<EventAppCount[]> {
  const db = load();
  const out: EventAppCount[] = [];
  for (const a of db.apps) {
    const rs = db.records.filter((r) => r.appId === a.id && r.eventId === eventId);
    if (!rs.length) continue;
    out.push({
      appId: a.id,
      appName: a.name,
      records: rs.length,
      waitlisted: rs.filter((r) => r.status === "waitlisted").length,
      confirmed: rs.filter((r) => r.status === "confirmed").length,
      noSeats: rs.filter((r) => r.reason === "no_seats").length,
      closed: rs.filter((r) => r.reason === "closed").length,
      seats: rs.reduce((n, r) => n + r.seats, 0),
    });
  }
  return out.sort((a, b) => b.records - a.records);
}

/** People across forms (Phase 1), with their record counts. */
export async function listPeople(search?: string | null): Promise<Person[]> {
  const db = load();
  return people.list(search, (id) => db.records.filter((r) => r.personId === id).length);
}

export async function getPerson(id: string): Promise<PersonDetail> {
  const db = load();
  const p = people.find(id);
  const records = db.records
    .filter((r) => r.personId === p.id)
    .sort((a, b) => b.createdAt - a.createdAt)
    .map((record) => ({ record, appName: db.apps.find((a) => a.id === record.appId)?.name ?? "" }));
  return { person: { ...p, records: records.length }, records };
}

/** The simulator keeps no runs, tests or mail: only records are wiped. */
export async function forgetPreview(id: string): Promise<ForgetCounts> {
  const p = people.find(id);
  return { ...people.NO_COUNTS, records: load().records.filter((r) => r.personId === p.id).length };
}

const KEPT = ["number", "select", "multiple", "checkbox", "rating", "event"];

export async function forgetPerson(id: string): Promise<ForgetCounts> {
  const counts = await forgetPreview(id);
  const p = people.find(id);
  const db = load();
  for (const r of db.records) {
    if (r.personId !== p.id) continue;
    const app = db.apps.find((a) => a.id === r.appId);
    const fields = formFields(app?.revisions.find((v) => v.revision === r.revision)?.fields ?? []);
    const values = r.values as Record<string, JsonValue>;
    r.values = Object.fromEntries(fields.filter((f) => KEPT.includes(f.type) && f.name in values).map((f) => [f.name, values[f.name]]));
    r.confirmation = "forgotten";
    r.personId = null;
  }
  store(db);
  people.remove(p.id);
  return counts;
}

/** An event's waitlist, in order (Phase 4). */
export async function eventWaitlist(id: string): Promise<ListMember[]> {
  const event = events.get(id);
  if (!event.overflowList) return [];
  const db = load();
  const waiting = (await import("./simulate-lists")).waiting(event.overflowList);
  const out: ListMember[] = [];
  for (const w of waiting) {
    const r = db.records.find((x) => x.id === w.recordId && x.eventId === id && x.status === "waitlisted");
    if (!r) continue;
    const p = people.find(w.personId);
    out.push({ listId: event.overflowList, person: { ...p, records: 0 }, recordId: r.id, state: "active", position: w.position, source: "overflow", addedAt: r.createdAt, expiresAt: null });
  }
  return out;
}

/** Confirms a waiting record if its seats fit. */
async function confirmWaiting(eventId: string, recordId: string): Promise<boolean> {
  const db = load();
  const r = db.records.find((x) => x.id === recordId);
  const event = events.get(eventId);
  if (!r) return false;
  const want = seatsFor(event.seatsBy, r.values as Record<string, JsonValue>);
  if (event.quota != null && event.seatsTaken + want > event.quota) return false;
  Object.assign(r, { status: "confirmed", reason: null, seats: want });
  store(db);
  events.takeSeats(eventId, want);
  (await import("./simulate-lists")).settle(recordId, "promoted", `a seat freed on ${event.name}`);
  return true;
}

/** Freed seats go to the waitlist, first who fits (no strict order or carry-over here). */
async function promote(eventId: string) {
  for (;;) {
    const line = await eventWaitlist(eventId);
    let moved = false;
    for (const m of line) if (m.recordId && (await confirmWaiting(eventId, m.recordId))) { moved = true; break; }
    if (!moved) return;
  }
}

export async function promoteFromWaitlist(id: string, personId: string): Promise<Event> {
  const m = (await eventWaitlist(id)).find((x) => x.person.id === personId);
  if (!m?.recordId) throw "They're not waiting for this event";
  if (!(await confirmWaiting(id, m.recordId))) throw "Not enough seats left for them";
  return events.get(id);
}
