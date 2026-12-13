// The Inspector's pickers for the Phase 3 mini app nodes
// (docs/MINI-APPS-PLAN.md): a mini app, which also fills the node's hidden
// `fields` (the trigger's outputs and Add to mini app's inputs), an event
// for Event availability, and Email the patron's To (Phase 3b): one of the
// app's Email fields, since it sends only to the record's own address.
// Phase 4 adds Find records' filters and Ask with mini app's note in place
// of Wait for answers' own fields.
import { useEffect, useState } from "react";
import { Plus, X } from "lucide-react";
import { api } from "../lib/ipc";
import { formFields } from "../lib/form-fields";
import type { JsonValue } from "../lib/types";
import { useEvents } from "../store/events";
import { useMiniApps } from "../store/miniApps";

/** The app a node names (by id, or by slug in example files). */
function findApp(value: string) {
  return useMiniApps.getState().list.find((a) => a.id === value || a.slug === value);
}

/** A node card's summary: the app's name, not its id. */
export function miniAppName(value: string): string {
  return findApp(value)?.name ?? value;
}

/** The field keys of an app's current revision, in form order. */
export async function miniAppFieldKeys(id: string): Promise<string[]> {
  const app = await api.getMiniApp(id);
  return formFields(app.fields).map((f) => f.name);
}

export function MiniAppPicker({
  id,
  value,
  siblings,
  onPatch,
  optional,
}: {
  id: string;
  value: string;
  siblings: Record<string, JsonValue>;
  onPatch: (patch: Record<string, JsonValue>) => void;
  /** No app is a choice too (Wait for answers then asks its own fields). */
  optional?: boolean;
}) {
  const list = useMiniApps((s) => s.list);
  const loaded = useMiniApps((s) => s.loaded);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!loaded) void useMiniApps.getState().refresh();
  }, [loaded]);
  const app = list.find((a) => a.id === value || a.slug === value);
  // Only the trigger and Add to mini app keep the app's field keys (their
  // ports); Email the patron reads the record it's given.
  const keepsFields = "fields" in siblings;
  const keys = Array.isArray(siblings.fields) ? siblings.fields.map(String) : [];

  // The app's fields may have changed since the node was set up: offer to
  // pick them up, so its ports match what a run gets.
  const [current, setCurrent] = useState<string[] | null>(null);
  useEffect(() => {
    setCurrent(null);
    if (app) miniAppFieldKeys(app.id).then(setCurrent, () => setCurrent(null));
  }, [app?.id, app?.revision]); // eslint-disable-line react-hooks/exhaustive-deps
  const stale = keepsFields && current !== null && current.join("\n") !== keys.join("\n");

  const pick = async (next: string) => {
    setError(null);
    if (!keepsFields) return onPatch({ miniApp: next });
    if (!next) return onPatch({ miniApp: "", fields: [] });
    try {
      onPatch({ miniApp: next, fields: await miniAppFieldKeys(next) });
    } catch (e) {
      setError(String(e));
    }
  };
  return (
    <div className="flex flex-col gap-1.5">
      <select id={id} value={app?.id ?? value} onChange={(e) => void pick(e.target.value)} className="field">
        <option value="">{optional ? "None: ask the fields below" : "Pick a mini app…"}</option>
        {list.map((a) => (
          <option key={a.id} value={a.id}>
            {a.name}
          </option>
        ))}
        {value !== "" && !app && loaded && <option value={value}>{value} (missing)</option>}
      </select>
      {app && keepsFields && (
        <p className="text-[12px] text-subtle">
          {keys.length > 0 ? `Fields: ${keys.join(", ")}` : "No fields yet."}{" "}
          {stale && (
            <button type="button" className="link" onClick={() => onPatch({ miniApp: app.id, fields: current })}>
              Update to its current fields
            </button>
          )}
        </p>
      )}
      {error && <p className="text-[12px] text-danger">{error}</p>}
    </div>
  );
}

/** One of the picked app's Email fields; empty means its first. */
export function EmailFieldPicker({
  id,
  value,
  app,
  onChange,
}: {
  id: string;
  value: string;
  app: string;
  onChange: (v: JsonValue) => void;
}) {
  const list = useMiniApps((s) => s.list);
  const found = list.find((a) => a.id === app || a.slug === app);
  const [emails, setEmails] = useState<{ name: string; label: string }[] | null>(null);
  useEffect(() => {
    setEmails(null);
    if (!found) return;
    api.getMiniApp(found.id).then(
      (a) => setEmails(formFields(a.fields).filter((f) => f.type === "email").map((f) => ({ name: f.name, label: f.label || f.name }))),
      () => setEmails([]),
    );
  }, [found?.id, found?.revision]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!found) return <p className="text-[12px] text-subtle">Pick a mini app first.</p>;
  if (emails && emails.length === 0) return <p className="text-[12px] text-danger">“{found.name}” has no Email field to send to.</p>;
  const known = !value || (emails ?? []).some((f) => f.name === value);
  return (
    <select id={id} value={value} onChange={(e) => onChange(e.target.value)} className="field">
      <option value="">{emails?.[0] ? `${emails[0].label} (its first Email field)` : "Its first Email field"}</option>
      {(emails ?? []).map((f) => (
        <option key={f.name} value={f.name}>
          {f.label}
        </option>
      ))}
      {!known && emails && <option value={value}>{value} (not an Email field)</option>}
    </select>
  );
}

export function EventPicker({ id, value, onChange }: { id: string; value: string; onChange: (v: JsonValue) => void }) {
  const list = useEvents((s) => s.list);
  const loaded = useEvents((s) => s.loaded);
  useEffect(() => {
    if (!loaded) void useEvents.getState().refresh();
  }, [loaded]);
  return (
    <>
      <input
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder="Gala Night, or {{ input.event }}"
        list={`${id}-events`}
        spellCheck={false}
        autoCorrect="off"
        autoCapitalize="off"
        className="field placeholder:text-subtle"
      />
      <datalist id={`${id}-events`}>
        {list.map((e) => (
          <option key={e.id} value={e.name} />
        ))}
      </datalist>
    </>
  );
}

/** A list by name, from the Lists page (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2). */
export function ListPicker({ id, value, onChange }: { id: string; value: string; onChange: (v: JsonValue) => void }) {
  const [lists, setLists] = useState<{ id: string; name: string; members: number }[]>([]);
  useEffect(() => {
    api.listLists().then(setLists, () => setLists([]));
  }, []);
  const known = lists.find((l) => l.name.toLowerCase() === value.trim().toLowerCase() || l.id === value);
  return (
    <>
      <input
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder="Newsletter"
        list={`${id}-lists`}
        spellCheck={false}
        autoCorrect="off"
        autoCapitalize="off"
        className="field placeholder:text-subtle"
        data-list-picker
      />
      <datalist id={`${id}-lists`}>
        {lists.map((l) => (
          <option key={l.id} value={l.name} />
        ))}
      </datalist>
      {value.trim() && !known && lists.length > 0 && (
        <span className="text-[11px] text-subtle">No list named “{value.trim()}” yet: make it on the Lists page.</span>
      )}
    </>
  );
}

/** The picked app's fields, for the editors below. */
function useAppFields(app: string) {
  const list = useMiniApps((s) => s.list);
  const loaded = useMiniApps((s) => s.loaded);
  useEffect(() => {
    if (!loaded) void useMiniApps.getState().refresh();
  }, [loaded]);
  const found = list.find((a) => a.id === app || a.slug === app);
  const [fields, setFields] = useState<{ name: string; label: string }[] | null>(null);
  useEffect(() => {
    setFields(null);
    if (!found) return;
    api.getMiniApp(found.id).then(
      (a) => setFields(formFields(a.fields).map((f) => ({ name: f.name, label: f.label || f.name }))),
      () => setFields([]),
    );
  }, [found?.id, found?.revision]); // eslint-disable-line react-hooks/exhaustive-deps
  return { found, fields };
}

/** In place of Wait for answers' fields when it asks with a mini app. */
export function AskedFieldsNote({ app }: { app: string }) {
  const { found, fields } = useAppFields(app);
  return (
    <p className="text-[12px] text-subtle" data-asked-fields>
      {found ? (
        <>
          Asks with “{found.name}”'s form{fields && fields.length > 0 ? `: ${fields.map((f) => f.label).join(", ")}` : ""}. Values fills in
          what the run already knows.
        </>
      ) : (
        "Asks with the mini app's form."
      )}
    </p>
  );
}

const OPS: { value: string; label: string }[] = [
  { value: "equals", label: "equals" },
  { value: "contains", label: "contains" },
  { value: "is_empty", label: "is empty" },
];

type Filter = { field: string; op: string; value: string };

/** Find records' filters: a field of the app, how to compare, and a value
 * (a template). Every filter must match. */
export function FindFiltersEditor({ value, app, onChange }: { value: JsonValue; app: string; onChange: (v: JsonValue) => void }) {
  const { found, fields } = useAppFields(app);
  const rows: Filter[] = (Array.isArray(value) ? value : []).map((r) => {
    const o = r && typeof r === "object" && !Array.isArray(r) ? r : {};
    return { field: String(o.field ?? ""), op: String(o.op ?? "equals"), value: String(o.value ?? "") };
  });
  const set = (next: Filter[]) => onChange(next as unknown as JsonValue);
  const edit = (i: number, patch: Partial<Filter>) => set(rows.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  if (!found) return <p className="text-[12px] text-subtle">Pick a mini app first.</p>;
  return (
    <div className="flex flex-col gap-2" data-find-filters>
      {rows.length === 0 && <p className="text-[12px] text-subtle">No filters: every record, newest first.</p>}
      {rows.map((r, i) => {
        const known = !r.field || (fields ?? []).some((f) => f.name === r.field);
        return (
          <div key={i} className="flex flex-col gap-1 rounded-md border border-line p-2">
            <div className="flex items-center gap-1.5">
              <select aria-label="Field" className="field" style={{ width: "auto", flex: "1 1 0", minWidth: 0 }} value={r.field} onChange={(e) => edit(i, { field: e.target.value })}>
                <option value="">Field…</option>
                {(fields ?? []).map((f) => (
                  <option key={f.name} value={f.name}>
                    {f.label}
                  </option>
                ))}
                {!known && fields && <option value={r.field}>{r.field} (not a field)</option>}
              </select>
              <select aria-label="Is" className="field" style={{ width: 104, flex: "none" }} value={r.op} onChange={(e) => edit(i, { op: e.target.value })}>
                {OPS.map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
              <button type="button" className="btn h-7 w-7 justify-center p-0" title="Remove this filter" aria-label="Remove this filter" onClick={() => set(rows.filter((_, j) => j !== i))}>
                <X size={12} />
              </button>
            </div>
            {r.op !== "is_empty" && (
              <input
                aria-label="Value"
                className="field font-mono text-[12px] placeholder:text-subtle"
                value={r.value}
                placeholder="{{ nodes.trigger.output.email }}"
                spellCheck={false}
                autoCorrect="off"
                autoCapitalize="off"
                onChange={(e) => edit(i, { value: e.target.value })}
              />
            )}
          </div>
        );
      })}
      <button type="button" className="btn h-7 self-start" onClick={() => set([...rows, { field: fields?.[0]?.name ?? "", op: "equals", value: "" }])}>
        <Plus size={12} /> Add filter
      </button>
    </div>
  );
}
