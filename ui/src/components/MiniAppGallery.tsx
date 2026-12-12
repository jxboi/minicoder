// **New mini app** (docs/MINI-APPS-PLAN.md, Phase 2): a gallery of
// **Blank**, the built-in templates and the user's own (**Yours**), with a
// preview of the picked one. A template linked to events asks which ones,
// since events belong to the user, not the template. **Event sign-up** can
// also make its event here, from a date and seats, so a one-off sign-up
// starts and ends in this dialog (#392). Yours can be renamed or deleted here.
import { useEffect, useMemo, useRef, useState } from "react";
import { Check, FilePlus2, LayoutTemplate, Pencil, Trash2, X } from "lucide-react";
import clsx from "clsx";
import { api } from "../lib/ipc";
import { formFields, initialValue } from "../lib/form-fields";
import {
  EVENT_SEARCH_AT,
  blankOneOffEvent,
  eventChoiceLabel,
  eventMatches,
  eventWhen,
  oneOffEventDraft,
  pickOptions,
  seatsText,
  type OneOffEvent,
} from "../lib/events";
import { errorMessage } from "../lib/errors";
import { BUILTIN_TEMPLATES, templateSettings } from "../lib/mini-app-templates";
import { asFields, isEventField } from "../lib/builder";
import type { Event, JsonValue, MiniAppSettings, MiniAppTemplate } from "../lib/types";
import { FieldInput } from "../preview/InputForm";
import { EventPicker } from "./MiniAppEventPicker";
import { ModalDialog } from "./ModalDialog";
import { DEFAULT_SETTINGS, useMiniApps } from "../store/miniApps";
import { useEvents } from "../store/events";
import { toast } from "../store/toast";

interface Choice {
  id: string;
  name: string;
  description: string;
  fields: JsonValue[];
  settings: MiniAppSettings;
  /** One of the user's own. */
  yours?: MiniAppTemplate;
}

const BLANK: Choice = { id: "blank", name: "Blank", description: "Start with no fields and build the form yourself.", fields: [], settings: DEFAULT_SETTINGS };
const BUILTIN: Choice[] = BUILTIN_TEMPLATES.map((t) => ({ ...t, settings: templateSettings(t.settings) }));

/** Opened from a saved event, the form starts named after it (#402). The
 * name stays editable; from the general gallery the template's name is kept. */
export function galleryDefaultName(
  typed: string | null,
  fromEventId: string | null,
  events: { id: string; name: string }[],
): string | null {
  if (typed != null || !fromEventId) return typed;
  return events.find((e) => e.id === fromEventId)?.name.trim() || null;
}

/** Selecting the already-picked template keeps any custom name typed so far (#179). */
export function pickGalleryTemplate(
  currentId: string,
  nextId: string,
  currentName: string | null,
): { picked: string; name: string | null } {
  if (nextId === currentId) return { picked: currentId, name: currentName };
  return { picked: nextId, name: null };
}

export function MiniAppGallery({
  onClose,
  initialPicked = "rsvp",
  initialEventId = null,
}: {
  onClose: () => void;
  initialPicked?: string;
  initialEventId?: string | null;
}) {
  const [yours, setYours] = useState<MiniAppTemplate[]>([]);
  const [picked, setPicked] = useState(initialPicked);
  const [name, setName] = useState<string | null>(null);
  const [eventIds, setEventIds] = useState<string[]>(() => (initialEventId ? [initialEventId] : []));
  const [eventId, setEventId] = useState<string | null>(initialEventId);
  const [eventError, setEventError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The event made here for a one-off sign-up (#392). With no events yet it
  // is the only way, so the view shows it whatever `makingEvent` says.
  const [makingEvent, setMakingEvent] = useState(false);
  const [newEvent, setNewEvent] = useState<OneOffEvent>(() => blankOneOffEvent());
  const events = useEvents((s) => s.list);
  const eventSelectRef = useRef<HTMLSelectElement | null>(null);

  const reload = () =>
    api
      .listMiniAppTemplates()
      .then((l) => setYours(l.yours))
      .catch((e) => toast(`Couldn't load your templates: ${e}`));
  useEffect(() => {
    void reload();
    void useEvents.getState().refresh();
  }, []);

  const shownName = galleryDefaultName(name, initialEventId, events);

  const pick = (id: string) => {
    const next = pickGalleryTemplate(picked, id, name);
    setPicked(next.picked);
    setName(next.name);
    setEventError(null);
  };

  const create = async (choice: Choice) => {
    const mode = choice.settings.event?.mode ?? "none";
    const appName = (shownName ?? choice.name).trim() || choice.name;
    const inline = mode === "one" && (makingEvent || events.length === 0);
    let linked = eventId;
    if (inline) {
      const made = oneOffEventDraft(appName, newEvent);
      if (made.error != null) {
        setEventError(made.error);
        return;
      }
      setEventError(null);
      setBusy(true);
      try {
        const saved = await api.saveEvent(made.draft);
        linked = saved.id;
        // A retry after the form fails reuses this event, not a second one.
        setEventId(saved.id);
        setMakingEvent(false);
        void useEvents.getState().refresh();
      } catch (e) {
        setBusy(false);
        setEventError(`Couldn't save the event: ${errorMessage(e)}`);
        return;
      }
    } else if (mode === "one" && !eventId) {
      setEventError("Pick an event before creating this form.");
      eventSelectRef.current?.focus();
      return;
    }
    setEventError(null);
    setBusy(true);
    const settings: MiniAppSettings = {
      ...choice.settings,
      event: { ...choice.settings.event, eventIds: mode === "guest_picks" ? eventIds : [], eventId: mode === "one" ? linked : null },
    };
    // A sign-up made in one go opens on Share, where it is tried and published (#392).
    const ok = await useMiniApps
      .getState()
      .create({ name: appName, fields: choice.fields, settings }, inline ? { tab: "share" } : undefined);
    setBusy(false);
    if (ok) onClose();
  };

  return (
    <MiniAppGalleryView
      yours={yours}
      events={events}
      picked={picked}
      name={shownName}
      eventIds={eventIds}
      eventId={eventId}
      eventError={eventError}
      eventSelectRef={eventSelectRef}
      busy={busy}
      onClose={onClose}
      onPick={pick}
      onNameChange={setName}
      onToggleEvent={(id, checked) =>
        setEventIds((ids) => (checked ? [...ids.filter((i) => i !== id), id] : ids.filter((i) => i !== id)))
      }
      onEventChange={(id) => {
        setEventId(id);
        setEventError(null);
      }}
      makingEvent={makingEvent}
      newEvent={newEvent}
      onMakeEvent={(on) => {
        setMakingEvent(on);
        setEventError(null);
      }}
      onNewEventChange={(patch) => {
        setNewEvent((e) => ({ ...e, ...patch }));
        setMakingEvent(true);
        setEventError(null);
      }}
      onCreate={(choice) => void create(choice)}
      onRenameTemplate={async (id, nextName) => {
        try {
          await api.renameMiniAppTemplate(id, nextName);
          await reload();
        } catch (e) {
          toast(`Couldn't rename: ${e}`);
        }
      }}
      onDeleteTemplate={async (id, choiceId) => {
        try {
          await api.deleteMiniAppTemplate(id);
          if (picked === choiceId) pick("rsvp");
          await reload();
        } catch (e) {
          toast(`Couldn't delete: ${e}`);
        }
      }}
    />
  );
}

export function MiniAppGalleryView({
  yours,
  events,
  picked,
  name,
  eventIds,
  eventId,
  eventError,
  eventSelectRef,
  busy,
  onClose,
  onPick,
  onNameChange,
  onToggleEvent,
  onEventChange,
  makingEvent = false,
  newEvent,
  onMakeEvent,
  onNewEventChange,
  onCreate,
  onRenameTemplate,
  onDeleteTemplate,
}: {
  yours: MiniAppTemplate[];
  events: Event[];
  picked: string;
  name: string | null;
  eventIds: string[];
  eventId: string | null;
  eventError?: string | null;
  eventSelectRef?: React.RefObject<HTMLSelectElement | null>;
  busy: boolean;
  onClose: () => void;
  onPick: (id: string) => void;
  onNameChange: (name: string) => void;
  onToggleEvent: (id: string, checked: boolean) => void;
  onEventChange: (id: string | null) => void;
  /** Making a new event here rather than picking a saved one (#392). */
  makingEvent?: boolean;
  newEvent?: OneOffEvent;
  onMakeEvent?: (on: boolean) => void;
  onNewEventChange?: (patch: Partial<OneOffEvent>) => void;
  onCreate: (choice: Choice) => void;
  onRenameTemplate: (id: string, name: string) => Promise<void>;
  onDeleteTemplate: (id: string, choiceId: string) => Promise<void>;
}) {
  const mine: Choice[] = yours.map((t) => ({
    id: `yours:${t.id}`,
    name: t.name,
    description: `${asFields(t.fields).length} fields`,
    fields: asFields(t.fields),
    settings: t.settings,
    yours: t,
  }));
  const all = [BLANK, ...BUILTIN, ...mine];
  const choice = all.find((c) => c.id === picked) ?? BUILTIN[0];
  const mode = choice.settings.event?.mode ?? "none";
  const inlineEvent = mode === "one" && (makingEvent || events.length === 0);
  const oneOff = newEvent ?? blankOneOffEvent();
  // A long list gets a search box; the chosen event always stays listed (#330).
  const [eventQuery, setEventQuery] = useState("");
  const searchable = events.length > EVENT_SEARCH_AT;
  const shown = searchable && eventQuery.trim()
    ? events.filter((e) => eventMatches(e, eventQuery) || (mode === "one" ? e.id === eventId : eventIds.includes(e.id)))
    : events;
  const matches = searchable && eventQuery.trim() ? events.filter((e) => eventMatches(e, eventQuery)) : null;
  const search = searchable && (
    <span className="flex flex-col gap-1">
      <input
        type="search"
        className="field"
        placeholder="Search by name or date, e.g. 24 Feb"
        aria-label="Search events"
        value={eventQuery}
        onChange={(e) => setEventQuery(e.target.value)}
        onKeyDown={(e) => {
          // Enter takes the only match.
          if (e.key === "Enter" && matches?.length === 1) {
            e.preventDefault();
            if (mode === "one") onEventChange(matches[0].id);
            else if (!eventIds.includes(matches[0].id)) onToggleEvent(matches[0].id, true);
          }
        }}
        data-gallery-event-search
      />
      {matches && (
        <span className="text-[11px] text-subtle" role="status" data-gallery-event-matches>
          {matches.length === 0
            ? "No event matches."
            : matches.length === 1
              ? "1 event matches. Press Enter to choose it."
              : `${matches.length} of ${events.length} events match.`}
        </span>
      )}
    </span>
  );

  return (
    <ModalDialog label="New mini app" width={900} className="h-[600px]" onClose={onClose}>
      <header className="flex h-11 shrink-0 items-center gap-2 border-b border-line px-4">
        <LayoutTemplate size={14} className="text-subtle" />
        <h2 className="text-[13.5px] font-semibold">New mini app</h2>
        <span className="text-[12px] text-muted">Start blank or from a template</span>
        <span className="flex-1" />
        <button
          type="button"
          className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text"
          onClick={onClose}
          aria-label="Close"
        >
          <X size={13} />
        </button>
      </header>
      <div className="flex min-h-0 flex-1">
        <nav className="gallery-list" aria-label="Templates">
          {[BLANK, ...BUILTIN].map((c) => (
            <GalleryItem key={c.id} choice={c} on={c.id === choice.id} onPick={() => onPick(c.id)} />
          ))}
          <div className="builder-heading mt-3">Yours</div>
          {mine.length === 0 && <p className="px-2 text-[11.5px] text-subtle">Save a mini app's fields as a template from its Fields tab.</p>}
          {mine.map((c) => (
            <GalleryItem
              key={c.id}
              choice={c}
              on={c.id === choice.id}
              onPick={() => onPick(c.id)}
              onRename={(n) => onRenameTemplate(c.yours!.id, n)}
              onDelete={() => onDeleteTemplate(c.yours!.id, c.id)}
            />
          ))}
        </nav>
        <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden" aria-label={`${choice.name} preview`}>
          <div className="flex min-h-0 max-h-[55%] shrink-0 flex-col gap-3 overflow-y-auto border-b border-line p-4">
            <label className="flex flex-col gap-1">
              <span className="text-[11.5px] font-medium text-muted">Name</span>
              <input
                className="field"
                data-gallery-name
                value={name ?? (choice.id === "blank" ? "" : choice.name)}
                placeholder="Untitled mini app"
                onChange={(e) => onNameChange(e.target.value)}
              />
            </label>
            {mode === "guest_picks" && (
              <div className="flex min-h-0 flex-col gap-1" role="group" aria-label="Events guests may pick" data-gallery-events>
                <span className="text-[11.5px] font-medium text-muted">Which events can guests pick?</span>
                {search}
                {events.length === 0 ? (
                  <p className="text-[12px] text-muted">No events yet. Link them later in the Event field's settings.</p>
                ) : (
                  <div className="flex max-h-36 flex-col gap-1 overflow-y-auto pr-1" data-gallery-events-list>
                    {shown.map((e) => (
                      <label key={e.id} className="flex items-center gap-2 text-[12px]">
                        <input
                          type="checkbox"
                          checked={eventIds.includes(e.id)}
                          onChange={(x) => onToggleEvent(e.id, x.target.checked)}
                        />
                        <span className="font-medium">{e.name}</span>
                        <span className="text-subtle">{eventWhen(e).split(" – ")[0]}</span>
                        <span className="ml-auto tabular-nums text-subtle">{seatsText(e)}</span>
                      </label>
                    ))}
                  </div>
                )}
              </div>
            )}
            {mode === "one" &&
              (inlineEvent ? (
                <NewEventFields
                  value={oneOff}
                  eventName={(name ?? choice.name).trim() || choice.name}
                  error={eventError ?? null}
                  onChange={(patch) => onNewEventChange?.(patch)}
                  onPickSaved={events.length > 0 ? () => onMakeEvent?.(false) : undefined}
                />
              ) : (
                <div className="flex flex-col gap-1">
                  <span className="flex items-center justify-between gap-2">
                    <label htmlFor="gallery-event" className="text-[11.5px] font-medium text-muted">Which event is it for?</label>
                    {onMakeEvent && (
                      <button type="button" className="text-[11.5px] font-medium text-accent hover:underline" onClick={() => onMakeEvent(true)} data-gallery-new-event>
                        New event
                      </button>
                    )}
                  </span>
                  {search}
                  <select
                    id="gallery-event"
                    ref={eventSelectRef}
                    className={clsx("field", eventError && "is-invalid")}
                    aria-invalid={eventError ? true : undefined}
                    value={eventId ?? ""}
                    onChange={(e) => onEventChange(e.target.value || null)}
                  >
                    <option value="">Pick an event</option>
                    {shown.map((e) => (
                      <option key={e.id} value={e.id}>
                        {eventChoiceLabel(e)}
                      </option>
                    ))}
                  </select>
                  {eventError && (
                    <span className="text-[11.5px] text-[var(--danger)]" role="alert" data-gallery-event-error>
                      {eventError}
                    </span>
                  )}
                </div>
              ))}
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto bg-[var(--bg)] p-5">
            <Preview choice={choice} title={galleryPreviewTitle(name, choice)} events={events} eventIds={eventIds} />
          </div>
          <footer className="flex h-12 shrink-0 items-center justify-end gap-2 border-t border-line px-4">
            <button type="button" className="btn" onClick={onClose}>
              Cancel
            </button>
            <button
              type="button"
              className="btn-primary"
              disabled={busy}
              onClick={() => onCreate(choice)}
              data-gallery-create
            >
              <FilePlus2 size={13} className="mr-1.5" />
              {choice.id === "blank" ? "Create blank" : inlineEvent ? "Create event and form" : `Create from ${choice.name}`}
            </button>
          </footer>
        </section>
      </div>
    </ModalDialog>
  );
}

/** The event a one-off sign-up takes seats from, made with the form (#392).
 * It is saved under Events, named after the form, and can be reused. */
function NewEventFields({
  value,
  eventName,
  error,
  onChange,
  onPickSaved,
}: {
  value: OneOffEvent;
  eventName: string;
  error: string | null;
  onChange: (patch: Partial<OneOffEvent>) => void;
  onPickSaved?: () => void;
}) {
  return (
    <div className="flex flex-col gap-1.5" role="group" aria-label="New event" data-gallery-new-event-fields>
      <span className="flex items-center justify-between gap-2">
        <span className="text-[11.5px] font-medium text-muted">When is it, and how many seats?</span>
        {onPickSaved && (
          <button type="button" className="text-[11.5px] font-medium text-accent hover:underline" onClick={onPickSaved} data-gallery-pick-saved>
            Use a saved event
          </button>
        )}
      </span>
      <div className="flex flex-wrap items-end gap-2">
        <label className="flex flex-col gap-1">
          <span className="text-[11px] text-subtle">Date</span>
          <input
            type="date"
            className={clsx("field w-[150px]", error && "is-invalid")}
            value={value.date}
            onChange={(e) => onChange({ date: e.target.value })}
            data-gallery-event-date
          />
        </label>
        <label className="flex flex-col gap-1">
          <span className="text-[11px] text-subtle">Starts</span>
          <input
            type="time"
            className={clsx("field w-[110px]", error && "is-invalid")}
            value={value.time}
            onChange={(e) => onChange({ time: e.target.value })}
            data-gallery-event-time
          />
        </label>
        <label className="flex flex-col gap-1">
          <span className="text-[11px] text-subtle">Seats</span>
          <input
            type="number"
            min={1}
            step={1}
            inputMode="numeric"
            className={clsx("field w-[96px]", error && "is-invalid")}
            value={value.seats}
            onChange={(e) => onChange({ seats: e.target.value })}
            aria-describedby="gallery-seats-hint"
            data-gallery-event-seats
          />
        </label>
        {/* One hint, beside the box it explains (#417). */}
        <span id="gallery-seats-hint" className="pb-2 text-[11px] text-subtle" data-gallery-seats-hint>
          Leave blank for no limit.
        </span>
      </div>
      {error ? (
        <span className="text-[11.5px] text-[var(--danger)]" role="alert" data-gallery-event-error>
          {error}
        </span>
      ) : (
        <span className="text-[11px] text-subtle" data-gallery-new-event-note>
          Saved under Events as “{eventName}”.
        </span>
      )}
    </div>
  );
}

function GalleryItem({
  choice,
  on,
  onPick,
  onRename,
  onDelete,
}: {
  choice: Choice;
  on: boolean;
  onPick: () => void;
  onRename?: (name: string) => Promise<void>;
  onDelete?: () => Promise<void>;
}) {
  const [renaming, setRenaming] = useState<string | null>(null);
  const [deleting, setDeleting] = useState(false);
  if (renaming != null)
    return (
      <form
        className="gallery-item"
        data-on
        onSubmit={(e) => {
          e.preventDefault();
          void onRename?.(renaming).then(() => setRenaming(null));
        }}
      >
        <input
          className="field h-7 min-w-0 flex-1"
          autoFocus
          aria-label="Template name"
          value={renaming}
          onChange={(e) => setRenaming(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              setRenaming(null);
            }
          }}
        />
        <button type="submit" className="builder-tool" aria-label="Save name" disabled={!renaming.trim()}>
          <Check size={12} />
        </button>
      </form>
    );
  return (
    <div className="gallery-item" data-on={on || undefined}>
      <button type="button" className="min-w-0 flex-1 text-left" onClick={onPick} aria-pressed={on} data-template={choice.id}>
        <span className="block truncate text-[12.5px] font-medium">{choice.name}</span>
        <span className="block truncate text-[11px] text-subtle">{choice.description}</span>
      </button>
      {onRename && !deleting && (
        <button type="button" className="builder-tool" aria-label={`Rename ${choice.name}`} title="Rename" onClick={() => setRenaming(choice.name)}>
          <Pencil size={11} />
        </button>
      )}
      {onDelete &&
        (deleting ? (
          <span className="flex items-center gap-1">
            <button type="button" className="rounded bg-[var(--danger)] px-1.5 text-[11px] font-medium text-white" onClick={() => void onDelete()}>
              Delete
            </button>
            <button type="button" className="text-[11px] text-muted hover:text-text" onClick={() => setDeleting(false)}>
              Keep
            </button>
          </span>
        ) : (
          <button type="button" className="builder-tool" aria-label={`Delete ${choice.name}`} title="Delete" onClick={() => setDeleting(true)}>
            <Trash2 size={11} />
          </button>
        ))}
    </div>
  );
}

/** The preview's heading: the name being typed, as guests will see it
 * (#416). The template list keeps the template's own name. */
export function galleryPreviewTitle(name: string | null, choice: { id: string; name: string }): string {
  return name?.trim() || (choice.id === "blank" ? "Untitled mini app" : choice.name);
}

/** The picked template's form, as a guest will see it. */
function Preview({ choice, title, events, eventIds }: { choice: Choice; title: string; events: Event[]; eventIds: string[] }) {
  const raw = asFields(choice.fields as JsonValue);
  const fields = useMemo(() => formFields(choice.fields as JsonValue).filter((f) => f.type !== "hidden"), [choice.fields]);
  const eventKeys = new Set(raw.filter(isEventField).map((f) => String(f.name ?? "")));
  const options = pickOptions(events, { ...choice.settings.event, eventIds }, Date.now());
  return (
    <div className={clsx("builder-page mx-auto max-w-[460px]")} inert data-gallery-preview>
      <h3 className="text-[15px] font-semibold" data-gallery-preview-title>{title}</h3>
      {choice.settings.description && <p className="mt-1 text-[12.5px] text-muted">{choice.settings.description}</p>}
      <div className="mt-4 flex flex-col gap-3">
        {fields.length === 0 && <p className="text-[12px] text-muted">No fields yet. You'll add them in the builder.</p>}
        {fields.map((f) =>
          eventKeys.has(f.name) ? (
            <EventPicker key={f.name} id={`gallery-${f.name}`} label={f.label} required={f.required} options={options} value="" error={null} onChange={() => {}} />
          ) : (
            <FieldInput key={f.name} idPrefix="gallery" field={f} value={initialValue(f, f.type === "checkbox" ? false : "")} error={null} onChange={() => {}} />
          ),
        )}
      </div>
      {/* A label, not a button: this preview is read-only (#354). */}
      <p className="mt-4 text-[11.5px] text-subtle" data-gallery-submit-label>
        Submit button: “{choice.settings.submitLabel || "Submit"}”
      </p>
    </div>
  );
}
