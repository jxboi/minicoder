// Events (docs/MINI-APPS-PLAN.md, Phase 1b): what people sign up for. The
// list groups them as running, upcoming and past, each with its seats; the
// editor sets dates in a time zone, the quota and how seats are counted,
// when registration opens and closes, and closes an event by hand.
import { CreateWithAI } from "./CreateWithAI";
import { EditInChat } from "./Chat";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CalendarDays, Copy, ExternalLink, FilePlus2, Link2, Plus, Save, Trash2 } from "lucide-react";
import clsx from "clsx";
import { api } from "../lib/ipc";
import { eventDraftProblem, eventPhase, eventTimesProblem, eventWhen, registrationWindowProblem, seatsText, type EventPhase } from "../lib/events";
import { formFields } from "../lib/form-fields";
import type { Event, EventAppCount, EventDraft, ListMember, MiniApp } from "../lib/types";
import { useApp } from "../store/app";
import { draftOf, isEventDraftDirty, NEW_EVENT_KEY, useEvents } from "../store/events";
import { isDirty, useMiniApps } from "../store/miniApps";
import { ModalDialog } from "./ModalDialog";
import { DateTimePicker } from "./DateTimePicker";
import { keepEndAfterStart } from "../lib/date-picker";
import { errorMessage } from "../lib/errors";
import { toast } from "../store/toast";

/** Mini apps currently linked to `eventId` via One event or Guest picks (#235). */
export function linkedMiniAppsForEvent(apps: MiniApp[], eventId: string): MiniApp[] {
  return apps.filter((a) => {
    const ev = a.settings.event;
    if (!ev) return false;
    if (ev.mode === "one") return ev.eventId === eventId;
    if (ev.mode === "guest_picks") return ev.eventIds.includes(eventId);
    return false;
  });
}

const PHASES: { phase: EventPhase; label: string }[] = [
  { phase: "running", label: "Running" },
  { phase: "upcoming", label: "Upcoming" },
  { phase: "past", label: "Past" },
];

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

/** Loads all Mini Apps so Events can both suggest numeric fields and show linked forms (#235). */
function useMiniAppsIndex() {
  const [state, setState] = useState<
    { status: "loading" } | { status: "error" } | { status: "ready"; apps: MiniApp[] }
  >({ status: "loading" });
  const [version, setVersion] = useState(0);

  useEffect(() => {
    let live = true;
    const load = async () => {
      try {
        const summaries = await api.listMiniApps();
        const apps = await Promise.all(summaries.map((a) => api.getMiniApp(a.id)));
        if (live) setState({ status: "ready", apps });
      } catch {
        if (live) setState((prev) => (prev.status === "ready" ? prev : { status: "error" }));
      }
    };
    const visible = () => { if (document.visibilityState === "visible") void load(); };
    void load();
    window.addEventListener("focus", visible);
    document.addEventListener("visibilitychange", visible);
    return () => {
      live = false;
      window.removeEventListener("focus", visible);
      document.removeEventListener("visibilitychange", visible);
    };
  }, [version]);

  return { ...state, reload: () => setVersion((v) => v + 1) };
}

/** What linking `app` to `eventId` changes, said before saving (#317). */
export function linkExistingPlan(
  app: MiniApp,
  eventId: string,
  eventName: (id: string) => string,
): { settings: MiniApp["settings"]; note: string; changesOther: boolean } {
  const link = app.settings.event;
  const live = app.published ? " It's published, so its live page changes once you link it." : "";
  if (link.mode === "guest_picks") {
    const others = link.eventIds.filter((id) => id !== eventId);
    return {
      settings: { ...app.settings, event: { ...link, eventIds: [...others, eventId] } },
      note: others.length
        ? `Guests will be able to pick this event as well as ${others.length === 1 ? eventName(others[0]) : `${others.length} other events`}.${live}`
        : `Guests will pick this event on the form.${live}`,
      changesOther: false,
    };
  }
  if (link.mode === "one" && link.eventId && link.eventId !== eventId) {
    return {
      settings: { ...app.settings, event: { ...link, eventId } },
      note: `This form signs people up for ${eventName(link.eventId)} now. Linking moves it to this event; new sign-ups stop going to ${eventName(link.eventId)}.${live}`,
      changesOther: true,
    };
  }
  return {
    settings: { ...app.settings, event: { ...link, mode: "one", eventId } },
    note: `Every sign-up on this form will be for this event and take its seats.${live}`,
    changesOther: false,
  };
}

/** **Link existing form**: pick a form, see what linking changes, then save
 * it. Never creates, publishes or silently moves a form (#317). */
function LinkExistingFormDialog({
  event,
  apps,
  onClose,
  onLinked,
}: {
  event: Event;
  apps: MiniApp[];
  onClose: () => void;
  onLinked: () => void;
}) {
  const events = useEvents((s) => s.list);
  const candidates = apps.filter((a) => !linkedMiniAppsForEvent([a], event.id).length);
  const [pick, setPick] = useState(candidates[0]?.id ?? "");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const app = candidates.find((a) => a.id === pick) ?? null;
  const eventName = (id: string) => `“${events.find((e) => e.id === id)?.name ?? "another event"}”`;
  const plan = app ? linkExistingPlan(app, event.id, eventName) : null;
  const link = async () => {
    if (!app || !plan) return;
    setBusy(true);
    setProblem(null);
    try {
      await api.saveMiniApp({ id: app.id, name: app.name, slug: app.slug, fields: app.fields, settings: plan.settings });
      // The form may be open in Mini apps: show it the saved link.
      const open = useMiniApps.getState();
      if (open.currentId === app.id && !isDirty(open.draft, open.saved)) void open.open(app.id);
      toast(`Linked ${app.name} to ${event.name}`);
      onLinked();
      onClose();
    } catch (e) {
      setProblem(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <ModalDialog label="Link existing form" width={460} onClose={onClose}>
      <div className="flex flex-col gap-3 p-4" data-link-existing-form>
        <h2 className="text-[14px] font-semibold">Link an existing form to {event.name}</h2>
        {candidates.length === 0 ? (
          <p className="text-[12.5px] text-muted">Every form is already linked to this event. Create a new sign-up form instead.</p>
        ) : (
          <>
            <label className="flex flex-col gap-1 text-[12px] text-muted">
              Form
              <select className="field" value={pick} onChange={(e) => setPick(e.target.value)} data-modal-initial data-link-form-pick>
                {candidates.map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.name} · /apps/{a.slug}{a.published ? " · Published" : ""}
                  </option>
                ))}
              </select>
            </label>
            {plan && (
              <p
                className={clsx("rounded-md border px-3 py-2 text-[12.5px] leading-relaxed", plan.changesOther ? "border-[var(--warning,#d97706)] text-text" : "border-line text-muted")}
                data-link-form-note
              >
                {plan.note}
              </p>
            )}
          </>
        )}
        {problem && <p className="text-[12px] text-[var(--danger)]" role="alert">{problem}</p>}
        <div className="flex justify-end gap-2">
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          {candidates.length > 0 && (
            <button type="button" className="btn-primary" disabled={!app || busy} onClick={() => void link()} data-link-form-confirm>
              {busy ? "Linking…" : plan?.changesOther ? "Move and link" : "Link form"}
            </button>
          )}
        </div>
      </div>
    </ModalDialog>
  );
}

export function Events() {
  const { list, loaded, listError, selectedId, creatingNew, duplicatedFrom, drafts, saving, changingRegistration } = useEvents();
  const [reviewCopy, setReviewCopy] = useState(0);
  const appsIndex = useMiniAppsIndex();
  const [confirming, setConfirming] = useState(false);
  const now = Date.now();

  useEffect(() => {
    const refresh = () => { void useEvents.getState().refresh(); };
    const visible = () => { if (document.visibilityState === "visible") refresh(); };
    refresh();
    const timer = setInterval(visible, 10_000);
    window.addEventListener("focus", visible);
    document.addEventListener("visibilitychange", visible);
    return () => {
      clearInterval(timer);
      window.removeEventListener("focus", visible);
      document.removeEventListener("visibilitychange", visible);
    };
  }, []);

  const current = creatingNew ? null : (list.find((e) => e.id === selectedId) ?? null);
  const draft = creatingNew ? (drafts[NEW_EVENT_KEY] ?? null) : current ? (drafts[current.id] ?? draftOf(current)) : null;
  const dirty = isEventDraftDirty(draft, current);

  const open = (e: Event) => {
    useEvents.getState().open(e.id);
    setConfirming(false);
  };

  const duplicate = (e: Event) => {
    const pending = drafts[NEW_EVENT_KEY];
    if (pending && pending.name.trim() && !window.confirm(`Replace the unsaved new event “${pending.name}” with a copy of “${e.name}”?`)) return;
    useEvents.getState().duplicate(e.id);
    setConfirming(false);
    setReviewCopy((n) => n + 1);
  };

  const remove = async () => {
    if (!current) return;
    const ok = await useEvents.getState().remove(current.id);
    setConfirming(false);
    if (!ok) return;
  };

  return (
    <div className="inbox mini-apps flex min-h-0 min-w-0 flex-1 flex-col">
      <header data-tauri-drag-region className="inbox-head">
        <CalendarDays size={15} className="text-subtle" />
        <h1>Events</h1>
        <span className="text-muted">What people sign up for, with seats</span>
      </header>
      <div className="flex min-h-0 flex-1">
        <nav className="mini-app-list event-list" aria-label="Events">
          {/* With no events yet, the empty state's New event is the one way in (#335). */}
          {!(loaded && !listError && list.length === 0) && (
            <button
              className="btn mb-2 w-full justify-center"
              onClick={() => {
                useEvents.getState().startNew();
                setConfirming(false);
              }}
            >
              <Plus size={13} /> New event
            </button>
          )}
          {loaded && !listError && list.length > 0 && <CreateWithAI scope="event" disabled={dirty || !!saving || changingRegistration} />}
          {listError && (
            <div className="mb-2 flex flex-col gap-2 rounded border border-line px-2 py-2" role="alert">
              <p>Couldn't load events.</p>
              <button className="btn self-start" onClick={() => void useEvents.getState().refresh()}>Retry</button>
            </div>
          )}
          {PHASES.map(({ phase, label }) => {
            const group = list.filter((e) => eventPhase(e, now) === phase);
            if (!group.length) return null;
            return (
              <div key={phase} className="flex flex-col gap-px" data-phase={phase}>
                <span className="event-group">{label}</span>
                {group.map((e) => (
                  <button key={e.id} className="event-item" data-active={e.id === selectedId && !creatingNew || undefined} onClick={() => open(e)}>
                    <span className="flex min-w-0 items-center gap-1.5">
                      <span className="min-w-0 truncate font-medium text-text">{drafts[e.id]?.name || e.name}</span>
                      {drafts[e.id] && <span className="event-tag shrink-0" data-unsaved>Unsaved</span>}
                      {e.closed && <span className="event-tag shrink-0">Closed</span>}
                      {!e.closed && e.seatsLeft === 0 && <span className="event-tag shrink-0" data-full>Full</span>}
                    </span>
                    <SeatsBar event={e} />
                  </button>
                ))}
              </div>
            );
          })}
        </nav>

        {!draft ? (
          <div className="inbox-empty flex-1 overflow-y-auto">
            <CalendarDays size={22} className="text-subtle" />
            {listError ? null : loaded && list.length === 0 ? (
              <>
                <p className="font-medium">No events yet.</p>
                <p className="max-w-[440px] text-muted">
                  {/* No waitlist promise: a full event may refuse sign-ups before any record (#351). */}
                  Set dates and seats, then link a sign-up form. When the event fills, your form can stop accepting sign-ups
                  or record them as full.
                </p>
                <CreateWithAI scope="event" inline />
                <button className="btn mt-2" onClick={() => useEvents.getState().startNew()}>
                  <Plus size={13} className="mr-1" /> New event
                </button>
              </>
            ) : (
              <p className="text-muted">{loaded ? "Pick an event." : "Loading…"}</p>
            )}
          </div>
        ) : (
          <section className="min-w-0 flex-1 overflow-y-auto" aria-label={draft.name || "New event"}>
            <div className="mini-app-head flex-wrap">
              <input
                className="mini-app-name"
                aria-label="Name"
                placeholder="Event name"
                size={Math.max(12, draft.name.length + 1)}
                value={draft.name}
                onChange={(e) => useEvents.getState().edit({ name: e.target.value })}
              />
              <div className="ml-auto flex min-w-0 flex-wrap items-center gap-2">
                {current && <EditInChat kind="event" item={current} disabled={dirty || !!saving} />}
                {dirty && <span className="shrink-0 whitespace-nowrap text-[11.5px] text-muted">{draft.id ? "Unsaved changes" : "Not created yet"}</span>}
                {(!current || dirty) && (
                  <button
                    className="btn h-7 shrink-0 whitespace-nowrap"
                    disabled={!!saving || changingRegistration}
                    onClick={() => useEvents.getState().discard()}
                    title={current ? "Discard unsaved changes" : "Cancel new event"}
                  >
                    {current ? "Discard" : "Cancel"}
                  </button>
                )}
                {current && (
                  <button
                    className="btn shrink-0 whitespace-nowrap"
                    disabled={!!saving || changingRegistration}
                    onClick={() => duplicate(current)}
                    title="Copy this event's details into a new, unsaved event. Sign-ups, seats used and share links aren't copied."
                    data-duplicate-event
                  >
                    <Copy size={12} className="mr-1" /> Duplicate event
                  </button>
                )}
                {current && (
                  <button
                    className="btn shrink-0 whitespace-nowrap"
                    disabled={!!saving || changingRegistration}
                    onClick={() => void useEvents.getState().setRegistration(current.id, !current.closed)}
                    title={current.closed ? "Take sign-ups again" : "Take no more seats, whatever the dates"}
                  >
                    {current.closed ? "Reopen" : "Close registration"}
                  </button>
                )}
                <button
                  className="btn-primary h-7 shrink-0 whitespace-nowrap"
                  onClick={() => void useEvents.getState().save()}
                  disabled={!dirty || !!saving || changingRegistration || !!eventDraftProblem(draft)}
                  title={eventDraftProblem(draft) ?? undefined}
                  data-event-save
                >
                  <Save size={12} className="mr-1.5" />
                  {saving === (draft.id ?? NEW_EVENT_KEY) ? "Saving…" : draft.id ? "Save" : "Create"}
                </button>
                {current &&
                  (confirming ? (
                    <span className="flex shrink-0 items-center gap-1">
                      <button className="btn-danger h-7" disabled={!!saving || changingRegistration} onClick={() => void remove()}>
                        Delete
                      </button>
                      <button className="btn h-7" onClick={() => setConfirming(false)}>
                        Keep
                      </button>
                    </span>
                  ) : (
                    <button
                      className="btn shrink-0"
                      onClick={() => setConfirming(true)}
                      title={current.records ? "An event with records can't be deleted; close it instead" : "Delete this event"}
                      disabled={current.records > 0 || !!saving || changingRegistration}
                    >
                      <Trash2 size={12} />
                    </button>
                  ))}
              </div>
            </div>
            {current && (
              <EventSummary
                key={current.id}
                event={current}
                appsState={appsIndex}
                onLinked={() => {
                  appsIndex.reload();
                  void useEvents.getState().refresh();
                  void useMiniApps.getState().refresh();
                }}
                onCreateForm={() => {
                  useMiniApps.getState().openGalleryForEvent(current.id);
                  useApp.getState().setMiniApps(true);
                }}
                onOpenApp={async (appId) => {
                  const opened = await useMiniApps.getState().open(appId);
                  if (opened) useApp.getState().setMiniApps(true);
                }}
              />
            )}
            {current && <WaitlistView event={current} onChanged={() => void useEvents.getState().refresh()} />}
            {creatingNew && duplicatedFrom && <DuplicateNoteView source={duplicatedFrom.name} />}
            <EventEditor reviewRequest={creatingNew && duplicatedFrom ? reviewCopy : 0} draft={draft} apps={appsIndex.status === "ready" ? appsIndex.apps : []} onChange={(next) => useEvents.getState().edit(next)} />
          </section>
        )}
      </div>
    </div>
  );
}

/** **When full, add to**, **Strict order** and **Also offer seats on**
 * (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4). */
function WaitlistSettings({ draft, onChange }: { draft: EventDraft; onChange: (patch: Partial<EventDraft>) => void }) {
  const [lists, setLists] = useState<{ id: string; name: string; ordered: boolean; members: number }[] | null>(null);
  const events = useEvents((s) => s.list);
  const load = () => api.listLists().then(setLists, () => setLists([]));
  useEffect(() => {
    void load();
  }, []);
  const ordered = (lists ?? []).filter((l) => l.ordered);
  const others = events.filter((e) => e.id !== draft.id);
  const carry = draft.carryOver ?? [];
  const makeList = async () => {
    try {
      const l = await api.saveList(null, `${draft.name.trim() || "Event"} waitlist`, true);
      await load();
      onChange({ overflowList: l.id });
    } catch (e) {
      toast(String(e));
    }
  };
  return (
    <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3" data-waitlist-settings>
      <legend className="px-1 text-[11.5px] font-medium text-muted">Waitlist</legend>
      <div className="flex flex-wrap items-end gap-2">
        <Labeled label="When full, add to">
          <select
            className="field w-[300px]"
            aria-label="When full, add to"
            value={draft.overflowList ?? ""}
            onChange={(e) => onChange({ overflowList: e.target.value || null })}
          >
            <option value="">No waitlist</option>
            {ordered.map((l) => (
              <option key={l.id} value={l.id}>{l.name}</option>
            ))}
            {draft.overflowList && lists && !ordered.some((l) => l.id === draft.overflowList) && (
              <option value={draft.overflowList}>A list that's gone or not ordered</option>
            )}
          </select>
        </Labeled>
        {!draft.overflowList && (
          <button type="button" className="btn h-8" onClick={() => void makeList()}>
            <Plus size={12} className="mr-1" /> New waitlist
          </button>
        )}
      </div>
      <p className="text-[11px] text-subtle">
        {draft.overflowList
          ? "Sign-ups past the seats left join this ordered list and move up, in order, when a seat frees. It replaces linked forms' When the event is full."
          : "Without one, linked forms decide: show “Event full” and keep the attempt, or refuse it."}
      </p>
      {draft.overflowList && (
        <>
          <label className="flex items-start gap-2 text-[12.5px]">
            <input type="checkbox" className="mt-[3px]" checked={draft.strictOrder} onChange={(e) => onChange({ strictOrder: e.target.checked })} />
            <span className="flex flex-col gap-0.5">
              <span className="font-medium">Strict order</span>
              <span className="text-[11px] text-subtle">Never skip someone whose party doesn't fit the seats that freed; wait until it does.</span>
            </span>
          </label>
          {others.length > 0 && (
            <div className="flex flex-col gap-1" role="group" aria-label="Also offer seats on">
              <span className="text-[11.5px] font-medium text-muted">Also offer seats on</span>
              {others.map((e) => {
                const at = carry.indexOf(e.id);
                return (
                  <label key={e.id} className="flex items-center gap-2 text-[12.5px]">
                    <input
                      type="checkbox"
                      checked={at >= 0}
                      onChange={(x) => onChange({ carryOver: x.target.checked ? [...carry, e.id] : carry.filter((id) => id !== e.id) })}
                    />
                    <span className="font-medium">{e.name}</span>
                    <span className="text-subtle">{eventWhen(e).split(" – ")[0]}</span>
                    {at >= 0 && <span className="event-tag ml-auto">{at + 1}</span>}
                  </label>
                );
              })}
              <span className="text-[11px] text-subtle">
                When a seat frees on one of these and its own waitlist has nobody who fits, this waitlist's first in line moves there,
                keeping their confirmation number.
              </span>
            </div>
          )}
        </>
      )}
    </fieldset>
  );
}

/** "5 reserved for VIP · 3 used", or that they've been released (Phase 5). */
function ReservedLine({ event: e }: { event: Event }) {
  const [name, setName] = useState<string | null>(null);
  useEffect(() => {
    api.listLists().then((l) => setName(l.find((x) => x.id === e.priorityList)?.name ?? null), () => setName(null));
  }, [e.priorityList]);
  return (
    <span className="mt-1 text-[11.5px] text-[var(--accent)]" data-reserved>
      {e.reserving
        ? `${e.reservedSeats} reserved for ${name ?? "a list"} · ${e.reservedUsed} used${e.reserveUntil ? ` · until ${e.reserveUntil.replace("T", " ")}` : ""}`
        : `${e.reservedSeats} seats were reserved for ${name ?? "a list"}; now open to everyone`}
    </span>
  );
}

/** **Reserve seats for** a list's members until a time (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 5). */
function ReservedSettings({ draft, onChange }: { draft: EventDraft; onChange: (patch: Partial<EventDraft>) => void }) {
  const [lists, setLists] = useState<{ id: string; name: string; members: number }[] | null>(null);
  useEffect(() => {
    api.listLists().then(setLists, () => setLists([]));
  }, []);
  return (
    <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3" data-reserved-settings>
      <legend className="px-1 text-[11.5px] font-medium text-muted">Reserved seats</legend>
      <div className="flex flex-wrap items-end gap-3">
        <Labeled label="Reserve seats for">
          <select
            className="field w-[240px]"
            aria-label="Reserve seats for"
            value={draft.priorityList ?? ""}
            onChange={(e) => onChange({ priorityList: e.target.value || null, reservedSeats: e.target.value ? Math.max(1, draft.reservedSeats) : 0 })}
          >
            <option value="">Nobody</option>
            {lists?.map((l) => (
              <option key={l.id} value={l.id}>{l.name} ({l.members})</option>
            ))}
          </select>
        </Labeled>
        {draft.priorityList && (
          <>
            <Labeled label="Seats">
              <input
                className="field w-[90px]"
                type="number"
                min={1}
                aria-label="Reserved seats"
                value={draft.reservedSeats}
                onChange={(e) => onChange({ reservedSeats: Math.max(0, Math.floor(Number(e.target.value) || 0)) })}
              />
            </Labeled>
            <Labeled label="Until">
              <input
                className="field w-[210px]"
                type="datetime-local"
                aria-label="Reserved until"
                value={draft.reserveUntil ?? ""}
                onChange={(e) => onChange({ reserveUntil: e.target.value || null })}
              />
            </Labeled>
          </>
        )}
      </div>
      <p className="text-[11px] text-subtle">
        {draft.priorityList
          ? "The list's members take these seats first; everyone else sees only the rest. At the time set (or when registration closes) unused ones go to everyone, and the waitlist moves up into them. Members waiting on the waitlist go first."
          : "Hold some seats back for a list's members, such as VIPs, until a time you set."}
      </p>
    </fieldset>
  );
}

/** **Waitlist (N)**: who's waiting, in order, with **Promote**. */
function WaitlistView({ event, onChanged }: { event: Event; onChanged: () => void }) {
  const [members, setMembers] = useState<ListMember[] | null>(null);
  const load = useCallback(() => api.eventWaitlist(event.id).then(setMembers, () => setMembers([])), [event.id]);
  useEffect(() => {
    void load();
  }, [load, event.seatsTaken, event.waitlisted]);
  if (!event.overflowList && !event.waitlisted) return null;
  const promote = async (m: ListMember) => {
    try {
      await api.promoteFromWaitlist(event.id, m.person.id);
      toast(`Promoted ${m.person.name || m.person.customerId}`);
      await load();
      onChanged();
    } catch (e) {
      toast(String(e));
    }
  };
  return (
    <section className="event-waitlist flex flex-col gap-2 rounded-lg border border-line p-3" aria-label="Waitlist" data-event-waitlist>
      <h3 className="text-[13px] font-semibold">
        Waitlist ({members?.length ?? event.waitlisted})
        <span className="ml-2 text-[11.5px] font-normal text-subtle">
          {event.seatsLeft == null ? "No limit" : `${event.seatsLeft} ${event.seatsLeft === 1 ? "seat" : "seats"} left`}
          {event.strictOrder ? " · strict order" : ""}
        </span>
      </h3>
      {members?.length === 0 ? (
        <p className="text-[12.5px] text-muted">Nobody's waiting.</p>
      ) : (
        <div className="data-table-wrap">
          <table className="data-table" aria-label="Waiting">
            <thead>
              <tr>
                <th>#</th>
                <th>Customer ID</th>
                <th>Name</th>
                <th>Email</th>
                <th>Since</th>
                <th aria-label="Actions" />
              </tr>
            </thead>
            <tbody>
              {members?.map((m) => (
                <tr key={m.person.id}>
                  <td className="tabular-nums">{m.position}</td>
                  <td className="tabular-nums">{m.person.customerId}</td>
                  <td>{m.person.name || "—"}</td>
                  <td>{m.person.email ?? "—"}</td>
                  <td>{new Date(m.addedAt).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })}</td>
                  <td className="text-right">
                    <button className="btn h-7" onClick={() => void promote(m)} aria-label={`Promote ${m.person.name || m.person.customerId}`}>
                      Promote
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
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
          {e.waitlisted > 0 && ` · ${e.waitlisted} waiting`}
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

export function EventLinkedFormsView({
  appsState,
  linkedApps,
  counts = "loading",
  onCreateForm,
  onOpenApp,
  onLinkExisting,
}: {
  appsState: "loading" | "error" | "ready";
  linkedApps: MiniApp[];
  /** Records per form that filled its seats; forms no longer linked keep their row (#337). */
  counts?: "loading" | "error" | EventAppCount[];
  onCreateForm: () => void;
  onOpenApp: (appId: string) => void;
  /** Absent when there's no other form to link (#317). */
  onLinkExisting?: () => void;
}) {
  const linkExisting = onLinkExisting && (
    <button type="button" className="btn h-7 shrink-0 whitespace-nowrap" onClick={onLinkExisting} data-link-existing-form-open>
      <Link2 size={12} className="mr-1" />
      Link existing form
    </button>
  );
  const counted = Array.isArray(counts) ? counts : [];
  // Forms that took sign-ups here but aren't linked now (unlinked or deleted).
  const formerly = counted.filter((c) => !linkedApps.some((a) => a.id === c.appId));
  const cells = (appId: string) => {
    if (!Array.isArray(counts)) {
      const text = counts === "error" ? "–" : "…";
      return [0, 1, 2, 3, 4].map((i) => <td key={i} className="text-subtle">{text}</td>);
    }
    const c = counted.find((x) => x.appId === appId);
    return [c?.records, c?.confirmed, c?.seats, c?.noSeats, c?.closed].map((n, i) => <td key={i}>{n ?? 0}</td>);
  };
  return (
    <div className="flex w-full flex-wrap items-center gap-2 border-t border-line pt-2.5 text-[12px]" data-event-forms>
      {appsState === "loading" ? (
        <span className="text-muted">Checking linked sign-up forms…</span>
      ) : appsState === "error" ? (
        <span className="text-muted">Couldn't check linked sign-up forms.</span>
      ) : linkedApps.length === 0 && formerly.length === 0 ? (
        <>
          <span className="text-muted">No sign-up form is linked to this event yet. Link a form you have or create one to share a guest link.</span>
          <span className="ml-auto" />
          {linkExisting}
          <button
            type="button"
            className="btn-primary h-7 shrink-0 whitespace-nowrap"
            onClick={onCreateForm}
            data-create-signup-form
          >
            <FilePlus2 size={12} className="mr-1.5" />
            Create sign-up form
          </button>
        </>
      ) : (
        <div className="flex w-full flex-col gap-1.5">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[11px] text-subtle">
              {linkedApps.length === 0
                ? "No sign-up form is linked now"
                : `Linked sign-up ${linkedApps.length === 1 ? "form" : "forms"}`}
            </span>
            <span className="ml-auto" />
            {linkExisting}
            <button
              type="button"
              className="btn h-7 shrink-0 whitespace-nowrap"
              onClick={onCreateForm}
              data-create-signup-form
            >
              <FilePlus2 size={12} className="mr-1" />
              Create sign-up form
            </button>
          </div>
          <table className="event-apps w-full" aria-label="Sign-up forms and the seats they filled" data-event-apps>
            <thead>
              <tr>
                <th>Form</th>
                <th>Records</th>
                <th>Got a seat</th>
                <th>Seats</th>
                <th>Arrived full</th>
                <th>Arrived closed</th>
              </tr>
            </thead>
            <tbody>
              {linkedApps.map((app) => (
                <tr key={app.id} data-event-form-row={app.id}>
                  <td>
                    <button
                      type="button"
                      className="event-form-open"
                      onClick={() => onOpenApp(app.id)}
                      data-open-linked-form={app.id}
                    >
                      <ExternalLink size={11} className="shrink-0 text-subtle" />
                      <span className="truncate font-medium">{app.name}</span>
                      <span className="event-tag shrink-0">{app.published ? "Published" : "Draft"}</span>
                    </button>
                  </td>
                  {cells(app.id)}
                </tr>
              ))}
              {formerly.map((c) => (
                <tr key={c.appId} data-event-form-row={c.appId} data-former-form>
                  <td>
                    <span className="flex items-center gap-1.5">
                      <span className="truncate text-muted">{c.appName || "Deleted mini app"}</span>
                      <span className="event-tag shrink-0">{c.appName ? "Not linked" : "Deleted"}</span>
                    </span>
                  </td>
                  {cells(c.appId)}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

/** Where its seats stand, and whether it takes sign-ups now. */
export function EventSummary({
  event: e,
  appsState,
  onCreateForm,
  onOpenApp,
  onLinked,
}: {
  event: Event;
  appsState: { status: "loading" } | { status: "error" } | { status: "ready"; apps: MiniApp[] };
  onCreateForm: () => void;
  onOpenApp: (appId: string) => void;
  onLinked?: () => void;
}) {
  const [linking, setLinking] = useState(false);
  // Its records per mini app: every form that fills its seats.
  const [counts, setCounts] = useState<
    { status: "loading" | "error" } | { status: "ready"; apps: EventAppCount[] }
  >({ status: "loading" });
  const [request, retry] = useState(0);
  useEffect(() => {
    let live = true;
    setCounts({ status: "loading" });
    api.eventApps(e.id).then(
      (apps) => { if (live) setCounts({ status: "ready", apps }); },
      () => { if (live) setCounts({ status: "error" }); },
    );
    return () => { live = false; };
  }, [e.id, e.records, e.seatsTaken, request]);
  const apps = counts.status === "ready" ? counts.apps : null;
  const linkedApps = useMemo(
    () => (appsState.status === "ready" ? linkedMiniAppsForEvent(appsState.apps, e.id) : []),
    [appsState, e.id],
  );
  const over = e.quota != null && e.seatsTaken > e.quota;
  const state = e.closed ? "Closed by hand" : e.open ? "Taking sign-ups" : Date.now() < (e.opensAt ?? 0) ? "Registration not open yet" : "Registration closed";
  // With no seats left, Full is the headline; whether the form still takes
  // (and records) attempts is a secondary detail (#273).
  const full = e.seatsLeft === 0;
  return (
    <div className="event-summary" data-event-summary>
      {full && (
        <div className="event-full-status" role="status" data-event-full>
          <span className="event-full-pill">Full · 0 seats left</span>
          <span className="text-[12px] text-muted">
            {!e.open
              ? "Every seat is taken."
              : e.overflowList
                ? "New sign-ups join the waitlist and move up, in order, when a seat frees."
                : "New sign-ups are recorded as full and don't get a seat."}
          </span>
        </div>
      )}
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Seats</span>
        <span className="text-[15px] font-semibold tabular-nums">{seatsText(e)}</span>
        {e.quota != null && (
          <span className="seats-track mt-1 w-[220px]">
            <span className={clsx("seats-fill", e.seatsTaken >= e.quota && "is-full")} style={{ width: `${Math.min(100, (e.seatsTaken / Math.max(1, e.quota)) * 100)}%` }} />
          </span>
        )}
        {e.priorityList && e.reservedSeats > 0 && <ReservedLine event={e} />}
      </div>
      {/* Full already says 0 seats left (#346). */}
      {!full && (
        <div className="flex flex-col gap-0.5" data-seats-left>
          <span className="text-[11px] text-subtle">Left</span>
          <span className="text-[15px] font-semibold tabular-nums">{e.seatsLeft == null ? "No limit" : e.seatsLeft}</span>
        </div>
      )}
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Records</span>
        <span className="text-[15px] font-semibold tabular-nums">{e.records}</span>
      </div>
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Registration</span>
        <span className={clsx("event-state", full ? "is-secondary" : e.open ? "is-open" : "is-closed")} data-registration-state>{state}</span>
      </div>
      {/* With no form linked, the linked-forms section below says so and offers the next step (#363). */}
      {!(appsState.status === "ready" && linkedApps.length === 0) && (
        <div className="flex flex-col gap-0.5">
          <span className="text-[11px] text-subtle">Sign-up form</span>
          {appsState.status === "loading" ? (
            <span className="text-[13px] text-muted">Checking…</span>
          ) : appsState.status === "error" ? (
            <span className="text-[13px] text-muted">Unavailable</span>
          ) : (
            <span className="event-state is-open" data-linked-form-count>
              {linkedApps.length} {linkedApps.length === 1 ? "form" : "forms"} linked
            </span>
          )}
        </div>
      )}
      <div className="flex flex-col gap-0.5">
        <span className="text-[11px] text-subtle">Arrived full or closed</span>
        <span className="text-[15px] font-semibold tabular-nums" data-turned-away>
          {apps ? apps.reduce((n, a) => n + a.noSeats + a.closed, 0) : counts.status === "error" ? "Unavailable" : "…"}
        </span>
      </div>
      <EventLinkedFormsView
        appsState={appsState.status}
        linkedApps={linkedApps}
        counts={apps ?? (counts.status === "error" ? "error" : "loading")}
        onCreateForm={onCreateForm}
        onOpenApp={onOpenApp}
        onLinkExisting={appsState.status === "ready" && appsState.apps.length > linkedApps.length ? () => setLinking(true) : undefined}
      />
      {linking && appsState.status === "ready" && (
        <LinkExistingFormDialog event={e} apps={appsState.apps} onClose={() => setLinking(false)} onLinked={() => onLinked?.()} />
      )}
      {counts.status === "error" && (
        <div className="flex w-full flex-wrap items-center gap-2" role="alert">
          <span>Couldn't load counts by Mini App.</span>
          <button className="btn" onClick={() => retry((n) => n + 1)}>Retry</button>
        </div>
      )}
      {over && <p className="w-full text-[11.5px] text-[var(--warn)]">Over quota: the quota is below the seats already taken, so it takes no more.</p>}
    </div>
  );
}

function Labeled({
  label,
  hint,
  children,
  className,
  picker = false,
}: {
  label: string;
  hint?: string;
  children: React.ReactNode;
  className?: string;
  /** A date picker names its own text box; a <label> around its calendar would pull clicks to that box (#347). */
  picker?: boolean;
}) {
  const Tag = picker ? "div" : "label";
  return (
    <Tag className={clsx("flex flex-col gap-1", className)}>
      <span className="text-[11.5px] font-medium text-muted" aria-hidden={picker || undefined}>
        {label}
      </span>
      {children}
      {hint && <span className="text-[11px] text-subtle">{hint}</span>}
    </Tag>
  );
}

/** Says what Duplicate event copied, and what's left to review (#261). */
export function DuplicateNoteView({ source }: { source: string }) {
  return (
    <p className="mx-4 mt-3 max-w-[640px] rounded-lg border border-line bg-surface px-3 py-2 text-[12px] text-muted" role="status" data-duplicate-note>
      Copied from <span className="font-medium text-text">{source}</span>. Review the dates and registration below, then choose
      Create. Sign-ups, seats used and share links weren't copied, and the original event is unchanged.
    </p>
  );
}

/** `2027-01-12T19:00` as `12 Jan 2027, 19:00`, the way the editor talks about a typed time. */
function typedTime(text: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})(?:T(\d{2}):(\d{2}))?/.exec(text.trim());
  if (!m) return text;
  const month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][Number(m[2]) - 1] ?? m[2];
  return `${Number(m[3])} ${month} ${m[1]}${m[4] ? `, ${m[4]}:${m[5]}` : ""}`;
}

/** The registration window in one line, and what's wrong with a custom one (#281). */
export function signupTiming(opens: string | null, closes: string | null): { custom: boolean; summary: string; problem: string | null } {
  const o = opens?.trim() || null;
  const c = closes?.trim() || null;
  const summary = `Opens ${o ? typedTime(o) : "now"} · closes ${c ? typedTime(c) : "when the event starts"}`;
  const problem = registrationWindowProblem(o, c);
  return { custom: !!(o || c), summary, problem };
}

/** Registration timing: the default as one line, with custom Opens/Closes
 * behind **Set custom sign-up times** (#281). Set times and problems show
 * without another click. */
export function RegistrationTimingView({
  opens,
  closes,
  expanded,
  onExpand,
  onUseDefault,
  onChange,
  timeZone,
}: {
  opens: string | null;
  closes: string | null;
  /** The event's zone, shown in the calendar (#347). */
  timeZone?: string;
  expanded: boolean;
  onExpand: () => void;
  onUseDefault: () => void;
  onChange: (patch: { opens?: string | null; closes?: string | null }) => void;
}) {
  const timing = signupTiming(opens, closes);
  return (
    <div className="flex flex-col gap-2" data-signup-timing={expanded ? "custom" : "default"}>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className="text-[12.5px] font-medium" data-signup-timing-summary>
          {timing.summary}
        </span>
        {expanded ? (
          <button type="button" className="text-[12px] text-accent hover:underline" onClick={onUseDefault} data-signup-timing-default>
            Use default timing
          </button>
        ) : (
          <button type="button" className="text-[12px] text-accent hover:underline" onClick={onExpand} data-signup-timing-custom>
            Set custom sign-up times
          </button>
        )}
      </div>
      {expanded && (
        <div className="flex flex-wrap gap-3">
          <Labeled picker label="Opens" hint="Empty: right away.">
            <DateTimePicker
              className="w-[220px]"
              label="Opens"
              mode="datetime"
              clearable
              placeholder="Right away"
              value={opens ?? ""}
              limits={{ max: closes, maxExclusive: true }}
              range={{ start: opens, end: closes }}
              timeZone={timeZone}
              invalid={!!timing.problem}
              onChange={(v) => onChange({ opens: v || null })}
            />
          </Labeled>
          <span className="mt-[30px] text-subtle" aria-hidden>
            →
          </span>
          <Labeled picker label="Closes" hint="Empty: when the event starts.">
            <DateTimePicker
              className="w-[220px]"
              label="Closes"
              mode="datetime"
              clearable
              placeholder="When the event starts"
              value={closes ?? ""}
              limits={{ min: opens, minExclusive: true }}
              range={{ start: opens, end: closes }}
              timeZone={timeZone}
              invalid={!!timing.problem}
              defaultTime="18:00"
              onChange={(v) => onChange({ closes: v || null })}
            />
          </Labeled>
        </div>
      )}
      {timing.problem && (
        <p className="text-[11.5px] text-[var(--danger)]" role="alert" data-signup-timing-problem>
          {timing.problem}
        </p>
      )}
    </div>
  );
}

function EventEditor({ draft, apps, onChange, reviewRequest = 0 }: { draft: EventDraft; apps: MiniApp[]; onChange: (d: EventDraft) => void; reviewRequest?: number }) {
  const when = useRef<HTMLFieldSetElement>(null);
  useEffect(() => {
    if (!reviewRequest) return;
    when.current?.scrollIntoView({ block: "start" });
    when.current?.querySelector<HTMLInputElement>("input")?.focus();
  }, [reviewRequest]);
  const set = (patch: Partial<EventDraft>) => onChange({ ...draft, ...patch });
  const numberFields = useMemo(() => {
    const seen = new Map<string, string>();
    for (const a of apps) {
      for (const f of formFields(a.fields)) {
        if (f.type === "number" && !seen.has(f.name)) seen.set(f.name, f.label);
      }
    }
    return [...seen].map(([key, label]) => ({ key, label }));
  }, [apps]);
  const zoneList = useMemo(timeZones, []);
  const seatsBy = draft.seatsBy ?? "";
  // Sign-up timing shows as one line until custom times are wanted; an
  // event that already has them shows them straight away (#281).
  const hasCustomTiming = !!(draft.opens || draft.closes);
  const timesProblem = eventTimesProblem(draft);
  const [customTiming, setCustomTiming] = useState(hasCustomTiming);
  useEffect(() => setCustomTiming(hasCustomTiming), [draft.id]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (hasCustomTiming) setCustomTiming(true);
  }, [hasCustomTiming]);
  return (
    <div className="mini-app-pane flex max-w-[640px] flex-col gap-4">
      <Labeled label="Description" hint="Optional. Shown with the event on the form.">
        <textarea className="field py-1.5" rows={2} value={draft.description} onChange={(e) => set({ description: e.target.value })} />
      </Labeled>
      <Labeled label="Location" hint="Optional.">
        <input className="field" value={draft.location} onChange={(e) => set({ location: e.target.value })} />
      </Labeled>

      <fieldset ref={when} className="flex flex-col gap-3 rounded-lg border border-line p-3" data-event-when>
        <legend className="px-1 text-[11.5px] font-medium text-muted">When</legend>
        <div className="flex flex-wrap items-start gap-3">
          <Labeled picker label="Starts">
            <DateTimePicker
              className="w-[220px]"
              label="Starts"
              mode={draft.allDay ? "date" : "datetime"}
              value={draft.starts}
              range={{ start: draft.starts, end: draft.ends }}
              timeZone={draft.timeZone}
              defaultTime="19:00"
              onChange={(starts) => set({ starts, ends: keepEndAfterStart(draft.starts, starts, draft.ends, draft.allDay) })}
            />
          </Labeled>
          <span className="mt-[30px] text-subtle" aria-hidden>
            →
          </span>
          <Labeled picker label="Ends">
            <DateTimePicker
              className="w-[220px]"
              label="Ends"
              mode={draft.allDay ? "date" : "datetime"}
              value={draft.ends}
              limits={{ min: draft.starts || null, minExclusive: !draft.allDay }}
              range={{ start: draft.starts, end: draft.ends }}
              timeZone={draft.timeZone}
              invalid={!!timesProblem}
              defaultTime="23:00"
              onChange={(ends) => set({ ends })}
            />
          </Labeled>
          <label className="mt-[26px] flex h-8 items-center gap-2 text-[12px]">
            <button type="button" role="switch" aria-checked={draft.allDay} className="switch" onClick={() => useEvents.getState().setAllDay(!draft.allDay)}>
              <span />
            </button>
            All day
          </label>
        </div>
        {timesProblem && (
          <p className="-mt-1 text-[11.5px] text-[var(--danger)]" role="alert" data-event-times-problem>
            {timesProblem}
          </p>
        )}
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
          <Labeled label="Total seats">
            <input
              className="field w-[120px]"
              type="number"
              min={0}
              aria-label="Total seats"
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
              onClick={() => useEvents.getState().setNoLimit(draft.quota != null)}
            >
              <span />
            </button>
            No limit
          </label>
          <Labeled label="Seats used per sign-up">
            <select
              className="field w-[240px]"
              value={numberFields.some((f) => f.key === seatsBy) || !seatsBy ? seatsBy : "__other"}
              onChange={(e) => set({ seatsBy: e.target.value === "__other" ? seatsBy || "guests" : e.target.value || null })}
            >
              <option value="">One seat per sign-up</option>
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
          Counted by a number field, an RSVP for 3 guests takes 3 seats. A sign-up from a form without that field takes one.
        </p>
      </fieldset>

      <WaitlistSettings draft={draft} onChange={set} />
      {draft.quota != null && <ReservedSettings draft={draft} onChange={set} />}

      <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3">
        <legend className="px-1 text-[11.5px] font-medium text-muted">Registration</legend>
        <RegistrationTimingView
          opens={draft.opens}
          closes={draft.closes}
          expanded={customTiming}
          onExpand={() => setCustomTiming(true)}
          onUseDefault={() => {
            set({ opens: null, closes: null });
            setCustomTiming(false);
          }}
          onChange={set}
          timeZone={draft.timeZone}
        />
        <div className="flex flex-wrap gap-3">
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
