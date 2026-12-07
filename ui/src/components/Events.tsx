// Events (docs/MINI-APPS-PLAN.md, Phase 1b): what people sign up for. The
// list groups them as running, upcoming and past, each with its seats; the
// editor sets dates in a time zone, the quota and how seats are counted,
// when registration opens and closes, and closes an event by hand.
import { useEffect, useMemo, useState } from "react";
import { CalendarDays, Plus, Save, Trash2 } from "lucide-react";
import clsx from "clsx";
import { api } from "../lib/ipc";
import { eventPhase, eventWhen, localTimeZone, seatsText, type EventPhase } from "../lib/events";
import { formFields } from "../lib/form-fields";
import type { Event, EventAppCount, EventDraft } from "../lib/types";
import { useEvents } from "../store/events";
import { toast } from "../store/toast";

const PHASES: { phase: EventPhase; label: string }[] = [
  { phase: "running", label: "Running" },
  { phase: "upcoming", label: "Upcoming" },
  { phase: "past", label: "Past" },
];

const pad = (n: number) => String(n).padStart(2, "0");
const day = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** A new event: a week from now, 19:00 to 23:00, in this computer's zone. */
function blank(): EventDraft {
  const d = new Date(Date.now() + 7 * 86_400_000);
  return {
    id: null,
    name: "",
    description: "",
    location: "",
    starts: `${day(d)}T19:00`,
    ends: `${day(d)}T23:00`,
    timeZone: localTimeZone(),
    allDay: false,
    quota: 100,
    seatsBy: null,
    opens: null,
    closes: null,
    closed: false,
  };
}

const draftOf = (e: Event): EventDraft => ({
  id: e.id,
  name: e.name,
  description: e.description,
  location: e.location,
  starts: e.starts,
  ends: e.ends,
  timeZone: e.timeZone,
  allDay: e.allDay,
  quota: e.quota,
  seatsBy: e.seatsBy,
  opens: e.opens,
  closes: e.closes,
  closed: e.closed,
});

let zones: string[] | null = null;
function timeZones(): string[] {
  if (!zones) {
    try {
      zones = (Intl as unknown as { supportedValuesOf(k: string): string[] }).supportedValuesOf("timeZone");
    } catch {
      zones = [];
    }
  }
  return zones;
}

export function Events() {
  const { list, loaded } = useEvents();
  const [selected, setSelected] = useState<string | null>(null);
  const [draft, setDraft] = useState<EventDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [changingRegistration, setChangingRegistration] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const now = Date.now();

  useEffect(() => {
    void useEvents.getState().refresh();
  }, []);

  const current = list.find((e) => e.id === selected) ?? null;
  // Open the first event once the list loads, unless one is being made.
  useEffect(() => {
    if (!draft && list.length && !selected) {
      setSelected(list[0].id);
      setDraft(draftOf(list[0]));
    }
  }, [list, draft, selected]);

  const open = (e: Event) => {
    setSelected(e.id);
    setDraft(draftOf(e));
    setConfirming(false);
  };

  const save = async () => {
    if (!draft) return;
    setSaving(true);
    try {
      const saved = await api.saveEvent(draft);
      await useEvents.getState().refresh();
      setSelected(saved.id);
      setDraft(draftOf(saved));
      toast(draft.id ? `Saved “${saved.name}”` : `Created “${saved.name}”`);
    } catch (e) {
      toast(`Couldn't save: ${e}`);
    } finally {
      setSaving(false);
    }
  };

  const setRegistration = async () => {
    if (!current || saving || changingRegistration) return;
    setChangingRegistration(true);
    try {
      const saved = await api.setEventClosed(current.id, !current.closed);
      useEvents.setState((s) => ({ list: s.list.map((event) => event.id === saved.id ? saved : event) }));
      setDraft((editing) => editing?.id === saved.id ? { ...editing, closed: saved.closed } : editing);
      toast(saved.closed ? "Registration closed" : "Manual registration closure removed");
    } catch (e) {
      toast(`Couldn't change registration: ${e}`);
    } finally {
      setChangingRegistration(false);
    }
  };

  const remove = async () => {
    if (!current) return;
    try {
      await api.deleteEvent(current.id);
      setConfirming(false);
      setSelected(null);
      setDraft(null);
      await useEvents.getState().refresh();
      toast(`Deleted “${current.name}”`);
    } catch (e) {
      setConfirming(false);
      toast(`Couldn't delete: ${e}`);
    }
  };

  const dirty = !!draft && (!current || JSON.stringify(draftOf(current)) !== JSON.stringify(draft));

  return (
    <div className="inbox mini-apps flex min-h-0 min-w-0 flex-1 flex-col">
      <header data-tauri-drag-region className="inbox-head">
        <CalendarDays size={15} className="text-subtle" />
        <h1>Events</h1>
        <span className="text-muted">What people sign up for, with seats</span>
      </header>
      <div className="flex min-h-0 flex-1">
        <nav className="mini-app-list event-list" aria-label="Events">
          <button
            className="btn mb-2 w-full justify-center"
            onClick={() => {
              setSelected(null);
              setDraft(blank());
            }}
          >
            <Plus size={13} /> New event
          </button>
          {PHASES.map(({ phase, label }) => {
            const group = list.filter((e) => eventPhase(e, now) === phase);
            if (!group.length) return null;
            return (
              <div key={phase} className="flex flex-col gap-px" data-phase={phase}>
                <span className="event-group">{label}</span>
                {group.map((e) => (
                  <button key={e.id} className="event-item" data-active={e.id === selected || undefined} onClick={() => open(e)}>
                    <span className="flex items-center gap-1.5">
                      <span className="truncate font-medium text-text">{e.name}</span>
                      {e.closed && <span className="event-tag">Closed</span>}
                      {!e.closed && e.seatsLeft === 0 && <span className="event-tag" data-full>Full</span>}
                    </span>
                    <SeatsBar event={e} />
                  </button>
                ))}
              </div>
            );
          })}
        </nav>

        {!draft ? (
          <div className="inbox-empty flex-1">
            <CalendarDays size={22} className="text-subtle" />
            {loaded && list.length === 0 ? (
              <>
                <p className="font-medium">No events yet.</p>
                <p className="max-w-[440px] text-muted">
                  An event has dates and a quota of seats. Link it to a mini app's form, and every sign-up takes a seat until
                  there are none left; later ones are kept as full, so you can tell them.
                </p>
                <button className="btn-primary mt-2" onClick={() => setDraft(blank())}>
                  <Plus size={13} className="mr-1" /> New event
                </button>
              </>
            ) : (
              <p className="text-muted">{loaded ? "Pick an event." : "Loading…"}</p>
            )}
          </div>
        ) : (
          <section className="min-w-0 flex-1 overflow-y-auto" aria-label={draft.name || "New event"}>
            <div className="mini-app-head">
              <input
                className="mini-app-name"
                aria-label="Name"
                placeholder="Event name"
                size={Math.max(12, draft.name.length + 1)}
                value={draft.name}
                onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              />
              <span className="flex-1" />
              {dirty && <span className="text-[11.5px] text-muted">{draft.id ? "Unsaved changes" : "Not created yet"}</span>}
              {current && (
                <button
                  className="btn"
                  disabled={saving || changingRegistration}
                  onClick={() => void setRegistration()}
                  title={current.closed ? "Take sign-ups again" : "Take no more seats, whatever the dates"}
                >
                  {current.closed ? "Reopen" : "Close registration"}
                </button>
              )}
              <button className="btn-primary h-7" onClick={() => void save()} disabled={!dirty || saving || changingRegistration}>
                <Save size={12} className="mr-1.5" />
                {saving ? "Saving…" : draft.id ? "Save" : "Create"}
              </button>
              {current &&
                (confirming ? (
                  <span className="flex items-center gap-1">
                    <button className="btn-danger h-7" onClick={() => void remove()}>
                      Delete
                    </button>
                    <button className="btn h-7" onClick={() => setConfirming(false)}>
                      Keep
                    </button>
                  </span>
                ) : (
                  <button
                    className="btn"
                    onClick={() => setConfirming(true)}
                    title={current.records ? "An event with records can't be deleted; close it instead" : "Delete this event"}
                    disabled={current.records > 0}
                  >
                    <Trash2 size={12} />
                  </button>
                ))}
            </div>
            {current && <EventSummary event={current} />}
            <EventEditor draft={draft} onChange={setDraft} />
          </section>
        )}
      </div>
    </div>
  );
}

function SeatsBar({ event: e }: { event: Event }) {
  const pct = e.quota ? Math.min(100, (e.seatsTaken / e.quota) * 100) : 0;
  return (
    <span className="flex flex-col gap-1">
      <span className="flex items-center justify-between gap-2 text-[11px] text-subtle">
        <span className="truncate">{eventWhen(e).split(" – ")[0]}</span>
        <span className="shrink-0 tabular-nums" data-seats>
          {e.quota == null ? `${e.seatsTaken} taken` : `${e.seatsTaken}/${e.quota}`}
        </span>
      </span>
      {e.quota != null && (
        <span className="seats-track">
          <span className={clsx("seats-fill", e.seatsTaken >= e.quota && "is-full")} style={{ width: `${pct}%` }} />
        </span>
      )}
    </span>
  );
}

/** Where its seats stand, and whether it takes sign-ups now. */
function EventSummary({ event: e }: { event: Event }) {
  // Its records per mini app: every form that fills its seats.
  const [apps, setApps] = useState<EventAppCount[] | null>(null);
  useEffect(() => {
    let live = true;
    api
      .eventApps(e.id)
      .then((a) => live && setApps(a))
      .catch(() => live && setApps([]));
    return () => {
      live = false;
    };
  }, [e.id, e.records, e.seatsTaken]);
  const over = e.quota != null && e.seatsTaken > e.quota;
  const state = e.closed ? "Closed by hand" : e.open ? "Taking sign-ups" : Date.now() < (e.opensAt ?? 0) ? "Registration not open yet" : "Registration closed";
  return (
    <div className="event-summary" data-event-summary>
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Seats</span>
        <span className="text-[15px] font-semibold tabular-nums">{seatsText(e)}</span>
        {e.quota != null && (
          <span className="seats-track mt-1 w-[220px]">
            <span className={clsx("seats-fill", e.seatsTaken >= e.quota && "is-full")} style={{ width: `${Math.min(100, (e.seatsTaken / Math.max(1, e.quota)) * 100)}%` }} />
          </span>
        )}
      </div>
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Left</span>
        <span className="text-[15px] font-semibold tabular-nums">{e.seatsLeft == null ? "No limit" : e.seatsLeft}</span>
      </div>
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Records</span>
        <span className="text-[15px] font-semibold tabular-nums">{e.records}</span>
      </div>
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Registration</span>
        <span className={clsx("event-state", e.open ? "is-open" : "is-closed")}>{state}</span>
      </div>
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Arrived full or closed</span>
        <span className="text-[15px] font-semibold tabular-nums" data-turned-away>
          {apps == null ? "…" : apps.reduce((n, a) => n + a.noSeats + a.closed, 0)}
        </span>
      </div>
      {over && <p className="w-full text-[11.5px] text-[var(--warn)]">Over quota: the quota is below the seats already taken, so it takes no more.</p>}
      {apps && apps.length > 0 && (
        <table className="event-apps w-full" aria-label="Mini apps filling its seats" data-event-apps>
          <thead>
            <tr>
              <th>Mini app</th>
              <th>Records</th>
              <th>Got a seat</th>
              <th>Seats</th>
              <th>Arrived full</th>
              <th>Arrived closed</th>
            </tr>
          </thead>
          <tbody>
            {apps.map((a) => (
              <tr key={a.appId}>
                <td>{a.appName || "Deleted mini app"}</td>
                <td>{a.records}</td>
                <td>{a.confirmed}</td>
                <td>{a.seats}</td>
                <td>{a.noSeats}</td>
                <td>{a.closed}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

function Labeled({ label, hint, children, className }: { label: string; hint?: string; children: React.ReactNode; className?: string }) {
  return (
    <label className={clsx("flex flex-col gap-1", className)}>
      <span className="text-[11.5px] font-medium text-muted">{label}</span>
      {children}
      {hint && <span className="text-[11px] text-subtle">{hint}</span>}
    </label>
  );
}

/** Number fields across every mini app, for **Counts seats by**. */
function useNumberFields(): { key: string; label: string }[] {
  const [found, setFound] = useState<{ key: string; label: string }[]>([]);
  useEffect(() => {
    let live = true;
    void (async () => {
      try {
        const apps = await Promise.all((await api.listMiniApps()).map((a) => api.getMiniApp(a.id)));
        const seen = new Map<string, string>();
        for (const a of apps) for (const f of formFields(a.fields)) if (f.type === "number" && !seen.has(f.name)) seen.set(f.name, f.label);
        if (live) setFound([...seen].map(([key, label]) => ({ key, label })));
      } catch {
        // Only suggestions: a key can still be typed.
      }
    })();
    return () => {
      live = false;
    };
  }, []);
  return found;
}

function EventEditor({ draft, onChange }: { draft: EventDraft; onChange: (d: EventDraft) => void }) {
  const set = (patch: Partial<EventDraft>) => onChange({ ...draft, ...patch });
  const numberFields = useNumberFields();
  const zoneList = useMemo(timeZones, []);
  const toAllDay = (allDay: boolean) =>
    set({
      allDay,
      starts: allDay ? draft.starts.slice(0, 10) : `${draft.starts.slice(0, 10)}T19:00`,
      ends: allDay ? draft.ends.slice(0, 10) : `${(draft.ends || draft.starts).slice(0, 10)}T23:00`,
    });
  const seatsBy = draft.seatsBy ?? "";
  return (
    <div className="mini-app-pane flex max-w-[640px] flex-col gap-4">
      <Labeled label="Description" hint="Optional. Shown with the event on the form.">
        <textarea className="field py-1.5" rows={2} value={draft.description} onChange={(e) => set({ description: e.target.value })} />
      </Labeled>
      <Labeled label="Location" hint="Optional.">
        <input className="field" value={draft.location} onChange={(e) => set({ location: e.target.value })} />
      </Labeled>

      <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3">
        <legend className="px-1 text-[11.5px] font-medium text-muted">When</legend>
        <div className="flex flex-wrap items-start gap-3">
          <Labeled label="Starts">
            <input
              className="field w-[200px]"
              type={draft.allDay ? "date" : "datetime-local"}
              value={draft.starts}
              onChange={(e) => set({ starts: e.target.value })}
            />
          </Labeled>
          <Labeled label="Ends">
            <input
              className="field w-[200px]"
              type={draft.allDay ? "date" : "datetime-local"}
              value={draft.ends}
              onChange={(e) => set({ ends: e.target.value })}
            />
          </Labeled>
          <label className="mt-[26px] flex h-8 items-center gap-2 text-[12px]">
            <button type="button" role="switch" aria-checked={draft.allDay} className="switch" onClick={() => toAllDay(!draft.allDay)}>
              <span />
            </button>
            All day
          </label>
        </div>
        <Labeled label="Time zone" hint="The dates above are in this zone, and guests see them in it too.">
          <input className="field w-[260px]" list="event-time-zones" value={draft.timeZone} onChange={(e) => set({ timeZone: e.target.value })} />
          <datalist id="event-time-zones">
            {zoneList.map((z) => (
              <option key={z} value={z} />
            ))}
          </datalist>
        </Labeled>
      </fieldset>

      <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3">
        <legend className="px-1 text-[11.5px] font-medium text-muted">Seats</legend>
        <div className="flex flex-wrap items-end gap-3">
          <Labeled label="Quota">
            <input
              className="field w-[120px]"
              type="number"
              min={0}
              aria-label="Quota"
              disabled={draft.quota == null}
              value={draft.quota ?? ""}
              placeholder="No limit"
              onChange={(e) => set({ quota: Math.max(0, Math.floor(Number(e.target.value) || 0)) })}
            />
          </Labeled>
          <label className="mb-[6px] flex items-center gap-2 text-[12px]">
            <button
              type="button"
              role="switch"
              aria-checked={draft.quota == null}
              aria-label="No limit"
              className="switch"
              onClick={() => set({ quota: draft.quota == null ? 100 : null })}
            >
              <span />
            </button>
            No limit
          </label>
          <Labeled label="Counts seats by">
            <select
              className="field w-[240px]"
              value={numberFields.some((f) => f.key === seatsBy) || !seatsBy ? seatsBy : "__other"}
              onChange={(e) => set({ seatsBy: e.target.value === "__other" ? seatsBy || "guests" : e.target.value || null })}
            >
              <option value="">One per record</option>
              {numberFields.map((f) => (
                <option key={f.key} value={f.key}>
                  The number in “{f.label}”
                </option>
              ))}
              {seatsBy && !numberFields.some((f) => f.key === seatsBy) && <option value="__other">The number in `{seatsBy}`</option>}
            </select>
          </Labeled>
        </div>
        <p className="text-[11px] text-subtle">
          Counted by a number field, an RSVP for 3 guests takes 3 seats. A record from a form without that field takes one.
        </p>
      </fieldset>

      <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3">
        <legend className="px-1 text-[11.5px] font-medium text-muted">Registration</legend>
        <div className="flex flex-wrap gap-3">
          <Labeled label="Opens" hint="Empty: right away.">
            <input
              className="field w-[200px]"
              type="datetime-local"
              value={draft.opens ?? ""}
              onChange={(e) => set({ opens: e.target.value || null })}
            />
          </Labeled>
          <Labeled label="Closes" hint="Empty: when the event starts.">
            <input
              className="field w-[200px]"
              type="datetime-local"
              value={draft.closes ?? ""}
              onChange={(e) => set({ closes: e.target.value || null })}
            />
          </Labeled>
          <Labeled label="Status">
            <select className="field w-[180px]" value={draft.closed ? "closed" : "open"} onChange={(e) => set({ closed: e.target.value === "closed" })}>
              <option value="open">Open</option>
              <option value="closed">Closed by hand</option>
            </select>
          </Labeled>
        </div>
        <p className="text-[11px] text-subtle">
          While registration is closed, sign-ups are still saved, as full with the reason “closed”, so a workflow can tell them.
        </p>
      </fieldset>
    </div>
  );
}
