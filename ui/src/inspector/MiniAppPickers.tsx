// The Inspector's pickers for the Phase 3 mini app nodes
// (docs/MINI-APPS-PLAN.md): a mini app, which also fills the node's hidden
// `fields` (the trigger's outputs and Add to mini app's inputs), and an
// event for Event availability.
import { useEffect, useState } from "react";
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
}: {
  id: string;
  value: string;
  siblings: Record<string, JsonValue>;
  onPatch: (patch: Record<string, JsonValue>) => void;
}) {
  const list = useMiniApps((s) => s.list);
  const loaded = useMiniApps((s) => s.loaded);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!loaded) void useMiniApps.getState().refresh();
  }, [loaded]);
  const app = list.find((a) => a.id === value || a.slug === value);
  const keys = Array.isArray(siblings.fields) ? siblings.fields.map(String) : [];

  // The app's fields may have changed since the node was set up: offer to
  // pick them up, so its ports match what a run gets.
  const [current, setCurrent] = useState<string[] | null>(null);
  useEffect(() => {
    setCurrent(null);
    if (app) miniAppFieldKeys(app.id).then(setCurrent, () => setCurrent(null));
  }, [app?.id, app?.revision]); // eslint-disable-line react-hooks/exhaustive-deps
  const stale = current !== null && current.join("\n") !== keys.join("\n");

  const pick = async (next: string) => {
    setError(null);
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
        <option value="">Pick a mini app…</option>
        {list.map((a) => (
          <option key={a.id} value={a.id}>
            {a.name}
          </option>
        ))}
        {value !== "" && !app && loaded && <option value={value}>{value} (missing)</option>}
      </select>
      {app && (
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
