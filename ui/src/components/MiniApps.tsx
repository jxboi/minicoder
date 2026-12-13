// Mini apps (docs/MINI-APPS-PLAN.md, Phase 1): a list of saved forms, and
// for the open one its Fields, Settings and Records, **Test form** and
// **Export CSV**. A mini app isn't a workflow: it has its own records.
// Phase 2 makes Fields a drag-and-drop builder and **New mini app** a
// gallery of templates.
// Phase 1b links it to events: Settings picks them, Test form shows seats
// left, and Records shows whether each sign-up got a seat.
import { CreateWithAI } from "./CreateWithAI";
import { EditInChat } from "./Chat";
import { useEffect, useMemo, useRef, useState } from "react";
import { AppWindow, ChevronDown, ChevronRight, CopyPlus, Download, Play, Plus, Save, Search, Trash2, X } from "lucide-react";
import clsx from "clsx";
import { api } from "../lib/ipc";
import { errorMessage } from "../lib/errors";
import { fieldError, formFields, initialValue, typedValue, type FieldValue } from "../lib/form-fields";
import { cellText, statusText } from "../lib/csv";
import { EVENT_FIELD_TYPE, eventField, eventWhen, fullMessage, localTimeZone, pickOptions, seatsText } from "../lib/events";
import { overviewCsv } from "../lib/overview";
import { RECORD_SOURCE_LABEL, recordSourceLabel } from "../lib/record-sources";
import type { Event, EventLink, EventMode, JsonValue, MatchBy, PeopleSettings, MiniApp, MiniAppDraft, MiniAppDeleteState, MiniAppRecord, MiniAppSettings, RecordColumn, RecordQuery, Submitted } from "../lib/types";
import { MiniAppBuilder } from "./MiniAppBuilder";
import { MiniAppGallery } from "./MiniAppGallery";
import { MiniAppOverview } from "./MiniAppOverview";
import { EventPicker } from "./MiniAppEventPicker";
import { FieldInput } from "../preview/InputForm";
import { relativeTime } from "../preview/History";
import { ModalDialog } from "./ModalDialog";
import { DatePresetSelect, DateRangeInputs, DateRangeStatus } from "./DateFilters";
import { isInvalidDateRange, localDateRange } from "../lib/local-date-range";
import { MiniAppShare } from "./MiniAppShare";
import { DEFAULT_SETTINGS, EMPTY_RECORD_FILTERS, duplicateFrom, isDirty, linksEvents, useMiniApps, type MiniAppTab, type RecordFilters } from "../store/miniApps";
import { useEvents } from "../store/events";
import { useApp } from "../store/app";
import { toast } from "../store/toast";
import { modalOpen } from "../lib/modal";


/** Deduplicates paged records by id while preserving order (#156). */
export function mergeRecordsPage(existing: MiniAppRecord[], incoming: MiniAppRecord[]): MiniAppRecord[] {
  const seen = new Set(existing.map((r) => r.id));
  const fresh = incoming.filter((r) => !seen.has(r.id));
  return fresh.length ? [...existing, ...fresh] : existing;
}

/** First field with a validation message, in display order (#160). */
export function firstInvalidField<T>(fields: T[], errors: (string | null)[]): T | null {
  const i = errors.findIndex(Boolean);
  return i === -1 ? null : fields[i] ?? null;
}

/** Guards concurrent "Show more" page loads for the same cursor (#156). */
export function createPageLoader<T extends { next: string | null }>(
  fetchPage: (cursor: string) => Promise<T>,
  onPage: (page: T) => void,
  onError: (err: unknown) => void,
  onPendingChange?: (pending: boolean) => void,
) {
  let pendingCursor: string | null = null;
  let token = 0;
  return {
    isPending: () => pendingCursor !== null,
    reset() {
      token += 1;
      pendingCursor = null;
      onPendingChange?.(false);
    },
    async loadMore(cursor: string | null) {
      if (!cursor || pendingCursor !== null) return false;
      const run = ++token;
      pendingCursor = cursor;
      onPendingChange?.(true);
      try {
        const page = await fetchPage(cursor);
        if (run === token) onPage(page);
        return run === token;
      } catch (e) {
        if (run === token) onError(e);
        return false;
      } finally {
        if (run === token) {
          pendingCursor = null;
          onPendingChange?.(false);
        }
      }
    },
  };
}

const PAGE = 50;
const MINI_APP_TABS: MiniAppTab[] = ["overview", "fields", "settings", "share", "records"];

export function MiniApps() {
  const { list, loaded, listError, currentId, draft, saved, tab, saving, galleryPreset } = useMiniApps();
  const [tryId, setTryId] = useState<string | null>(null);
  const trying = !!currentId && tryId === currentId;
  // An unused Overview has its own Test form as the one next step (#344).
  const [overviewUnused, setOverviewUnused] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [duplicating, setDuplicating] = useState(false);
  const [gallery, setGallery] = useState(false);
  const dirty = isDirty(draft, saved);

  useEffect(() => {
    void useMiniApps.getState().refresh();
  }, []);

  useEffect(() => {
    if (galleryPreset) {
      setTryId(null);
      setGallery(true);
    }
  }, [galleryPreset]);

  // ⌘S saves the open app.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void useMiniApps.getState().save();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    <div className="inbox mini-apps flex min-h-0 min-w-0 flex-1 flex-col">
      <header data-tauri-drag-region className="inbox-head">
        <AppWindow size={15} className="text-subtle" />
        <h1>Mini apps</h1>
        <span className="text-muted">Forms with their own records</span>
      </header>
      <div className="flex min-h-0 flex-1">
        <nav className="mini-app-list" aria-label="Mini apps">
          {/* With no mini apps yet, the empty state's New mini app is the one way in (#335). */}
          {!(loaded && !listError && list.length === 0) && (
            <button
              className="btn mb-2 w-full justify-center"
              disabled={saving}
              onClick={() => {
                setTryId(null);
                setGallery(true);
              }}
            >
              <Plus size={13} /> New mini app
            </button>
          )}
          {loaded && !listError && list.length > 0 && <CreateWithAI scope="app" disabled={dirty || saving} />}
          {listError && (
            <div className="mb-2 flex flex-col gap-2 rounded border border-line px-2 py-2" role="alert">
              <p>Couldn't load mini apps.</p>
              <button className="btn self-start" onClick={() => void useMiniApps.getState().refresh()}>Retry</button>
            </div>
          )}
          {list.map((a) => (
            <button
              key={a.id}
              className="mini-app-item"
              data-active={a.id === currentId || undefined}
              onClick={() => {
                void useMiniApps.getState().open(a.id).then((opened) => opened && setTryId(null));
              }}
            >
              <span className="truncate">{a.name}</span>
              <span className="tabular-nums text-subtle" title={`${a.records} records`}>
                {a.records}
              </span>
            </button>
          ))}
        </nav>

        {!draft || !saved ? (
          <div className="inbox-empty flex-1 overflow-y-auto">
            <AppWindow size={22} className="text-subtle" />
            {listError ? null : loaded && list.length === 0 ? (
              <>
                <p className="font-medium">No mini apps yet.</p>
                <p className="max-w-[420px] text-muted">
                  A mini app is a form with its own records: an RSVP, a sign-up sheet, a feedback box. Build its fields, try it,
                  and export what people sent as CSV.
                </p>
                <CreateWithAI scope="app" inline />
                <button className="btn mt-2" disabled={saving} onClick={() => setGallery(true)}>
                  <Plus size={13} className="mr-1" /> New mini app
                </button>
              </>
            ) : (
              <p className="text-muted">{loaded ? "Pick a mini app." : "Loading…"}</p>
            )}
          </div>
        ) : (
          <section className="mini-app-main flex min-w-0 flex-1 flex-col" aria-label={saved.name}>
            <div className="mini-app-head">
              <input
                className="mini-app-name"
                aria-label="Name"
                size={Math.max(8, draft.name.length + 1)}
                value={draft.name}
                onChange={(e) => useMiniApps.getState().edit({ name: e.target.value })}
              />
              <span className="flex-1" />
              {saved && <EditInChat kind="app" item={saved} disabled={dirty || saving} />}
              {dirty && <span className="shrink-0 whitespace-nowrap text-[11.5px] text-muted">Unsaved changes</span>}
              {!(tab === "overview" && overviewUnused && !trying) && <button
                className="btn shrink-0 whitespace-nowrap"
                onClick={() => setTryId(trying ? null : draft.id)}
                aria-pressed={trying}
                disabled={saving}
                title="Check answers or save a practice submission"
              >
                <Play size={12} /> Test form
              </button>}
              <button
                className="btn-primary h-7 shrink-0 whitespace-nowrap"
                onClick={() => void useMiniApps.getState().save()}
                disabled={!dirty || saving}
                title="Save (⌘S)"
              >
                <Save size={12} className="mr-1.5" />
                {saving ? "Saving…" : "Save"}
              </button>
              <button
                className="btn shrink-0 whitespace-nowrap"
                disabled={saving}
                onClick={() => setDuplicating(true)}
                title="Make a separate copy of this form's questions and wording"
                data-duplicate-app
              >
                <CopyPlus size={12} /> Duplicate form
              </button>
              <button
                className="btn shrink-0"
                aria-label={`Delete ${saved.name}`}
                disabled={saving}
                onClick={(e) => {
                  e.currentTarget.focus();
                  setDeleting(true);
                }}
                title="Delete this mini app and its records"
              >
                <Trash2 size={12} />
              </button>
            </div>
            <div className="mini-app-tabs" role="tablist" aria-label="Mini app"
              onKeyDown={(e) => {
                const tabs = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
                const index = tabs.findIndex((button) => button === e.target);
                if (index < 0) return;
                const last = tabs.length - 1;
                const next = e.key === "ArrowRight" ? (index + 1) % tabs.length
                  : e.key === "ArrowLeft" ? (index + last) % tabs.length
                  : e.key === "Home" ? 0 : e.key === "End" ? last : null;
                if (next === null) return;
                e.preventDefault();
                useMiniApps.getState().setTab(MINI_APP_TABS[next]);
                tabs[next]?.focus();
              }}
            >
              {MINI_APP_TABS.map((t) => (
                <button
                  key={t}
                  role="tab"
                  id={`mini-app-tab-${t}`}
                  aria-controls={`mini-app-panel-${t}`}
                  aria-selected={tab === t}
                  tabIndex={tab === t ? 0 : -1}
                  className="mini-app-tab"
                  onClick={() => useMiniApps.getState().setTab(t)}
                >
                  {t === "overview" ? "Overview" : t === "fields" ? "Fields" : t === "settings" ? "Settings" : t === "share" ? "Share" : "Records"}
                  {t === "share" && saved.published && <span className="ml-1.5 inline-block h-1.5 w-1.5 rounded-full bg-[var(--success,#16a34a)]" title="Published" />}
                </button>
              ))}
            </div>
            <div className="flex min-h-0 flex-1">
              <div role="tabpanel" id={`mini-app-panel-${tab}`} aria-labelledby={`mini-app-tab-${tab}`}
                className={clsx("min-w-0 flex-1", tab === "fields" ? "flex min-h-0" : "overflow-y-auto")}>
                {tab === "overview" && <MiniAppOverview app={saved} onTestForm={trying ? undefined : () => setTryId(draft.id)} onUnusedChange={setOverviewUnused} />}
                {tab === "fields" && <MiniAppBuilder key={draft.id} compact={trying} />}
                {tab === "settings" && <SettingsPane />}
                {tab === "share" && <MiniAppShare key={saved.id} app={saved} />}
                {tab === "records" && <RecordsPane key={saved.id} app={saved} />}
              </div>
              {trying && <TestForm key={draft.id} app={draft} onClose={() => setTryId(null)} />}
            </div>
          </section>
        )}
      </div>
      {deleting && saved && <DeleteDialog key={saved.id} app={saved} onClose={() => setDeleting(false)} />}
      {duplicating && draft && <DuplicateDialog key={draft.id} draft={draft} onClose={() => setDuplicating(false)} />}
      {gallery && (
        <MiniAppGallery
          key={galleryPreset ? `${galleryPreset.picked}:${galleryPreset.eventId}` : "gallery"}
          initialPicked={galleryPreset?.picked}
          initialEventId={galleryPreset?.eventId ?? null}
          onClose={() => {
            setGallery(false);
            useMiniApps.getState().clearGalleryPreset();
          }}
        />
      )}
    </div>
  );
}

function Labeled({ label, hint, children }: { label: string; hint?: string; children: React.ReactNode }) {
  return (
    <label className="flex flex-col gap-1">
      <span className="text-[11.5px] font-medium text-muted">{label}</span>
      {children}
      {hint && <span className="text-[11px] text-subtle">{hint}</span>}
    </label>
  );
}

/** The parts of a message guests can be shown (#289): the confirmation
 * number always, event details only when the form is linked to events.
 * The message is still saved as `{{…}}` text, so existing ones keep working. */
export const THANKS_EVENT_PARTS: { token: string; label: string }[] = [
  { token: "{{status}}", label: "Registration status" },
  { token: "{{event.name}}", label: "Event name" },
  { token: "{{event.starts}}", label: "Event start" },
  { token: "{{event.ends}}", label: "Event end" },
  { token: "{{event.location}}", label: "Event location" },
  { token: "{{event.seats_left}}", label: "Seats left" },
];
export const CONFIRMATION_TOKEN = "{{confirmation}}";

/** The message as a guest reads it: the confirmation number becomes an
 * example number and event details become their names in brackets. */
export function thanksPreview(message: string, example: string): string {
  let out = message.split(CONFIRMATION_TOKEN).join(example);
  for (const part of THANKS_EVENT_PARTS) out = out.split(part.token).join(`[${part.label}]`);
  return out
    .replace(/\{\{\s*confirmation\s*\}\}/g, example)
    .replace(/\{\{\s*customer_id\s*\}\}/g, "C-0042");
}

/** `text` with `insert` put in place of the selection `start`–`end`, with a
 * space either side where it would otherwise touch a word. */
export function insertAt(text: string, start: number, end: number, insert: string): { text: string; caret: number } {
  const before = text.slice(0, start);
  const after = text.slice(end);
  const lead = before && !/\s$/.test(before) ? " " : "";
  const trail = after && !/^[\s.,!?;:)]/.test(after) ? " " : "";
  const piece = `${lead}${insert}${trail}`;
  return { text: before + piece + after, caret: before.length + piece.length };
}

/** **After submitting**: the message guests see, with buttons that insert
 * the confirmation number (and, for event forms, event details) so nobody
 * has to type template code, and a preview of what guests read (#289). */
export function ThanksMessageFieldView({
  value,
  onChange,
  eventLinked,
  example,
}: {
  value: string;
  onChange: (value: string) => void;
  eventLinked: boolean;
  example: string;
}) {
  const ref = useRef<HTMLTextAreaElement>(null);
  const insert = (token: string) => {
    const el = ref.current;
    const start = el?.selectionStart ?? value.length;
    const end = el?.selectionEnd ?? value.length;
    const next = insertAt(value, start, end, token);
    onChange(next.text);
    requestAnimationFrame(() => {
      el?.focus();
      el?.setSelectionRange(next.caret, next.caret);
    });
  };
  const preview = thanksPreview(value, example);
  return (
    <div className="flex flex-col gap-1" data-thanks-field>
      <label htmlFor="mini-app-thanks" className="text-[11.5px] font-medium text-muted">
        After submitting
      </label>
      <textarea id="mini-app-thanks" ref={ref} className="field py-1.5" rows={2} value={value} onChange={(e) => onChange(e.target.value)} />
      <span className="text-[11px] text-subtle">This is what guests see after they submit.</span>
      <div className="flex flex-wrap items-center gap-2 pt-0.5">
        <button type="button" className="btn h-[26px] text-[12px]" onClick={() => insert(CONFIRMATION_TOKEN)} data-insert-confirmation>
          <Plus size={12} /> Insert confirmation number
        </button>
        {eventLinked && (
          <select
            className="field h-[26px] py-0 text-[12px]"
            style={{ width: "auto" }}
            aria-label="Insert event detail"
            value=""
            onChange={(e) => e.target.value && insert(e.target.value)}
            data-insert-event-detail
          >
            <option value="">Insert event detail…</option>
            {THANKS_EVENT_PARTS.map((p) => (
              <option key={p.token} value={p.token}>
                {p.label}
              </option>
            ))}
          </select>
        )}
      </div>
      {value.trim() && (
        <p className="text-[11.5px] text-muted" data-thanks-preview>
          Guests see: <span className="text-text">{preview}</span>
        </p>
      )}
    </div>
  );
}

export function OrganizerContactFieldView({
  value,
  onChange,
}: {
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <Labeled
      label="Organizer contact"
      hint="Optional. Shown to guests with their reference if a connected workflow fails after submitting."
    >
      <input
        className="field"
        placeholder="Optional (email, phone, or URL)"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
    </Labeled>
  );
}

/** What **Advanced form options** has changed from the defaults, for its
 * folded summary: `Prefix VOLQA · Numbers in order · 10 submissions a minute`. */
export function advancedFormSummary(s: MiniAppSettings, countLabel?: string): string {
  const parts: string[] = [];
  const prefix = s.confirmation.prefix.trim();
  if (prefix) parts.push(`Prefix ${prefix}`);
  if (s.confirmation.style === "in_order") parts.push("Numbers in order");
  if (s.maxPerMinute > 0) parts.push(`${s.maxPerMinute} submission${s.maxPerMinute === 1 ? "" : "s"} a minute`);
  if (s.countBy) parts.push(`Overview counts ${countLabel ?? s.countBy}`);
  return parts.length ? parts.join(" · ") : "URL, confirmation numbers and rate limit use their defaults";
}

export function SettingsPane() {
  const draft = useMiniApps((s) => s.draft)!;
  const published = useMiniApps((s) => s.saved?.published);
  const s = draft.settings;
  const set = (patch: Partial<MiniAppSettings>) => useMiniApps.getState().edit({ settings: { ...s, ...patch } });
  const prefix = s.confirmation.prefix.trim() || defaultPrefix(draft.name);
  const example = s.confirmation.style === "in_order" ? `${prefix}-0042` : `${prefix}-7K3QX`;
  const countLabel = s.countBy ? formFields(draft.fields).find((f) => f.name === s.countBy)?.label : undefined;
  return (
    <div className="mini-app-pane flex max-w-[560px] flex-col gap-4">
      <Labeled label="Description" hint="Shown above the fields.">
        <textarea className="field py-1.5" rows={2} value={s.description} onChange={(e) => set({ description: e.target.value })} />
      </Labeled>
      <Labeled label="Button">
        <input className="field" value={s.submitLabel} onChange={(e) => set({ submitLabel: e.target.value })} />
      </Labeled>
      <ThanksMessageFieldView
        value={s.thanks}
        onChange={(thanks) => set({ thanks })}
        eventLinked={(s.event ?? DEFAULT_SETTINGS.event).mode !== "none"}
        example={example}
      />
      <EventSettings />
      <PeopleSettingsView />
      <GateSettingsView />
      <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3">
        <legend className="px-1 text-[11.5px] font-medium text-muted">When the page is published</legend>
        <Labeled label="Access code" hint={s.accessCode.trim() ? "Guests must enter this code with their answers." : "Anyone with the link can open the form."}>
          <input className="field w-40" placeholder="None" value={s.accessCode} onChange={(e) => set({ accessCode: e.target.value })} />
        </Labeled>
        <Labeled
          label="What guests see after submitting"
          hint={s.respond === "with the result" ? "With one connected published workflow, the page waits up to 30 seconds for its result." : undefined}
        >
          <select className="field w-48" value={s.respond} onChange={(e) => set({ respond: e.target.value })}>
            <option value="right away">Show the confirmation right away</option>
            <option value="with the result">Wait for a workflow result</option>
          </select>
        </Labeled>
        <OrganizerContactFieldView value={s.contact ?? ""} onChange={(contact) => set({ contact })} />
        <p className="text-[11px] text-subtle">
          Publish the page and get its link and QR code on the{" "}
          <button className="underline hover:text-text" onClick={() => useMiniApps.getState().setTab("share")}>
            Share
          </button>{" "}
          tab.
        </p>
      </fieldset>
      <details className="form-advanced rounded-lg border border-line" data-form-advanced>
        <summary className="form-advanced-summary flex cursor-pointer list-none items-start gap-2 px-3 py-2.5">
          <ChevronRight size={14} className="form-advanced-chevron mt-[2px] shrink-0 text-subtle" aria-hidden />
          <span className="flex min-w-0 flex-col gap-0.5">
            <span className="text-[12.5px] font-medium text-text">Advanced form options</span>
            <span className="truncate text-[11.5px] text-subtle" data-form-advanced-summary>
              {advancedFormSummary(s, countLabel)}
            </span>
          </span>
        </summary>
        <div className="flex flex-col gap-4 border-t border-line p-3">
          <Labeled label="URL slug" hint={published
            ? "Changing the published URL breaks existing links and printed QR codes."
            : "Letters, digits, - and _. Its page will be /apps/<slug>."}>
            <input className="field" value={draft.slug} onChange={(e) => useMiniApps.getState().edit({ slug: e.target.value })} />
          </Labeled>
          <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3">
            <legend className="px-1 text-[11.5px] font-medium text-muted">Confirmation numbers</legend>
            <div className="flex gap-3">
              <Labeled label="Prefix">
                <input
                  className="field w-32"
                  placeholder={defaultPrefix(draft.name)}
                  value={s.confirmation.prefix}
                  onChange={(e) => set({ confirmation: { ...s.confirmation, prefix: e.target.value } })}
                />
              </Labeled>
              <Labeled label="Numbers">
                <select
                  className="field w-40"
                  value={s.confirmation.style}
                  onChange={(e) => set({ confirmation: { ...s.confirmation, style: e.target.value as "random" | "in_order" } })}
                >
                  <option value="random">Random</option>
                  <option value="in_order">In order</option>
                </select>
              </Labeled>
              <Labeled label="Looks like">
                <code className="field grid place-items-start content-center font-mono text-[12px]" data-confirmation-example>
                  {example}
                </code>
              </Labeled>
            </div>
            <p className="text-[11px] text-subtle">
              Random numbers don't tell a guest how many others signed up or let them guess someone else's. A number is never given
              out twice, even after its record is deleted.
            </p>
          </fieldset>
          <Labeled label="Submissions a minute" hint="0 for no limit. Past it, the published page asks guests to try again in a moment.">
            <input
              className="field w-32"
              type="number"
              min={0}
              value={s.maxPerMinute}
              onChange={(e) => set({ maxPerMinute: Math.max(0, Math.floor(Number(e.target.value) || 0)) })}
            />
          </Labeled>
          <CountSetting />
        </div>
      </details>
    </div>
  );
}

const MODES: { mode: EventMode; label: string; hint: string }[] = [
  { mode: "none", label: "None", hint: "A plain form, with no seats or status." },
  { mode: "one", label: "One event", hint: "Every record is for this event. The form shows its name and dates above the fields." },
  {
    mode: "guest_picks",
    label: "Guest picks",
    hint: "The form gets an Event field. Guests pick from the events ticked here that are still open, with seats left when few are.",
  },
];

/** The Event field **Guest picks** adds to the form. */
const EVENT_FIELD = { label: "Event", name: "event", type: EVENT_FIELD_TYPE, required: true };

/** **Event**: which events this form's records are for, and what the page
 * does once one is full. */
function EventSettings() {
  const draft = useMiniApps((s) => s.draft)!;
  const events = useEvents((s) => s.list);
  const eventsLoaded = useEvents((s) => s.loaded);
  useEffect(() => {
    void useEvents.getState().refresh();
  }, []);
  const link = draft.settings.event ?? DEFAULT_SETTINGS.event;
  const missingEvent = link.mode === "one" && !link.eventId?.trim();
  const deletedEvent = link.mode === "one" && !!link.eventId?.trim() && eventsLoaded && !events.some((e) => e.id === link.eventId);
  const setLink = (patch: Partial<EventLink>) => {
    const next = { ...link, ...patch };
    let fields = Array.isArray(draft.fields) ? draft.fields : [];
    // Guest picks needs an Event field (the builder adds one too); the
    // other modes don't use it.
    const has = eventField(fields) != null;
    if (next.mode === "guest_picks" && !has) fields = [...fields, EVENT_FIELD];
    if (next.mode !== "guest_picks" && has) fields = fields.filter((f) => !(f && typeof f === "object" && !Array.isArray(f) && f.type === EVENT_FIELD_TYPE));
    useMiniApps.getState().edit({ fields, settings: { ...draft.settings, event: next } });
  };
  const tick = (id: string, on: boolean) =>
    setLink({ eventIds: on ? [...link.eventIds.filter((x) => x !== id), id] : link.eventIds.filter((x) => x !== id) });
  return (
    <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3" data-event-settings>
      <legend className="px-1 text-[11.5px] font-medium text-muted">Event</legend>
      <div className="flex gap-1" role="radiogroup" aria-label="Event">
        {MODES.map((m) => (
          <button
            key={m.mode}
            type="button"
            role="radio"
            aria-checked={link.mode === m.mode}
            className={clsx("chip", link.mode === m.mode && "is-on")}
            style={link.mode === m.mode ? { borderColor: "var(--accent)", color: "var(--text)", background: "color-mix(in srgb, var(--accent) 10%, transparent)" } : undefined}
            onClick={() => setLink({ mode: m.mode })}
          >
            {m.label}
          </button>
        ))}
      </div>
      <p className="text-[11px] text-subtle">{MODES.find((m) => m.mode === link.mode)?.hint}</p>
      {link.mode !== "none" && events.length === 0 && (
        <div className="flex flex-col gap-1">
          <p className="text-[12px] text-muted">
            No events yet.{" "}
            <button type="button" className="text-accent underline" onClick={() => useApp.getState().setEvents(true)}>
              Make one in Events
            </button>
            .
          </p>
          {link.mode === "one" && (
            <span className="text-[11.5px] text-[var(--danger)]" data-event-selection-error>
              Create an event first, or switch Event to None before saving.
            </span>
          )}
        </div>
      )}
      {link.mode === "one" && events.length > 0 && (
        <Labeled label="The event">
          <select
            className={clsx("field w-[360px] max-w-full", (missingEvent || deletedEvent) && "is-invalid")}
            aria-invalid={missingEvent || deletedEvent || undefined}
            value={link.eventId ?? ""}
            onChange={(e) => setLink({ eventId: e.target.value || null })}
          >
            <option value="">Pick an event</option>
            {deletedEvent && <option value={link.eventId!}>Deleted event</option>}
            {events.map((e) => (
              <option key={e.id} value={e.id}>
                {e.name} · {eventWhen(e).split(" – ")[0]}
              </option>
            ))}
          </select>
          {missingEvent && (
            <span className="text-[11.5px] text-[var(--danger)]" data-event-selection-error>
              Pick an event before saving, or switch Event to None.
            </span>
          )}
          {deletedEvent && (
            <span className="text-[11.5px] text-[var(--danger)]" data-event-selection-error>
              This event was deleted; pick another.
            </span>
          )}
        </Labeled>
      )}
      {link.mode === "guest_picks" && events.length > 0 && (
        <div className="flex flex-col gap-1" role="group" aria-label="Events guests may pick">
          {events.map((e) => (
            <label key={e.id} className="flex items-center gap-2 text-[12.5px]">
              <input type="checkbox" checked={link.eventIds.includes(e.id)} onChange={(x) => tick(e.id, x.target.checked)} />
              <span className="font-medium">{e.name}</span>
              <span className="text-subtle">{eventWhen(e).split(" – ")[0]}</span>
              <span className="ml-auto tabular-nums text-subtle">{seatsText(e)}</span>
              {!e.open && <span className="event-tag">{e.closed ? "Closed" : "Not open"}</span>}
            </label>
          ))}
        </div>
      )}
      {link.mode !== "none" && (
        <Labeled label="When the event is full" hint="Either way, an attempt submitted by a workflow is still saved as Full, so the workflow can tell the guest.">
          <select className="field w-[360px]" value={link.whenFull} onChange={(e) => setLink({ whenFull: e.target.value as EventLink["whenFull"] })}>
            <option value="tell">Show “Event full” and keep the attempt</option>
            <option value="refuse">Block guest submissions and save nothing</option>
          </select>
        </Labeled>
      )}
    </fieldset>
  );
}

/** **Count**: a number field Overview sums, such as Guests, so it reads
 * "48 RSVPs, 112 guests". Unset, it's the linked event's seats field. */
/** **Who can submit**: anyone, or a list's members (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 3). */
function GateSettingsView() {
  const draft = useMiniApps((s) => s.draft)!;
  const gate = draft.settings.gate ?? { listId: null, message: "" };
  const set = (patch: Partial<typeof gate>) => useMiniApps.getState().edit({ settings: { ...draft.settings, gate: { ...gate, ...patch } } });
  const [lists, setLists] = useState<{ id: string; name: string; members: number }[] | null>(null);
  useEffect(() => {
    api.listLists().then(setLists, () => setLists([]));
  }, []);
  const picked = lists?.find((l) => l.id === gate.listId);
  return (
    <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3" data-gate-settings>
      <legend className="px-1 text-[11.5px] font-medium text-muted">Who can submit</legend>
      <Labeled
        label="Accept answers from"
        hint={gate.listId
          ? "Their Email field (or Phone, with no email) is checked against the list as the answer arrives, from the page, Try it and workflows."
          : "Anyone with the link."}
      >
        <select
          className="field w-[360px]"
          aria-label="Who can submit"
          value={gate.listId ?? ""}
          onChange={(e) => set({ listId: e.target.value || null })}
        >
          <option value="">Anyone</option>
          {lists?.map((l) => (
            <option key={l.id} value={l.id}>People on {l.name} ({l.members})</option>
          ))}
          {gate.listId && lists && !picked && <option value={gate.listId}>A deleted list</option>}
        </select>
      </Labeled>
      {gate.listId && (
        <Labeled label="Not on the list" hint="What anyone else sees. Nothing they sent is saved.">
          <textarea
            className="field py-1.5"
            rows={2}
            aria-label="Not on the list"
            placeholder={`Sorry, this form is only for people on the ${picked?.name ?? "chosen"} list`}
            value={gate.message}
            onChange={(e) => set({ message: e.target.value })}
          />
        </Labeled>
      )}
      {lists?.length === 0 && <p className="text-[11px] text-subtle">Make a list on the Lists page to limit who can submit.</p>}
    </fieldset>
  );
}

const MATCH_BY: { value: MatchBy; label: string; hint: string }[] = [
  { value: "email", label: "Email", hint: "The Email field, ignoring case; with no email, the Phone field." },
  { value: "name_and_email", label: "Name and email", hint: "Both must match: for families who share one email." },
  { value: "phone", label: "Phone", hint: "The Phone field's digits." },
  { value: "dont_match", label: "Don't match", hint: "Every sign-up is a new person." },
];

/** Who each sign-up is, across forms (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1). */
function PeopleSettingsView() {
  const draft = useMiniApps((s) => s.draft)!;
  const people = draft.settings.people ?? DEFAULT_SETTINGS.people;
  const set = (patch: Partial<PeopleSettings>) =>
    useMiniApps.getState().edit({ settings: { ...draft.settings, people: { ...people, ...patch } } });
  const fields = formFields(draft.fields);
  const auto = (type: string) => fields.find((f) => f.type === type);
  const named = fields.filter((f) => f.type === "text").find((f) => /name/i.test(`${f.name} ${f.label}`)) ?? fields.find((f) => f.type === "text");
  const picker = (label: string, key: "nameField" | "emailField" | "phoneField", fallback: { label: string } | undefined, types: string[]) => (
    <Labeled label={label}>
      <select
        className="field w-[170px]"
        aria-label={label}
        value={people[key] ?? ""}
        onChange={(e) => set({ [key]: e.target.value || undefined })}
      >
        <option value="">{fallback ? `Automatic (${fallback.label})` : "Automatic (none)"}</option>
        {fields.filter((f) => types.includes(f.type)).map((f) => (
          <option key={f.name} value={f.name}>{f.label}</option>
        ))}
      </select>
    </Labeled>
  );
  return (
    <fieldset className="flex flex-col gap-3 rounded-lg border border-line p-3" data-people-settings>
      <legend className="px-1 text-[11.5px] font-medium text-muted">People</legend>
      <Labeled label="Match people by" hint={MATCH_BY.find((m) => m.value === people.matchBy)?.hint}>
        <select className="field w-[360px]" value={people.matchBy} onChange={(e) => set({ matchBy: e.target.value as MatchBy })}>
          {MATCH_BY.map((m) => (
            <option key={m.value} value={m.value}>{m.label}</option>
          ))}
        </select>
      </Labeled>
      <div className="flex flex-wrap gap-3">
        {picker("Name field", "nameField", named, ["text"])}
        {picker("Email field", "emailField", auto("email"), ["email", "text"])}
        {picker("Phone field", "phoneField", auto("phone"), ["phone", "text"])}
      </div>
      <label className="flex items-start gap-2 text-[12.5px]">
        <input type="checkbox" className="mt-[3px]" checked={people.customerId} onChange={(e) => set({ customerId: e.target.checked })} />
        <span className="flex flex-col gap-0.5">
          <span className="font-medium">Customer ID</span>
          <span className="text-[11px] text-subtle">
            Adds each person's customer ID, such as C-0042, to their records. Use <code>{"{{customer_id}}"}</code> in the thank-you
            message and emails. It's the same on every form; set its format in Settings › People.
          </span>
        </span>
      </label>
    </fieldset>
  );
}

function CountSetting() {
  const draft = useMiniApps((s) => s.draft)!;
  const numbers = formFields(draft.fields).filter((f) => f.type === "number");
  const value = draft.settings.countBy ?? "";
  return (
    <Labeled label="Count on Overview" hint="Overview sums this field, for example “48 records, 112 guests”. With none picked, it sums the linked event's Seats used per sign-up field.">
      <select
        className="field w-[360px]"
        data-count-by
        value={value}
        onChange={(e) => useMiniApps.getState().edit({ settings: { ...draft.settings, countBy: e.target.value || null } })}
      >
        <option value="">{numbers.length ? "The event's seats field, if any" : "No number fields"}</option>
        {numbers.map((f) => (
          <option key={f.name} value={f.name}>
            {f.label}
          </option>
        ))}
        {value && !numbers.some((f) => f.name === value) && <option value={value}>`{value}` (not a number field)</option>}
      </select>
    </Labeled>
  );
}

/** `Gala RSVP` → `GALA`, as the Rust side picks a prefix. */
function defaultPrefix(name: string): string {
  const p = (name.trim().split(/\s+/)[0] ?? "").replace(/[^A-Za-z0-9]/g, "").slice(0, 6).toUpperCase();
  return p || "APP";
}

const RECORD_SOURCES: [NonNullable<RecordQuery["source"]> | "", string][] = [
  ["", "All sources"],
  ["page", RECORD_SOURCE_LABEL.page],
  ["practice", RECORD_SOURCE_LABEL.practice],
  ["exclude_practice", "All but practice submissions"],
  ["workflow", RECORD_SOURCE_LABEL.workflow],
  ["import", RECORD_SOURCE_LABEL.import],
];

/** What each of Records' two CSV files covers, in words (#405). The
 * answers file follows every Records filter; the summary counts follow only
 * the dates, so it names the filters it leaves out. */
export function csvScopes({
  search,
  from,
  to,
  source,
  eventName,
  total,
}: {
  search: string;
  from: string;
  to: string;
  source: RecordQuery["source"];
  eventName: string | null;
  total: number;
}): { answers: string; summary: string; summaryFilter: string } {
  const dates = [from && `from ${from}`, to && `to ${to}`].filter(Boolean).join(" ");
  const sourceLabel = source ? RECORD_SOURCES.find(([k]) => k === source)?.[1] ?? source : "";
  const parts = [search && `“${search}”`, dates, sourceLabel, eventName].filter(Boolean);
  const n = `${total} ${total === 1 ? "record" : "records"}`;
  const answers = parts.length ? `One row per submission: the ${n} matching ${parts.join(", ")}.` : `One row per submission: all ${n}.`;
  const skipped = [search && "search", source && "source", eventName && "event"].filter(Boolean) as string[];
  const list = skipped.length > 1 ? `${skipped.slice(0, -1).join(", ")} and ${skipped.at(-1)}` : skipped[0];
  const skippedText = skipped.length ? ` The ${list} ${skipped.length === 1 ? "filter doesn't" : "filters don't"} apply.` : "";
  return {
    answers,
    summary: `Counts per answer for ${dates ? `records ${dates}` : "all records"}.${skippedText}`,
    summaryFilter: dates || "all records",
  };
}

/** **Download CSV** (#405): both exports where submissions are worked on,
 * each saying what it covers. The two formats stay separate. */
export function RecordsCsvMenu({
  scopes,
  answersDisabled,
  summaryDisabled,
  onExportAnswers,
  onExportSummary,
  defaultOpen = false,
}: {
  scopes: { answers: string; summary: string };
  answersDisabled: boolean;
  summaryDisabled: boolean;
  onExportAnswers: () => void;
  onExportSummary: () => void;
  /** Rendered open, for static-markup tests. */
  defaultOpen?: boolean;
}) {
  const [open, setOpen] = useState(defaultOpen);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => !root.current?.contains(e.target as Node) && setOpen(false);
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || modalOpen()) return;
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
      trigger.current?.focus();
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey, true);
    root.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus();
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [open]);
  const item = (label: string, detail: string, disabled: boolean, run: () => void, key: string) => (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      onClick={() => {
        setOpen(false);
        run();
      }}
      className="records-csv-item"
      data-csv-item={key}
    >
      <span className="records-csv-label">{label}</span>
      <span className="records-csv-detail">{detail}</span>
    </button>
  );
  return (
    <div ref={root} className="relative">
      <button
        ref={trigger}
        type="button"
        className="btn h-7"
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={answersDisabled && summaryDisabled}
        onClick={() => setOpen((v) => !v)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" && !open) {
            e.preventDefault();
            setOpen(true);
          }
        }}
        data-records-csv
      >
        <Download size={12} /> Download CSV <ChevronDown size={11} />
      </button>
      {open && (
        <div
          role="menu"
          aria-label="Download CSV"
          className="trigger-popover records-csv-menu pop-in flex flex-col gap-0.5 p-1"
          onKeyDown={(e) => {
            if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
            e.preventDefault();
            const items = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')];
            const i = items.findIndex((b) => b === document.activeElement);
            items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length]?.focus();
          }}
        >
          {item("Individual answers", scopes.answers, answersDisabled, onExportAnswers, "answers")}
          {item("Summary counts", scopes.summary, summaryDisabled, onExportSummary, "summary")}
        </div>
      )}
    </div>
  );
}

export function RecordsFiltersBarView({
  typed,
  from,
  to,
  source,
  filtered,
  invalidRange,
  hasLoaded,
  total,
  exportDisabled,
  onTypedChange,
  onFromChange,
  onToChange,
  onRangeChange,
  onSourceChange,
  eventId = null,
  eventOptions = [],
  onEventChange,
  onClear,
  onExport,
  csvScopes: scopes,
  summaryDisabled = true,
  onExportSummary,
}: {
  typed: string;
  from: string;
  to: string;
  source: RecordQuery["source"];
  filtered: boolean;
  invalidRange: boolean;
  hasLoaded: boolean;
  total: number;
  exportDisabled: boolean;
  onTypedChange: (value: string) => void;
  onFromChange: (value: string) => void;
  onToChange: (value: string) => void;
  onRangeChange?: (from: string, to: string) => void;
  onSourceChange: (value: RecordQuery["source"]) => void;
  /** Only one event's records (#319); listed when there's a choice. */
  eventId?: string | null;
  eventOptions?: { id: string; name: string }[];
  onEventChange?: (value: string | null) => void;
  onClear: () => void;
  onExport: () => void;
  /** What each CSV covers (#405); defaults to the unfiltered wording. */
  csvScopes?: { answers: string; summary: string };
  summaryDisabled?: boolean;
  onExportSummary?: () => void;
}) {
  return (
    <div className="flex flex-wrap items-center gap-2">
      <label className="mini-app-search">
        <Search size={13} className="text-subtle" />
        <input
          aria-label="Search records"
          placeholder="Confirmation number or any answer"
          value={typed}
          onChange={(e) => onTypedChange(e.target.value)}
        />
      </label>
      <DatePresetSelect
        from={from}
        to={to}
        onRangeChange={onRangeChange ?? ((f, t) => { onFromChange(f); onToChange(t); })}
      />
      <DateRangeInputs from={from} to={to} onFromChange={onFromChange} onToChange={onToChange} />
      <label className="flex items-center gap-2 text-[12px] text-muted">
        Source
        <select
          className="field"
          value={source ?? ""}
          onChange={(e) => {
            const value = e.currentTarget.value;
            onSourceChange(RECORD_SOURCES.find(([key]) => key === value)?.[0] || null);
          }}
        >
          {RECORD_SOURCES.map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </label>
      {eventOptions.length > 0 && onEventChange && (
        <label className="flex items-center gap-2 text-[12px] text-muted">
          Event
          <select
            className="field"
            aria-label="Event"
            value={eventId ?? ""}
            onChange={(e) => onEventChange(e.currentTarget.value || null)}
            data-records-event
          >
            <option value="">All events</option>
            {eventOptions.map((e) => (
              <option key={e.id} value={e.id}>
                {e.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {filtered && (
        <button type="button" className="btn h-7 text-[11.5px]" onClick={onClear}>
          <X size={11} /> Clear
        </button>
      )}
      <span className="flex-1" />
      {invalidRange ? (
        <span className="text-[11.5px] font-medium text-[var(--danger)]" data-records-total>
          Invalid date range
        </span>
      ) : hasLoaded && (
        <span className="text-[11.5px] text-muted tabular-nums" data-records-total>
          {total} {total === 1 ? "record" : "records"}
          {filtered ? (total === 1 ? " matches" : " match") : ""}
        </span>
      )}
      <RecordsCsvMenu
        scopes={scopes ?? { answers: `One row per submission: all ${total} ${total === 1 ? "record" : "records"}.`, summary: "Counts per answer for all records." }}
        answersDisabled={exportDisabled}
        summaryDisabled={summaryDisabled || !onExportSummary}
        onExportAnswers={onExport}
        onExportSummary={() => onExportSummary?.()}
      />
    </div>
  );
}

function RecordsPane({ app }: { app: MiniApp }) {
  const version = useMiniApps((s) => s.recordsVersion);
  const asked = useMiniApps((s) => s.recordSearch);
  const filters = useMiniApps((s) => s.recordFilters[app.id] ?? EMPTY_RECORD_FILTERS);
  const { typed, search, from, to, source, eventId } = filters;
  const setFilters = (patch: Partial<RecordFilters>) => useMiniApps.getState().setRecordFilters(app.id, patch);
  const [records, setRecords] = useState<MiniAppRecord[]>([]);
  const [next, setNext] = useState<string | null>(null);
  const [total, setTotal] = useState(0);
  const [loading, setLoading] = useState(true);
  const [hasLoaded, setHasLoaded] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [confirming, setConfirming] = useState<string | null>(null);
  // The record open in the detail drawer, and the button to refocus after (#327).
  const [viewing, setViewing] = useState<string | null>(null);
  const viewButtons = useRef(new Map<string, HTMLButtonElement>());
  // Where Close goes back to when the drawer was opened from another tab (#394).
  const returnTo = useRef<MiniAppTab | null>(null);
  const closeViewing = () => {
    const id = viewing;
    setViewing(null);
    const back = returnTo.current;
    returnTo.current = null;
    if (back) {
      useMiniApps.getState().setTab(back);
      return;
    }
    if (id) requestAnimationFrame(() => viewButtons.current.get(id)?.focus());
  };
  const wanted = useMiniApps((s) => s.openRecord);
  const request = useRef(0);
  const refreshRef = useRef<(() => Promise<void>) | null>(null);
  const prevQuery = useRef<RecordQuery | null>(null);
  const [fields, setFields] = useState<RecordColumn[]>([]);
  const events = useEvents((s) => s.list);
  // Names for the Event filter and column (#319).
  useEffect(() => {
    void useEvents.getState().refresh();
  }, [app.id]);
  const linked = (app.settings.event?.mode ?? "none") !== "none" || records.some((r) => r.status);
  const oneEvent = app.settings.event?.mode === "one";

  const invalidRange = isInvalidDateRange(from, to);
  const query = useMemo<RecordQuery>(() => ({
    after: null, limit: PAGE, ...localDateRange(from, to), search: search || null, source, eventId,
  }), [from, to, search, source, eventId]);
  const queryRef = useRef({ appId: app.id, query });
  queryRef.current = { appId: app.id, query };
  const pageLoader = useMemo(
    () =>
      createPageLoader(
        (cursor) => api.miniAppRecords(queryRef.current.appId, { ...queryRef.current.query, after: cursor }),
        (page) => {
          setRecords((rs) => mergeRecordsPage(rs, page.records));
          setFields(page.columns);
          setNext(page.next);
          setTotal(page.total);
        },
        (e) => toast(`Couldn't load records: ${e}`),
        setLoadingMore,
      ),
    [],
  );

  // A record picked on Overview or Test form: search for it once.
  useEffect(() => {
    if (asked == null) return;
    useMiniApps.getState().setRecordFilters(app.id, {
      typed: asked,
      search: asked,
      from: "",
      to: "",
      source: null,
      eventId: null,
    });
    useMiniApps.setState({ recordSearch: null });
  }, [app.id, asked]);

  useEffect(() => {
    if (typed.trim() === search) return;
    const t = setTimeout(() => useMiniApps.getState().setRecordFilters(app.id, { search: typed.trim() }), 200);
    return () => clearTimeout(t);
  }, [app.id, search, typed]);

  // A submission picked on Overview or Test form opens in the drawer once it loads (#394).
  useEffect(() => {
    if (!wanted) return;
    const hit = records.find((r) => r.confirmation === wanted.confirmation);
    if (!hit) {
      if (hasLoaded && !loading) useMiniApps.setState({ openRecord: null });
      return;
    }
    returnTo.current = wanted.returnTo;
    setViewing(hit.id);
    useMiniApps.setState({ openRecord: null });
  }, [wanted, records, hasLoaded, loading]);

  useEffect(() => {
    const r = ++request.current;
    let pending = false;
    let firstPage = "";
    const queryChanged = prevQuery.current !== query;
    prevQuery.current = query;
    pageLoader.reset();
    setLoadError(null);
    if (invalidRange) {
      setLoading(false);
      setRetrying(false);
      setHasLoaded(true);
      setRecords([]);
      setNext(null);
      setTotal(0);
      return;
    }
    if (queryChanged) {
      setLoading(true);
      setHasLoaded(false);
      setRecords([]);
      setNext(null);
      setTotal(0);
    }

    const refresh = async () => {
      if (pending) return;
      pending = true;
      try {
        const page = await api.miniAppRecords(app.id, query);
        if (r !== request.current) return;
        const received = JSON.stringify(page);
        setLoadError(null);
        setHasLoaded(true);
        if (received === firstPage) return; // Keep any extra pages the user opened.
        firstPage = received;
        pageLoader.reset();
        setRecords(page.records);
        setFields(page.columns);
        setNext(page.next);
        setTotal(page.total);
      } catch (e) {
        if (r !== request.current) return;
        const msg = errorMessage(e, "Couldn't load records.");
        setLoadError(msg);
        if (!firstPage) toast(`Couldn't load records: ${msg}`);
      } finally {
        pending = false;
        if (r === request.current) {
          setLoading(false);
          setRetrying(false);
        }
      }
    };
    refreshRef.current = refresh;
    const visible = () => { if (document.visibilityState === "visible") void refresh(); };
    void refresh();
    const timer = setInterval(visible, 15_000);
    window.addEventListener("focus", visible);
    document.addEventListener("visibilitychange", visible);
    return () => {
      request.current++;
      refreshRef.current = null;
      clearInterval(timer);
      window.removeEventListener("focus", visible);
      document.removeEventListener("visibilitychange", visible);
    };
  }, [app.id, app.revision, invalidRange, pageLoader, query, version]);

  const retry = () => {
    if (retrying) return;
    setRetrying(true);
    setLoading(true);
    void refreshRef.current?.();
  };

  const more = () => pageLoader.loadMore(next);
  const eventName = (id: string) => events.find((e) => e.id === id)?.name ?? "the selected event";

  const exportCsv = async () => {
    try {
      const where = await api.exportMiniAppRecords(app.id, app.name, { ...query, after: null, limit: null });
      const only = eventId ? ` for ${eventName(eventId)}` : "";
      if (where) toast(`Exported ${total} ${total === 1 ? "record" : "records"}${only} to ${where}`);
    } catch (e) {
      toast(`Couldn't export: ${e}`);
    }
  };

  const scopes = csvScopes({ search, from, to, source, eventName: eventId ? eventName(eventId) : null, total });
  // The summary counts, as Overview exports them, for these dates (#405).
  const exportSummary = async () => {
    try {
      const data = await api.miniAppSummary(app.id, { ...localDateRange(from, to), groupBy: null, groupValue: null, timeZone: localTimeZone() });
      if (data.totals.records === 0) {
        toast(scopes.summaryFilter === "all records" ? "No records yet to count." : `No records ${scopes.summaryFilter} to count.`);
        return;
      }
      const where = await api.exportMiniAppOverview(app.name, overviewCsv(data, scopes.summaryFilter));
      if (where) toast(`Exported the summary counts to ${where}`);
    } catch (e) {
      toast(`Couldn't export: ${e}`);
    }
  };

  const remove = async (id: string) => {
    try {
      await api.deleteMiniAppRecord(id);
      setConfirming(null);
      useMiniApps.getState().recordsChanged();
    } catch (e) {
      toast(`Couldn't delete the record: ${e}`);
    }
  };

  const filtered = !!(search || from || to || source || eventId);
  const linkedEvents = events.filter((e) =>
    app.settings.event?.mode === "one" ? e.id === app.settings.event.eventId : app.settings.event?.eventIds.includes(e.id),
  );
  return (
    <div className="mini-app-pane flex flex-col gap-3">
      <RecordsFiltersBarView
        typed={typed}
        from={from}
        to={to}
        source={source}
        filtered={filtered}
        invalidRange={invalidRange}
        hasLoaded={hasLoaded}
        total={total}
        exportDisabled={invalidRange || total === 0 || loading || !!loadError || typed.trim() !== search || prevQuery.current !== query}
        onTypedChange={(value) => setFilters({ typed: value })}
        onFromChange={(value) => setFilters({ from: value })}
        onToChange={(value) => setFilters({ to: value })}
        onRangeChange={(nextFrom, nextTo) => setFilters({ from: nextFrom, to: nextTo })}
        onSourceChange={(value) => setFilters({ source: value })}
        eventId={eventId}
        eventOptions={linkedEvents.length > 1 || (eventId && !linkedEvents.some((e) => e.id === eventId))
          ? [...linkedEvents.map((e) => ({ id: e.id, name: e.name })), ...(eventId && !linkedEvents.some((e) => e.id === eventId) ? [{ id: eventId, name: eventName(eventId) }] : [])]
          : []}
        onEventChange={(value) => setFilters({ eventId: value })}
        onClear={() => useMiniApps.getState().clearRecordFilters(app.id)}
        onExport={() => void exportCsv()}
        csvScopes={scopes}
        summaryDisabled={invalidRange || !!loadError}
        onExportSummary={() => void exportSummary()}
      />
      <DateRangeStatus from={from} to={to} />

      {loadError && records.length > 0 && (
        <div className="flex items-center justify-between gap-3 rounded-lg border border-[var(--danger)]/40 bg-surface px-3 py-2 text-[12px]" role="alert">
          <span className="text-danger">Couldn't refresh records: {loadError}</span>
          <button type="button" className="btn h-7 shrink-0" disabled={retrying} onClick={retry}>
            {retrying ? "Retrying…" : "Retry"}
          </button>
        </div>
      )}

      {invalidRange || records.length === 0 ? (
        <RecordsEmptyView
          loading={loading}
          hasLoaded={hasLoaded}
          error={loadError}
          retrying={retrying}
          filtered={filtered}
          invalidRange={invalidRange}
          onRetry={retry}
        />
      ) : (
        <div className="mini-app-table-wrap">
          <table className="mini-app-table" aria-label="Records">
            <thead>
              <tr>
                <th>Confirmation</th>
                {oneEvent && <th>Event</th>}
                {fields.map((f) => (
                  <th key={f.name} title={f.name}>
                    {f.label}
                  </th>
                ))}
                {linked && <th>Status</th>}
                <th>Source</th>
                <th>Received</th>
                <th aria-label="Actions" />
              </tr>
            </thead>
            <tbody>
              {records.map((r) => {
                const values = (r.values ?? {}) as Record<string, JsonValue>;
                return (
                  <tr key={r.id}>
                    <td className="font-mono text-[11.5px]">{r.confirmation}</td>
                    {oneEvent && <td>{events.find((e) => e.id === r.eventId)?.name ?? ""}</td>}
                    {fields.map((f) => (
                      <td key={f.name} className="mini-app-cell">
                        {/* Two lines at most; View submission shows it all (#327). */}
                        <span className="mini-app-clip">{cellText(values[f.name])}</span>
                      </td>
                    ))}
                    {linked && (
                      <td className="whitespace-nowrap">
                        {r.status && (
                          <span className="mini-app-status" data-status={r.status} title={r.status === "confirmed" ? `${r.seats} ${r.seats === 1 ? "seat" : "seats"}` : undefined}>
                            {statusText(r)}
                          </span>
                        )}
                      </td>
                    )}
                    <td>
                      <span className="mini-app-source" data-source={r.source}>{recordSourceLabel(r.source)}</span>
                    </td>
                    <td className="whitespace-nowrap text-muted" title={new Date(r.createdAt).toLocaleString()}>
                      {relativeTime(r.createdAt)}
                    </td>
                    <td className="w-0 whitespace-nowrap">
                      <span className="flex items-center gap-1">
                      <button
                        ref={(el) => {
                          if (el) viewButtons.current.set(r.id, el);
                          else viewButtons.current.delete(r.id);
                        }}
                        type="button"
                        className="mini-app-view"
                        aria-label={`View submission ${r.confirmation}`}
                        aria-haspopup="dialog"
                        onClick={() => setViewing(r.id)}
                        data-view-record={r.id}
                      >
                        View
                      </button>
                      {confirming === r.id ? (
                        <span className="flex items-center gap-1">
                          <button className="rounded bg-[var(--danger)] px-1.5 text-[11px] font-medium text-white" onClick={() => void remove(r.id)}>
                            Delete
                          </button>
                          <button className="text-[11px] text-muted hover:text-text" onClick={() => setConfirming(null)}>
                            Keep
                          </button>
                        </span>
                      ) : (
                        <button
                          className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text"
                          title="Delete this record"
                          onClick={() => setConfirming(r.id)}
                        >
                          <Trash2 size={12} />
                        </button>
                      )}
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      {viewing && records.some((r) => r.id === viewing) && (
        <RecordDetailView
          record={records.find((r) => r.id === viewing)!}
          fields={fields}
          eventName={(id) => events.find((e) => e.id === id)?.name ?? null}
          onClose={closeViewing}
        />
      )}
      {next && (
        <div className="flex justify-center">
          <button className="routine-secondary" disabled={loadingMore} onClick={() => void more()}>
            {loadingMore ? "Loading…" : `Show more (${total - records.length} more)`}
          </button>
        </div>
      )}
    </div>
  );
}

/** One submission in full, in a drawer beside Records: its rows stay as they
 * were, filters and scroll included (#327). */
export function RecordDetailView({
  record: r,
  fields,
  eventName,
  onClose,
}: {
  record: MiniAppRecord;
  fields: RecordColumn[];
  eventName: (id: string) => string | null;
  onClose: () => void;
}) {
  const closeRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    closeRef.current?.focus();
    // Capture: Escape closes the drawer before anything else hears it.
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || modalOpen()) return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [onClose]);
  const values = (r.values ?? {}) as Record<string, JsonValue>;
  const event = r.eventId ? eventName(r.eventId) : null;
  return (
    <aside className="record-drawer" role="dialog" aria-modal="false" aria-label={`Submission ${r.confirmation}`} data-record-drawer>
      <div className="flex h-11 shrink-0 items-center gap-2 border-b border-line px-4">
        <span className="font-mono text-[12.5px] font-medium">{r.confirmation}</span>
        <span className="mini-app-source" data-source={r.source}>{recordSourceLabel(r.source)}</span>
        <span className="flex-1" />
        <button
          ref={closeRef}
          type="button"
          className="grid size-7 place-items-center rounded text-subtle hover:bg-hover hover:text-text"
          aria-label="Close submission"
          title="Close (Esc)"
          onClick={onClose}
        >
          <X size={14} />
        </button>
      </div>
      <dl className="record-drawer-body">
        <dt>Received</dt>
        <dd>{new Date(r.createdAt).toLocaleString()}</dd>
        {event && (
          <>
            <dt>Event</dt>
            <dd>{event}</dd>
          </>
        )}
        {r.status && (
          <>
            <dt>Status</dt>
            <dd>{statusText(r)}</dd>
          </>
        )}
        {fields.map((f) => (
          <div key={f.name} className="contents">
            <dt>{f.label}</dt>
            <dd className="whitespace-pre-wrap" data-record-value={f.name}>
              {cellText(values[f.name]) || <span className="text-subtle">No answer</span>}
            </dd>
          </div>
        ))}
      </dl>
    </aside>
  );
}

/** Persistent empty, loading, invalid-range, and load-error states for Mini App Records (#182, #218). */
export function RecordsEmptyView({
  loading,
  hasLoaded,
  error,
  retrying,
  filtered,
  invalidRange,
  onRetry,
}: {
  loading: boolean;
  hasLoaded: boolean;
  error: string | null;
  retrying: boolean;
  filtered: boolean;
  invalidRange?: boolean;
  onRetry: () => void;
}) {
  if (invalidRange) {
    return (
      <div className="mini-app-records-empty text-muted" data-records-invalid-range>
        Adjust the From or To date above, or clear the filters to see records.
      </div>
    );
  }
  if (error && !hasLoaded) {
    return (
      <div className="mini-app-records-empty flex flex-col items-center gap-2 px-4 text-muted" role="alert">
        <p className="font-medium text-text">Couldn't load records.</p>
        <p className="max-w-[420px]">{error}</p>
        <button type="button" className="btn mt-1" disabled={retrying} onClick={onRetry}>
          {retrying ? "Retrying…" : "Retry"}
        </button>
      </div>
    );
  }
  return (
    <div className="mini-app-records-empty text-muted">
      {loading || !hasLoaded ? "Loading…" : filtered ? "No records match." : "No records yet. Use Test form to add one."}
    </div>
  );
}

export function TryConfirmationView({
  done,
  workflowAnswers = false,
  onViewRecord,
  onAgain,
  onOpenShare,
}: {
  done: Submitted;
  /** It waits for a workflow result: live guests may see that, not this (#350). */
  workflowAnswers?: boolean;
  onViewRecord: (confirmation: string) => void;
  onAgain: () => void;
  /** Where the guest link is, to test exactly what guests see. */
  onOpenShare?: () => void;
}) {
  const full = done.record.status === "full" || done.record.status === "waitlisted";
  return (
    <div className="mt-4 flex flex-col gap-3" data-try-result>
      <div
        className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-line bg-surface px-3 py-2 text-[12px]"
        data-try-practice-banner
      >
        <div className="min-w-0">
          <p className="font-medium text-text">Practice submission saved</p>
          <p className="text-[11.5px] text-muted" data-try-result-note>
            {workflowAnswers ? (
              <>
                Saved in Records as practice. Below is the form's confirmation. A published workflow can answer live guests
                instead, so they may see its result.
                {onOpenShare && (
                  <>
                    {" "}To check exactly, submit on the guest link in{" "}
                    <button type="button" className="underline hover:text-text" onClick={onOpenShare} data-try-open-share>
                      Share
                    </button>
                    .
                  </>
                )}
              </>
            ) : (
              "Saved in Records as practice. Below is what guests see:"
            )}
          </p>
        </div>
        <button
          type="button"
          className="btn h-7 shrink-0 text-[11.5px]"
          onClick={() => onViewRecord(done.record.confirmation)}
          data-view-practice-record
        >
          View practice record
        </button>
      </div>
      <div className={clsx(full ? "mini-app-full" : "mini-app-thanks", "!mt-0")} data-try-thanks data-status={done.record.status ?? undefined}>
        <p className="whitespace-pre-wrap">{done.message}</p>
        {/* The number once: only when the message doesn't already say it (#364). */}
        {!done.message.includes(done.record.confirmation) && (
          <p className="mt-2 font-mono text-[12px] text-muted" data-try-confirmation>{done.record.confirmation}</p>
        )}
        <button className="btn mt-3" onClick={onAgain}>
          Submit another
        </button>
      </div>
    </div>
  );
}

function TestForm({ app, onClose }: { app: MiniAppDraft; onClose: () => void }) {
  const all = useMemo(() => formFields(app.fields), [app.fields]);
  const fields = all.filter((f) => f.type !== "hidden");
  const events = useEvents((s) => s.list);
  const eventsLoaded = useEvents((s) => s.loaded);
  const published = useMiniApps((s) => s.saved?.id === app.id && s.saved.published);
  const link = app.settings.event ?? DEFAULT_SETTINGS.event;
  const pick = link.mode === "guest_picks" ? eventField(app.fields) : null;
  const options = useMemo(() => pickOptions(events, link, Date.now()), [events, link]);
  const one: Event | null = link.mode === "one" ? (events.find((e) => e.id === link.eventId) ?? null) : null;
  const missingOneEvent = link.mode === "one" && eventsLoaded && !one;
  const [typed, setTyped] = useState<Record<string, FieldValue>>({});
  const [tried, setTried] = useState(false);
  const [checkedFields, setCheckedFields] = useState<MiniAppDraft["fields"] | null>(null);
  const checked = checkedFields === app.fields;
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [done, setDone] = useState<Submitted | null>(null);
  // A practice record needs the saved form, so pending edits get written only after a yes (#399).
  const dirty = useMiniApps((s) => isDirty(s.draft, s.saved));
  const [confirmSave, setConfirmSave] = useState(false);
  const [focusInvalid, setFocusInvalid] = useState<{ field: string; seq: number } | null>(null);
  const formRef = useRef<HTMLFormElement>(null);
  useEffect(() => {
    void useEvents.getState().refresh();
  }, []);
  useEffect(() => {
    if (!focusInvalid || !formRef.current) return;
    const box = [...formRef.current.querySelectorAll<HTMLElement>("[data-try-field]")].find(
      (el) => el.dataset.tryField === focusInvalid.field,
    );
    if (!box) return;
    box.scrollIntoView({ block: "center", behavior: "instant" });
    const target = box.querySelector<HTMLElement>(
      "input:not([disabled]), textarea:not([disabled]), select:not([disabled]), button:not([disabled])",
    );
    target?.focus({ preventScroll: true });
  }, [focusInvalid]);
  const value = (name: string) => {
    const f = all.find((x) => x.name === name)!;
    // Hidden fields carry their test value, as a link would set them.
    const start = f.type === "hidden" ? f.value : f.type === "checkbox" ? false : "";
    return initialValue(f, Object.hasOwn(typed, name) ? typed[name] : start);
  };
  const errors = fields.map((f) => fieldError(f, value(f.name)));
  // **Refuse before submitting**: a full or closed event replaces the form.
  const refused =
    link.whenFull === "refuse" && one && (!one.open || one.seatsLeft === 0) ? fullMessage(one.name, one.open ? "no_seats" : "closed") : null;

  const test = async (practice: boolean, confirmed = false) => {
    setTried(true);
    setProblem(null);
    setCheckedFields(null);
    setConfirmSave(false);
    const bad = firstInvalidField(fields, errors);
    if (bad) {
      setFocusInvalid((prev) => ({ field: bad.name, seq: (prev?.seq ?? 0) + 1 }));
      return;
    }
    if (!practice) {
      setCheckedFields(app.fields);
      return;
    }
    if (busy || refused || missingOneEvent) return;
    if (dirty && !confirmed) {
      setConfirmSave(true);
      return;
    }
    const values: Record<string, JsonValue> = {};
    for (const f of all) values[f.name] = typedValue(f, value(f.name));
    setBusy(true);
    try {
      const store = useMiniApps.getState();
      if (store.currentId !== app.id || store.draft !== app) return;
      const saved = await store.save();
      const latest = useMiniApps.getState();
      if (!saved || latest.currentId !== app.id || isDirty(latest.draft, latest.saved)) {
        setProblem("Save the current form before saving a practice submission.");
        return;
      }
      setDone(await api.submitMiniApp(saved.id, values));
      useMiniApps.getState().recordsChanged();
    } catch (e) {
      setProblem(String(e));
    } finally {
      setBusy(false);
      void useEvents.getState().refresh();
    }
  };

  const again = () => {
    setTyped({});
    setTried(false);
    setCheckedFields(null);
    setDone(null);
    setProblem(null);
  };

  return (
    <aside className="mini-app-try" aria-label="Test form">
      <header className="flex h-10 shrink-0 items-center gap-2 border-b border-line px-4">
        <Play size={12} className="text-subtle" />
        <span className="text-[12.5px] font-medium">Test form</span>
        <span className="flex-1" />
        <button className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text" onClick={onClose} title="Close">
          <X size={13} />
        </button>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto p-4">
        <h2 className="text-[15px] font-semibold">{app.name}</h2>
        <p className="mt-1 text-[12px] text-muted">Check your answers here without saving anything.</p>
        {app.settings.description && <p className="mt-1 whitespace-pre-wrap text-[12.5px] text-muted">{app.settings.description}</p>}
        {one && (
          <div className="mini-app-event" data-try-event>
            <p className="font-medium">{one.name}</p>
            <p className="text-[12px] text-muted">{eventWhen(one)}</p>
            {one.location && <p className="text-[12px] text-muted">{one.location}</p>}
          </div>
        )}
        {missingOneEvent && !done && (
          <div className="mini-app-full" data-try-event-missing>
            <p>
              {link.eventId?.trim()
                ? "This form's event was deleted; pick another in its Settings."
                : "No event is selected for this form; pick one in its Settings."}
            </p>
          </div>
        )}
        {refused && !done && <div className="mini-app-full" data-try-refused><p>{refused}</p></div>}
        {done ? (
          <TryConfirmationView
            done={done}
            workflowAnswers={app.settings.respond === "with the result"}
            onViewRecord={(confirmation) => useMiniApps.getState().showRecord(confirmation)}
            onAgain={again}
            onOpenShare={published ? () => useMiniApps.getState().setTab("share") : undefined}
          />
        ) : (
          <form
            ref={formRef}
            className="mt-4 flex flex-col gap-3"
            noValidate
            onSubmit={(e) => {
              e.preventDefault();
              void test(false);
            }}
          >
            {fields.length === 0 && <p className="text-[12px] text-muted">This form has no fields yet. Add some under Fields.</p>}
            {fields.map((f, i) => (
              <div key={f.name} data-try-field={f.name}>
                {pick && f.name === pick.name ? (
                  <EventPicker
                    id={`try-${app.id?.slice(0, 8)}-${f.name}`}
                    label={f.label}
                    required={f.required}
                    options={options}
                    value={String(value(f.name) ?? "")}
                    error={tried ? errors[i] : null}
                    onChange={(v) => { setCheckedFields(null); setTyped((t) => ({ ...t, [f.name]: v })); }}
                  />
                ) : (
                  <FieldInput
                    idPrefix={`try-${app.id?.slice(0, 8)}`}
                    field={f}
                    value={value(f.name)}
                    error={tried ? errors[i] : null}
                    onChange={(v) => { setCheckedFields(null); setTyped((t) => ({ ...t, [f.name]: v })); }}
                  />
                )}
              </div>
            ))}
            {problem && (
              <p className="text-[12px] text-danger" role="alert">
                {problem}
              </p>
            )}
            {checked && <p role="status" className="mini-app-thanks">The answers look good. Nothing was saved.</p>}
            <div className="flex flex-col gap-2">
              <button type="submit" className="btn-primary self-start" disabled={busy} data-try-check>
                Check answers
              </button>
              <div className="mt-1 flex flex-col gap-1.5 border-t border-line pt-3" data-try-practice-save>
                <button
                  type="button"
                  className="btn self-start"
                  disabled={busy || !!refused || missingOneEvent || !eventsLoaded && link.mode !== "none"}
                  onClick={() => void test(true)}
                >
                  {busy ? "Sending…" : "Save practice submission"}
                </button>
                {confirmSave && dirty ? (
                  <div className="flex flex-col gap-1.5 rounded-lg border border-line p-2.5" role="alert" data-try-confirm-save>
                    <p className="text-[12px]">
                      This form has unsaved changes. A practice submission is saved against the saved form, so they would be saved too.
                    </p>
                    <div className="flex flex-wrap gap-2">
                      <button type="button" className="btn-primary whitespace-nowrap" disabled={busy} onClick={() => void test(true, true)} data-try-confirm-yes>
                        Save form and practice submission
                      </button>
                      <button type="button" className="btn" onClick={() => setConfirmSave(false)}>
                        Cancel
                      </button>
                    </div>
                  </div>
                ) : (
                  <p className="text-[11.5px] text-muted">
                    Saves a record marked as practice. It can take seats or start workflows.
                    {dirty && " Your unsaved form changes are saved only if you confirm."}
                  </p>
                )}
              </div>
            </div>
          </form>
        )}
      </div>
    </aside>
  );
}

/** **Duplicate** (#400): one separate copy, with no template or gallery in
 * between. Copies what is on screen, saving unsaved edits first as New
 * mini app does. */
function DuplicateDialog({ draft, onClose }: { draft: MiniAppDraft; onClose: () => void }) {
  const events = useEvents((s) => s.list);
  const [name, setName] = useState(`${draft.name} (copy)`);
  const [keepEvents, setKeepEvents] = useState(true);
  const [busy, setBusy] = useState(false);
  const link = draft.settings.event;
  const linked = linksEvents(draft.settings)
    ? events.filter((e) => (link.mode === "one" ? e.id === link.eventId : link.eventIds.includes(e.id))).map((e) => e.name)
    : [];
  useEffect(() => {
    void useEvents.getState().refresh();
  }, []);
  return (
    <DuplicateDialogView
      source={draft.name}
      name={name}
      linkedEvents={linksEvents(draft.settings) ? linked : null}
      keepEvents={keepEvents}
      hasAccessCode={!!draft.settings.accessCode.trim()}
      busy={busy}
      onNameChange={setName}
      onKeepEventsChange={setKeepEvents}
      onClose={onClose}
      onConfirm={async () => {
        setBusy(true);
        const copy = duplicateFrom(draft, { name, keepEvents });
        const ok = await useMiniApps.getState().create(copy);
        setBusy(false);
        if (ok) {
          toast(`Made “${copy.name}”, unpublished, with no records.`);
          onClose();
        }
      }}
    />
  );
}

export function DuplicateDialogView({
  source,
  name,
  linkedEvents,
  keepEvents,
  hasAccessCode,
  busy,
  onNameChange,
  onKeepEventsChange,
  onClose,
  onConfirm,
}: {
  source: string;
  name: string;
  /** Names of the events the form takes sign-ups for, or null when it links none. */
  linkedEvents: string[] | null;
  keepEvents: boolean;
  hasAccessCode: boolean;
  busy: boolean;
  onNameChange: (name: string) => void;
  onKeepEventsChange: (keep: boolean) => void;
  onClose: () => void;
  onConfirm: () => void | Promise<void>;
}) {
  const eventNames = linkedEvents?.length ? linkedEvents.map((n) => `“${n}”`).join(", ") : "its event";
  return (
    <ModalDialog label={`Duplicate ${source}`} width={440} className="gap-3 p-5" onClose={onClose}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy && name.trim()) void onConfirm();
        }}
        data-duplicate-dialog
      >
        <h2 className="text-[14px] font-semibold">Duplicate “{source}”</h2>
        <label className="flex flex-col gap-1">
          <span className="text-[11.5px] font-medium text-muted">Name of the copy</span>
          <input className="field" autoFocus data-modal-initial value={name} onChange={(e) => onNameChange(e.target.value)} />
        </label>
        <div className="grid grid-cols-2 gap-3 text-[12px]">
          <div data-duplicate-copied>
            <p className="mb-1 font-medium text-text">Copied</p>
            <ul className="flex flex-col gap-0.5 text-muted">
              <li>Questions</li>
              <li>Description, button and thank-you wording</li>
              <li>Confirmation numbers and limits</li>
            </ul>
          </div>
          <div data-duplicate-not-copied>
            <p className="mb-1 font-medium text-text">Not copied</p>
            <ul className="flex flex-col gap-0.5 text-muted">
              <li>Submissions</li>
              <li>The link: the copy gets its own</li>
              <li>Publishing: the copy starts off</li>
              {hasAccessCode && <li>The access code</li>}
              <li>Workflows that run on sign-ups</li>
            </ul>
          </div>
        </div>
        {linkedEvents && (
          <label className="flex items-start gap-2 rounded-md border border-line bg-[var(--bg)] px-3 py-2 text-[12px]" data-duplicate-keep-events>
            <input type="checkbox" className="mt-0.5" checked={keepEvents} onChange={(e) => onKeepEventsChange(e.target.checked)} />
            <span>
              <span className="font-medium text-text">Keep taking sign-ups for {eventNames}</span>
              <span className="block text-muted">
                {keepEvents
                  ? "Both forms then fill the same seats."
                  : "The copy asks for an event before guests can sign up."}
              </span>
            </span>
          </label>
        )}
        <div className="flex justify-end gap-2">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn-primary" disabled={busy || !name.trim()} data-duplicate-confirm>
            <CopyPlus size={12} className="mr-1.5" />
            {busy ? "Duplicating…" : "Duplicate"}
          </button>
        </div>
      </form>
    </ModalDialog>
  );
}

function DeleteDialog({ app, onClose }: { app: MiniApp; onClose: () => void }) {
  const [confirmed, setConfirmed] = useState<MiniAppDeleteState | null>(null);
  const [conflicts, setConflicts] = useState(0);
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let current = true;
    api.miniAppDeleteState(app.id).then((state) => {
      if (current) setConfirmed(state);
    }).catch(() => {
      if (current) setFailed(true);
    });
    return () => { current = false; };
  }, [app.id]);
  return (
    <DeleteDialogView
      name={app.name}
      records={confirmed?.records ?? null}
      conflicts={conflicts}
      failed={failed}
      busy={busy}
      onClose={onClose}
      onConfirm={async () => {
        if (!confirmed || busy) return;
        setBusy(true);
        const result = await useMiniApps.getState().remove(app.id, confirmed);
        if (result?.status === "deleted") onClose();
        if (result?.status === "changed") {
          setConfirmed(result.current);
          setConflicts((n) => n + 1);
        }
        setBusy(false);
      }}
    />
  );
}

export function DeleteDialogView({
  name,
  records: n,
  conflicts,
  failed,
  busy,
  onClose,
  onConfirm,
}: {
  name: string;
  records: number | null;
  conflicts: number;
  failed: boolean;
  busy: boolean;
  onClose: () => void;
  onConfirm: () => void | Promise<void>;
}) {
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => { if (conflicts) cancel.current?.focus(); }, [conflicts]);
  return (
    <ModalDialog label={`Delete ${name}`} width={420} className="gap-3 p-5" onClose={onClose}>
      <h2 className="text-[14px] font-semibold">Delete “{name}”?</h2>
      {conflicts > 0 && <p role="alert" className="text-[12.5px] text-danger">Records changed. Review the updated count and confirm again.</p>}
      <p className="text-[12.5px] text-muted">
        {failed ? "Couldn't check the records. Close this dialog and try again." : n === null ? "Checking records…" : n === 0
          ? "It has no records. Its fields and settings go with it."
          : `Its ${n === 1 ? "record goes" : `${n} records go`} with it. Export them as CSV first if you need them. This can't be undone.`}
      </p>
      <div className="flex justify-end gap-2">
        <button type="button" className="btn" ref={cancel} onClick={onClose} autoFocus data-modal-initial>
          Cancel
        </button>
        <button type="button" className="btn-danger" disabled={busy || n === null} onClick={() => void onConfirm()}>
          {!n ? "Delete" : `Delete with ${n} ${n === 1 ? "record" : "records"}`}
        </button>
      </div>
    </ModalDialog>
  );
}
