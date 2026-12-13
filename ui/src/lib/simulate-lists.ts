// Lists for the browser simulator, as flow-store's lists.rs keeps them
// (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2). People come from
// simulate-people.ts; record counts aren't tracked here.
import * as people from "./simulate-people";
import type { ListChange, ListMember, MemberChange, MemberResult, MemberSource, MemberState, PeopleList, Who } from "./types";

export const LISTS_KEY = "minicoder.dev.lists";

interface StoredMember {
  personId: string;
  recordId: string | null;
  state: MemberState;
  position: number | null;
  source: MemberSource;
  addedAt: number;
}
interface StoredList {
  id: string;
  name: string;
  ordered: boolean;
  createdAt: number;
  updatedAt: number;
  members: StoredMember[];
  changes: { id: string; personId: string; change: ListChange; reason: string; at: number }[];
}

function load(): StoredList[] {
  try {
    const lists = JSON.parse(localStorage.getItem(LISTS_KEY) ?? "[]");
    if (Array.isArray(lists)) return lists;
  } catch {
    // A broken entry starts over.
  }
  return [];
}
const store = (lists: StoredList[]) => localStorage.setItem(LISTS_KEY, JSON.stringify(lists));

function find(lists: StoredList[], id: string): StoredList {
  const l = lists.find((x) => x.id === id || x.name.toLowerCase() === id.trim().toLowerCase());
  if (!l) throw `There's no list \`${id}\``;
  return l;
}

const view = (l: StoredList): PeopleList => ({
  id: l.id,
  name: l.name,
  ordered: l.ordered,
  membership: "manual",
  rule: null,
  members: l.members.filter((m) => m.state === "active").length,
  createdAt: l.createdAt,
  updatedAt: l.updatedAt,
});

function member(l: StoredList, m: StoredMember): ListMember {
  const p = people.find(m.personId);
  return { listId: l.id, person: { ...p, records: 0 }, recordId: m.recordId, state: m.state, position: m.position, source: m.source, addedAt: m.addedAt, expiresAt: null };
}

function closeUp(l: StoredList) {
  const active = l.members.filter((m) => m.state === "active");
  if (l.ordered) active.sort((a, b) => (a.position ?? 0) - (b.position ?? 0)).forEach((m, i) => (m.position = i + 1));
  for (const m of l.members) if (m.state !== "active" || !l.ordered) m.position = null;
}

function cleanName(name: string): string {
  const n = name.trim().split(/\s+/).filter(Boolean).join(" ");
  if (!n) throw "Give the list a name";
  return n;
}

export async function all(): Promise<PeopleList[]> {
  return load().sort((a, b) => a.name.localeCompare(b.name)).map(view);
}

export async function save(id: string | null, name: string, ordered: boolean): Promise<PeopleList> {
  const lists = load();
  const n = cleanName(name);
  const taken = lists.find((l) => l.name.toLowerCase() === n.toLowerCase() && l.id !== id);
  if (taken) throw `There's already a list named “${n}”`;
  const now = Date.now();
  let l: StoredList;
  if (id) {
    l = find(lists, id);
    const wasOrdered = l.ordered;
    Object.assign(l, { name: n, ordered, updatedAt: now });
    if (ordered && !wasOrdered) l.members.filter((m) => m.state === "active").sort((a, b) => a.addedAt - b.addedAt).forEach((m, i) => (m.position = i + 1));
    closeUp(l);
  } else {
    l = { id: crypto.randomUUID(), name: n, ordered, createdAt: now, updatedAt: now, members: [], changes: [] };
    lists.push(l);
  }
  store(lists);
  return view(l);
}

export async function remove(id: string): Promise<void> {
  const lists = load();
  const l = find(lists, id);
  store(lists.filter((x) => x.id !== l.id));
}

export async function members(id: string, everyone: boolean): Promise<ListMember[]> {
  const l = find(load(), id);
  return l.members
    .filter((m) => everyone || m.state === "active")
    .sort((a, b) => Number(a.state !== "active") - Number(b.state !== "active") || (a.position ?? 0) - (b.position ?? 0) || a.addedAt - b.addedAt)
    .map((m) => member(l, m));
}

function personOf(who: Who): string {
  if (who.by === "email") {
    const p = people.link([{ name: "email", type: "email" }], { matchBy: "email", customerId: false }, { email: who.value }, Date.now());
    if (!p) throw "No email to look the person up by";
    return p.id;
  }
  if (who.by === "record") throw "Adding by record needs the real backend";
  return people.find(who.value).id;
}

function change(l: StoredList, personId: string, c: ListChange, reason: string) {
  l.changes.push({ id: crypto.randomUUID(), personId, change: c, reason, at: Date.now() });
  l.updatedAt = Date.now();
}

export async function add(id: string, who: Who): Promise<MemberResult> {
  const lists = load();
  const l = find(lists, id);
  const personId = personOf(who);
  let m = l.members.find((x) => x.personId === personId);
  if (m?.state === "active") return { member: member(l, m), changed: false, changeId: null };
  const position = l.ordered ? l.members.filter((x) => x.state === "active").length + 1 : null;
  if (m) Object.assign(m, { state: "active", position, source: "hand", addedAt: Date.now() });
  else l.members.push((m = { personId, recordId: null, state: "active", position, source: "hand", addedAt: Date.now() }));
  change(l, personId, "joined", "added by hand");
  store(lists);
  return { member: member(l, m), changed: true, changeId: l.changes.at(-1)!.id };
}

export async function leave(id: string, personId: string): Promise<MemberResult | null> {
  const lists = load();
  const l = find(lists, id);
  const m = l.members.find((x) => x.personId === personId);
  if (!m) return null;
  if (m.state !== "active") return { member: member(l, m), changed: false, changeId: null };
  m.state = "left";
  closeUp(l);
  change(l, personId, "left", "removed by hand");
  store(lists);
  return { member: member(l, m), changed: true, changeId: l.changes.at(-1)!.id };
}

export async function move(id: string, personId: string, position: number): Promise<ListMember[]> {
  const lists = load();
  const l = find(lists, id);
  if (!l.ordered) throw `“${l.name}” isn't ordered`;
  const active = l.members.filter((m) => m.state === "active").sort((a, b) => (a.position ?? 0) - (b.position ?? 0));
  const from = active.findIndex((m) => m.personId === personId);
  if (from < 0) throw "They're not on this list";
  const [m] = active.splice(from, 1);
  active.splice(Math.max(0, Math.min(active.length, position - 1)), 0, m);
  active.forEach((x, i) => (x.position = i + 1));
  store(lists);
  return members(id, false);
}

export async function history(id: string, personId?: string | null): Promise<MemberChange[]> {
  const l = find(load(), id);
  return l.changes
    .filter((c) => !personId || c.personId === personId)
    .reverse()
    .map((c) => {
      let p: { name: string; customerId: string } = { name: "", customerId: "" };
      try {
        p = people.find(c.personId);
      } catch {
        // forgotten
      }
      return { id: c.id, listId: l.id, personId: c.personId, personName: p.name, customerId: p.customerId, change: c.change, reason: c.reason, runId: null, at: c.at };
    });
}

/** A sign-up past the quota joins an event's waitlist (Phase 4). */
export function joinOverflow(listId: string, personId: string, recordId: string) {
  const lists = load();
  const l = lists.find((x) => x.id === listId);
  if (!l) return;
  const position = l.members.filter((x) => x.state === "active").length + 1;
  const m = l.members.find((x) => x.personId === personId);
  if (m) Object.assign(m, { state: "active", position, source: "overflow", recordId, addedAt: Date.now() });
  else l.members.push({ personId, recordId, state: "active", position, source: "overflow", addedAt: Date.now() });
  change(l, personId, "joined", "waiting for a seat");
  store(lists);
}

/** Takes the member waiting with `recordId` off the list as `state`. */
export function settle(recordId: string, state: "promoted" | "left", reason: string) {
  const lists = load();
  for (const l of lists) {
    const m = l.members.find((x) => x.recordId === recordId && x.state === "active");
    if (!m) continue;
    m.state = state;
    closeUp(l);
    change(l, m.personId, state === "promoted" ? "promoted" : "left", reason);
  }
  store(lists);
}

/** The active members of a list with a record, in order. */
export function waiting(listId: string): { personId: string; recordId: string; position: number }[] {
  const l = load().find((x) => x.id === listId);
  return (l?.members ?? [])
    .filter((m) => m.state === "active" && m.recordId)
    .sort((a, b) => (a.position ?? 0) - (b.position ?? 0))
    .map((m) => ({ personId: m.personId, recordId: m.recordId!, position: m.position ?? 0 }));
}
