// Lists of people (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2): make, rename and
// delete lists; add people by search; remove them; reorder an ordered list
// by dragging; and see each member's history.
import { useCallback, useEffect, useState } from "react";
import { ArrowDown, ArrowUp, GripVertical, History, ListChecks, Plus, Trash2, UserPlus, X } from "lucide-react";
import { api } from "../lib/ipc";
import type { ListMember, ListRule, MemberChange, PeopleList, Person } from "../lib/types";
import { formFields } from "../lib/form-fields";
import { toast } from "../store/toast";
import { useListSelection } from "../store/lists";

const when = (ms: number) =>
  new Date(ms).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });

const SOURCES: Record<string, string> = {
  hand: "By hand",
  workflow: "Workflow",
  form: "Form",
  rule: "Rule",
  overflow: "Waitlist",
};

const CHANGES: Record<string, string> = {
  joined: "Joined",
  left: "Left",
  promoted: "Promoted",
  expired: "Expired",
};

const isEmail = (s: string) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(s.trim());

export function Lists() {
  const [lists, setLists] = useState<PeopleList[] | null>(null);
  const [selected, setSelectedState] = useState<string | null>(() => useListSelection.getState().id);
  const setSelected = useCallback((next: string | null | ((id: string | null) => string | null)) => {
    setSelectedState((id) => {
      const value = typeof next === "function" ? next(id) : next;
      useListSelection.setState({ id: value });
      return value;
    });
  }, []);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const all = await api.listLists();
      setLists(all);
      setError(null);
      setSelected((id) => (id && all.some((l) => l.id === id) ? id : (all[0]?.id ?? null)));
    } catch (e) {
      setError(String(e));
    }
  }, [setSelected]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const current = lists?.find((l) => l.id === selected) ?? null;

  return (
    <div className="inbox mini-apps flex min-h-0 min-w-0 flex-1 flex-col">
      <header data-tauri-drag-region className="inbox-head">
        <ListChecks size={15} className="text-subtle" />
        <h1>Lists</h1>
        <span className="text-muted">Groups of people: waitlists, VIPs, newsletters, members</span>
      </header>
      <div className="flex min-h-0 flex-1">
        <nav className="mini-app-list" aria-label="Lists">
          <button className="btn mb-2 w-full justify-center" onClick={() => setCreating(true)}>
            <Plus size={13} /> New list
          </button>
          {creating && (
            <NewList
              onCancel={() => setCreating(false)}
              onCreated={(l) => {
                setCreating(false);
                setSelected(l.id);
                void refresh();
              }}
            />
          )}
          {error && (
            <div className="mb-2 flex flex-col gap-2 rounded border border-line px-2 py-2" role="alert">
              <p>Couldn't load lists.</p>
              <button className="btn self-start" onClick={() => void refresh()}>Retry</button>
            </div>
          )}
          {lists?.map((l) => (
            <button key={l.id} className="event-item" data-active={l.id === selected || undefined} onClick={() => setSelected(l.id)}>
              <span className="flex min-w-0 items-center gap-1.5">
                <span className="min-w-0 truncate font-medium text-text">{l.name}</span>
                {l.ordered && <span className="event-tag shrink-0">Ordered</span>}
                <span className="ml-auto shrink-0 tabular-nums text-subtle">{l.members}</span>
              </span>
            </button>
          ))}
        </nav>
        {current ? (
          <ListPage key={current.id} list={current} onChanged={() => void refresh()} />
        ) : (
          <div className="inbox-empty flex-1 overflow-y-auto">
            <ListChecks size={22} className="text-subtle" />
            {lists === null ? (
              <p className="text-muted">Loading…</p>
            ) : (
              <>
                <p className="font-medium">No lists yet.</p>
                <p className="max-w-[460px] text-muted">
                  A list is a named group of people. What it does depends on where you use it: workflows can add people, check
                  who's on it, react when someone joins or leaves, and email every member.
                </p>
                <button className="btn mt-2" onClick={() => setCreating(true)}>
                  <Plus size={13} className="mr-1" /> New list
                </button>
              </>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function NewList({ onCancel, onCreated }: { onCancel: () => void; onCreated: (l: PeopleList) => void }) {
  const [name, setName] = useState("");
  const [ordered, setOrdered] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <form
      className="mb-2 flex flex-col gap-2 rounded-md border border-line p-2"
      aria-label="New list"
      onSubmit={async (e) => {
        e.preventDefault();
        try {
          onCreated(await api.saveList(null, name, ordered));
        } catch (err) {
          setError(String(err));
        }
      }}
    >
      <input className="field" aria-label="List name" placeholder="Newsletter" autoFocus value={name} onChange={(e) => setName(e.target.value)} />
      <label className="flex items-center gap-2 text-[12px]">
        <input type="checkbox" checked={ordered} onChange={(e) => setOrdered(e.target.checked)} />
        Ordered, like a waitlist
      </label>
      {error && <p role="alert" className="text-[11.5px] text-danger">{error}</p>}
      <div className="flex gap-2">
        <button type="submit" className="btn" disabled={!name.trim()}>Create</button>
        <button type="button" className="btn" onClick={onCancel}>Cancel</button>
      </div>
    </form>
  );
}

function ListPage({ list, onChanged }: { list: PeopleList; onChanged: () => void }) {
  const [members, setMembers] = useState<ListMember[] | null>(null);
  const [name, setName] = useState(list.name);
  const [history, setHistory] = useState<{ person: ListMember["person"] | null; changes: MemberChange[] } | null>(null);
  const [dragging, setDragging] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);

  const load = useCallback(async () => {
    setMembers(await api.listMembers(list.id, false));
  }, [list.id]);

  useEffect(() => {
    void load();
  }, [load]);

  const after = async (work: Promise<unknown>, done?: string) => {
    try {
      await work;
      if (done) toast(done);
      await load();
      onChanged();
    } catch (e) {
      toast(String(e));
    }
  };

  const showHistory = async (person: ListMember["person"] | null) => {
    setHistory({ person, changes: await api.listHistory(list.id, person?.id ?? null) });
  };

  const move = (personId: string, position: number) => after(api.moveListMember(list.id, personId, position));

  return (
    <section className="flex min-w-0 flex-1 overflow-hidden" aria-label={list.name} data-list-page>
      <div className="min-w-0 flex-1 overflow-y-auto">
        <div className="mini-app-head flex-wrap">
          <input
            className="mini-app-name"
            aria-label="List name"
            size={Math.max(10, name.length + 1)}
            value={name}
            onChange={(e) => setName(e.target.value)}
            onBlur={() => name.trim() !== list.name && void after(api.saveList(list.id, name, list.ordered), "List renamed")}
            onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          />
          <div className="ml-auto flex items-center gap-2">
            <label className="flex items-center gap-2 text-[12.5px]" title="Members have positions 1, 2, 3…, like a waitlist">
              <input type="checkbox" checked={list.ordered} onChange={(e) => void after(api.saveList(list.id, list.name, e.target.checked))} />
              Ordered
            </label>
            <button className="btn" onClick={() => void showHistory(null)}>
              <History size={13} /> History
            </button>
            {confirmDelete ? (
              <span className="flex items-center gap-1">
                <button className="btn-danger" onClick={() => void after(api.deleteList(list.id), `Deleted “${list.name}”`)}>
                  Delete “{list.name}”
                </button>
                <button className="btn" onClick={() => setConfirmDelete(false)}>Cancel</button>
              </span>
            ) : (
              <button className="btn" title="Delete this list" aria-label="Delete list" onClick={() => setConfirmDelete(true)}>
                <Trash2 size={13} />
              </button>
            )}
          </div>
        </div>
        <div className="flex flex-col gap-4 px-6 pb-8">
          <RuleEditor list={list} onSaved={() => void after(Promise.resolve())} />
          {list.membership === "manual" && <AddPeople listId={list.id} onAdded={(r) => void after(Promise.resolve(), r)} />}
          <div className="flex flex-col gap-2">
            <h3 className="text-[13px] font-semibold">
              Members · {members?.length ?? "…"}
              {list.ordered && <span className="ml-2 text-[11.5px] font-normal text-subtle">Drag to reorder</span>}
            </h3>
            {members?.length === 0 ? (
              <p className="text-[12.5px] text-muted">Nobody yet. Add people above, or from a workflow with Add to list.</p>
            ) : (
              <div className="data-table-wrap">
                <table className="data-table" aria-label="Members">
                  <thead>
                    <tr>
                      {list.ordered && <th aria-label="Position">#</th>}
                      <th>Customer ID</th>
                      <th>Name</th>
                      <th>Email</th>
                      <th>Added</th>
                      <th>How</th>
                      <th aria-label="Actions" />
                    </tr>
                  </thead>
                  <tbody>
                    {members?.map((m, i) => (
                      <tr
                        key={m.person.id}
                        draggable={list.ordered}
                        data-dragging={dragging === m.person.id || undefined}
                        onDragStart={() => setDragging(m.person.id)}
                        onDragEnd={() => setDragging(null)}
                        onDragOver={(e) => list.ordered && e.preventDefault()}
                        onDrop={() => {
                          if (dragging && dragging !== m.person.id) void move(dragging, m.position ?? i + 1);
                          setDragging(null);
                        }}
                      >
                        {list.ordered && (
                          <td className="tabular-nums">
                            <span className="flex items-center gap-1">
                              <GripVertical size={12} className="cursor-grab text-subtle" aria-hidden />
                              {m.position}
                            </span>
                          </td>
                        )}
                        <td className="tabular-nums">{m.person.customerId}</td>
                        <td>{m.person.name || "—"}</td>
                        <td>{m.person.email ?? "—"}</td>
                        <td>{when(m.addedAt)}</td>
                        <td>{SOURCES[m.source] ?? m.source}</td>
                        <td>
                          <span className="flex justify-end gap-0.5">
                            {list.ordered && (
                              <>
                                <IconButton label={`Move ${m.person.name || m.person.customerId} up`} disabled={i === 0} onClick={() => void move(m.person.id, (m.position ?? 1) - 1)}>
                                  <ArrowUp size={12} />
                                </IconButton>
                                <IconButton
                                  label={`Move ${m.person.name || m.person.customerId} down`}
                                  disabled={i === members.length - 1}
                                  onClick={() => void move(m.person.id, (m.position ?? 1) + 1)}
                                >
                                  <ArrowDown size={12} />
                                </IconButton>
                              </>
                            )}
                            <IconButton label={`History of ${m.person.name || m.person.customerId}`} onClick={() => void showHistory(m.person)}>
                              <History size={12} />
                            </IconButton>
                            {list.membership === "manual" && <IconButton
                              label={`Remove ${m.person.name || m.person.customerId}`}
                              onClick={() => void after(api.removeFromList(list.id, m.person.id), `Removed ${m.person.name || m.person.customerId}`)}
                            >
                              <X size={12} />
                            </IconButton>}
                          </span>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      </div>
      {history && (
        <aside className="list-history" aria-label="Membership history" data-list-history>
          <div className="flex items-center gap-2 border-b border-line px-4 py-3">
            <History size={14} className="text-subtle" />
            <h3 className="text-[13px] font-semibold">{history.person ? `${history.person.name || history.person.customerId}'s history` : "History"}</h3>
            <button className="ml-auto text-subtle hover:text-text" aria-label="Close history" onClick={() => setHistory(null)}>
              <X size={14} />
            </button>
          </div>
          <ol className="flex flex-col gap-2 overflow-y-auto p-4">
            {history.changes.length === 0 && <li className="text-[12.5px] text-muted">No changes yet.</li>}
            {history.changes.map((c) => (
              <li key={c.id} className="flex flex-col gap-0.5 text-[12.5px]" data-change={c.change}>
                <span>
                  <span className="list-change-tag" data-kind={c.change}>{CHANGES[c.change] ?? c.change}</span>{" "}
                  {!history.person && <span className="font-medium">{c.personName || c.customerId}</span>}
                </span>
                <span className="text-[11.5px] text-subtle">
                  {when(c.at)}
                  {c.reason && ` · ${c.reason}`}
                </span>
              </li>
            ))}
          </ol>
        </aside>
      )}
    </section>
  );
}

function IconButton({ label, disabled, onClick, children }: { label: string; disabled?: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <button
      className="grid size-6 place-items-center rounded text-subtle transition-colors hover:bg-hover hover:text-text disabled:opacity-30"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

const OPS = [
  { value: "equals", label: "is" },
  { value: "contains", label: "contains" },
  { value: "is_empty", label: "is empty" },
] as const;

/** **Members come from**: by hand, or a rule over a form's answers (Phase 6). */
function RuleEditor({ list, onSaved }: { list: PeopleList; onSaved: () => void }) {
  const saved = (list.rule ?? null) as ListRule | null;
  const [mode, setMode] = useState<"manual" | "rule">(list.membership);
  const [rule, setRule] = useState<ListRule>(saved ?? { appId: "", filters: [{ field: "", op: "equals", value: "" }], createdAfter: null, createdBefore: null });
  const [apps, setApps] = useState<{ id: string; name: string; slug: string }[]>([]);
  const [fields, setFields] = useState<{ name: string; label: string }[]>([]);
  useEffect(() => {
    api.listMiniApps().then((a) => setApps(a.map(({ id, name, slug }) => ({ id, name, slug }))), () => setApps([]));
  }, []);
  const app = apps.find((a) => a.id === rule.appId || a.slug === rule.appId);
  useEffect(() => {
    if (!app) return setFields([]);
    api.getMiniApp(app.id).then((a) => setFields(formFields(a.fields).map((f) => ({ name: f.name, label: f.label }))), () => setFields([]));
  }, [app?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const save = async (next: ListRule | null) => {
    try {
      await api.saveListRule(list.id, next);
      toast(next ? "Rule saved: members follow it now" : "Members are added by hand again");
      onSaved();
    } catch (e) {
      toast(String(e));
    }
  };
  const setFilter = (i: number, patch: Partial<ListRule["filters"][number]>) =>
    setRule({ ...rule, filters: rule.filters.map((f, j) => (j === i ? { ...f, ...patch } : f)) });
  return (
    <fieldset className="flex flex-col gap-2 rounded-lg border border-line p-3" data-list-rule>
      <legend className="px-1 text-[11.5px] font-medium text-muted">Members come from</legend>
      <div className="flex gap-4 text-[12.5px]">
        <label className="flex items-center gap-1.5">
          <input type="radio" checked={mode === "manual"} onChange={() => setMode("manual")} /> People added by hand or by workflows
        </label>
        <label className="flex items-center gap-1.5">
          <input type="radio" checked={mode === "rule"} onChange={() => setMode("rule")} /> A rule
        </label>
      </div>
      {mode === "rule" && (
        <>
          <div className="flex flex-wrap items-center gap-2 text-[12.5px]">
            <span>Everyone whose latest answer on</span>
            <select className="field" style={{ width: 220 }} aria-label="Rule form" value={app?.id ?? ""} onChange={(e) => setRule({ ...rule, appId: e.target.value })}>
              <option value="">Pick a form</option>
              {apps.map((a) => (
                <option key={a.id} value={a.id}>{a.name}</option>
              ))}
            </select>
            <span>has</span>
          </div>
          {rule.filters.map((f, i) => (
            <div key={i} className="flex flex-wrap items-center gap-2" data-rule-filter>
              <select className="field" style={{ width: 200 }} aria-label="Rule field" value={f.field} onChange={(e) => setFilter(i, { field: e.target.value })}>
                <option value="">Field</option>
                {fields.map((x) => (
                  <option key={x.name} value={x.name}>{x.label}</option>
                ))}
              </select>
              <select className="field" style={{ width: 120 }} aria-label="Rule test" value={f.op} onChange={(e) => setFilter(i, { op: e.target.value as ListRule["filters"][number]["op"] })}>
                {OPS.map((o) => (
                  <option key={o.value} value={o.value}>{o.label}</option>
                ))}
              </select>
              {f.op !== "is_empty" && (
                <input className="field" style={{ width: 160 }} aria-label="Rule value" value={f.value} onChange={(e) => setFilter(i, { value: e.target.value })} />
              )}
              {rule.filters.length > 1 && (
                <button className="text-[11.5px] text-muted hover:text-text" onClick={() => setRule({ ...rule, filters: rule.filters.filter((_, j) => j !== i) })}>
                  Remove
                </button>
              )}
            </div>
          ))}
          <div className="flex items-center gap-2">
            <button className="btn h-7" onClick={() => setRule({ ...rule, filters: [...rule.filters, { field: "", op: "equals", value: "" }] })}>
              <Plus size={12} /> And
            </button>
            <button className="btn-primary h-7" disabled={!app || rule.filters.some((f) => !f.field)} onClick={() => void save({ ...rule, appId: app!.id })}>
              Save rule
            </button>
          </div>
          <p className="text-[11px] text-subtle">
            Members join and leave by themselves as answers arrive, change or are deleted, and List changed runs for each. Nobody can be
            added or removed by hand.
          </p>
        </>
      )}
      {mode === "manual" && list.membership === "rule" && (
        <div className="flex items-center gap-2">
          <button className="btn h-7" onClick={() => void save(null)}>Stop using the rule</button>
          <span className="text-[11px] text-subtle">Its members stay; you can add and remove people again.</span>
        </div>
      )}
    </fieldset>
  );
}

/** Search people to add, or add a new email. */
function AddPeople({ listId, onAdded }: { listId: string; onAdded: (message: string) => void }) {
  const [q, setQ] = useState("");
  const [found, setFound] = useState<Person[]>([]);
  useEffect(() => {
    if (!q.trim()) return setFound([]);
    const t = setTimeout(() => api.listPeople(q).then((p) => setFound(p.slice(0, 6)), () => setFound([])), 150);
    return () => clearTimeout(t);
  }, [q]);
  const add = async (who: Parameters<typeof api.addToList>[1], label: string) => {
    try {
      const r = await api.addToList(listId, who);
      onAdded(r.changed ? `Added ${label}` : `${label} is already on this list`);
      setQ("");
    } catch (e) {
      toast(String(e));
    }
  };
  return (
    <div className="relative max-w-[480px]" data-add-people>
      <label className="people-search !mb-0">
        <UserPlus size={13} className="shrink-0 text-subtle" />
        <input aria-label="Add people" placeholder="Add people: search by name, email or ID" value={q} onChange={(e) => setQ(e.target.value)} />
      </label>
      {q.trim() && (
        <ul className="list-suggestions" role="listbox" aria-label="People to add">
          {found.map((p) => (
            <li key={p.id}>
              <button role="option" aria-selected={false} onClick={() => void add({ by: "person", value: p.id }, p.name || p.customerId)}>
                <span className="font-medium">{p.name || p.email}</span>
                <span className="text-subtle">{p.customerId} · {p.email ?? p.phone ?? ""}</span>
              </button>
            </li>
          ))}
          {isEmail(q) && !found.some((p) => p.email === q.trim().toLowerCase()) && (
            <li>
              <button role="option" aria-selected={false} onClick={() => void add({ by: "email", value: q.trim() }, q.trim())}>
                <span className="font-medium">Add {q.trim()}</span>
                <span className="text-subtle">A new person with this email</span>
              </button>
            </li>
          )}
          {!found.length && !isEmail(q) && <li className="px-3 py-2 text-subtle">Nobody matches. Type an email to add someone new.</li>}
        </ul>
      )}
    </div>
  );
}
