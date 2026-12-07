// **New mini app** (docs/MINI-APPS-PLAN.md, Phase 2): a gallery of
// **Blank**, the built-in templates and the user's own (**Yours**), with a
// preview of the picked one. A template linked to events asks which ones,
// since events belong to the user, not the template. Yours can be renamed
// or deleted here.
import { useEffect, useMemo, useState } from "react";
import { Check, FilePlus2, LayoutTemplate, Pencil, Trash2, X } from "lucide-react";
import clsx from "clsx";
import { api } from "../lib/ipc";
import { formFields, initialValue } from "../lib/form-fields";
import { eventWhen, pickOptions, seatsText } from "../lib/events";
import { BUILTIN_TEMPLATES, templateSettings } from "../lib/mini-app-templates";
import { asFields, isEventField } from "../lib/builder";
import type { JsonValue, MiniAppSettings, MiniAppTemplate } from "../lib/types";
import { FieldInput } from "../preview/InputForm";
import { EventPicker } from "./MiniAppEventPicker";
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

export function MiniAppGallery({ onClose }: { onClose: () => void }) {
  const [yours, setYours] = useState<MiniAppTemplate[]>([]);
  const [picked, setPicked] = useState("rsvp");
  const [name, setName] = useState<string | null>(null);
  const [eventIds, setEventIds] = useState<string[]>([]);
  const [eventId, setEventId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const events = useEvents((s) => s.list);

  const reload = () =>
    api
      .listMiniAppTemplates()
      .then((l) => setYours(l.yours))
      .catch((e) => toast(`Couldn't load your templates: ${e}`));
  useEffect(() => {
    void reload();
    void useEvents.getState().refresh();
  }, []);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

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

  const create = async () => {
    setBusy(true);
    const settings: MiniAppSettings = {
      ...choice.settings,
      event: { ...choice.settings.event, eventIds: mode === "guest_picks" ? eventIds : [], eventId: mode === "one" ? eventId : null },
    };
    const ok = await useMiniApps.getState().create({ name: (name ?? choice.name).trim() || choice.name, fields: choice.fields, settings });
    setBusy(false);
    if (ok) onClose();
  };

  const pick = (id: string) => {
    setPicked(id);
    setName(null);
  };

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-[var(--overlay)] p-6" onMouseDown={onClose}>
      <div
        role="dialog"
        aria-modal="true"
        aria-label="New mini app"
        onMouseDown={(e) => e.stopPropagation()}
        className="pop-in flex h-[600px] max-h-full w-[900px] max-w-full flex-col overflow-hidden rounded-xl border border-line bg-surface shadow-pop"
      >
        <header className="flex h-11 shrink-0 items-center gap-2 border-b border-line px-4">
          <LayoutTemplate size={14} className="text-subtle" />
          <h2 className="text-[13.5px] font-semibold">New mini app</h2>
          <span className="text-[12px] text-muted">Start blank or from a template</span>
          <span className="flex-1" />
          <button className="grid size-6 place-items-center rounded text-subtle hover:bg-hover hover:text-text" onClick={onClose} aria-label="Close">
            <X size={13} />
          </button>
        </header>
        <div className="flex min-h-0 flex-1">
          <nav className="gallery-list" aria-label="Templates">
            {[BLANK, ...BUILTIN].map((c) => (
              <GalleryItem key={c.id} choice={c} on={c.id === choice.id} onPick={() => pick(c.id)} />
            ))}
            <div className="builder-heading mt-3">Yours</div>
            {mine.length === 0 && <p className="px-2 text-[11.5px] text-subtle">Save a mini app's fields as a template from its Fields tab.</p>}
            {mine.map((c) => (
              <GalleryItem
                key={c.id}
                choice={c}
                on={c.id === choice.id}
                onPick={() => pick(c.id)}
                onRename={async (n) => {
                  try {
                    await api.renameMiniAppTemplate(c.yours!.id, n);
                    await reload();
                  } catch (e) {
                    toast(`Couldn't rename: ${e}`);
                  }
                }}
                onDelete={async () => {
                  try {
                    await api.deleteMiniAppTemplate(c.yours!.id);
                    if (picked === c.id) pick("rsvp");
                    await reload();
                  } catch (e) {
                    toast(`Couldn't delete: ${e}`);
                  }
                }}
              />
            ))}
          </nav>
          <section className="flex min-w-0 flex-1 flex-col" aria-label={`${choice.name} preview`}>
            <div className="flex flex-col gap-3 border-b border-line p-4">
              <label className="flex flex-col gap-1">
                <span className="text-[11.5px] font-medium text-muted">Name</span>
                <input className="field" data-gallery-name value={name ?? (choice.id === "blank" ? "" : choice.name)} placeholder="Untitled mini app" onChange={(e) => setName(e.target.value)} />
              </label>
              {mode === "guest_picks" && (
                <div className="flex flex-col gap-1" role="group" aria-label="Events guests may pick" data-gallery-events>
                  <span className="text-[11.5px] font-medium text-muted">Which events can guests pick?</span>
                  {events.length === 0 && <p className="text-[12px] text-muted">No events yet. Link them later in the Event field's settings.</p>}
                  {events.map((e) => (
                    <label key={e.id} className="flex items-center gap-2 text-[12px]">
                      <input
                        type="checkbox"
                        checked={eventIds.includes(e.id)}
                        onChange={(x) => setEventIds((ids) => (x.target.checked ? [...ids.filter((i) => i !== e.id), e.id] : ids.filter((i) => i !== e.id)))}
                      />
                      <span className="font-medium">{e.name}</span>
                      <span className="text-subtle">{eventWhen(e).split(" – ")[0]}</span>
                      <span className="ml-auto tabular-nums text-subtle">{seatsText(e)}</span>
                    </label>
                  ))}
                </div>
              )}
              {mode === "one" && (
                <label className="flex flex-col gap-1">
                  <span className="text-[11.5px] font-medium text-muted">Which event is it for?</span>
                  <select className="field" value={eventId ?? ""} onChange={(e) => setEventId(e.target.value || null)}>
                    <option value="">{events.length ? "Pick an event" : "No events yet: pick one later in Settings"}</option>
                    {events.map((e) => (
                      <option key={e.id} value={e.id}>
                        {e.name} · {eventWhen(e).split(" – ")[0]}
                      </option>
                    ))}
                  </select>
                </label>
              )}
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto bg-[var(--bg)] p-5">
              <Preview choice={choice} eventIds={eventIds} />
            </div>
            <footer className="flex h-12 shrink-0 items-center justify-end gap-2 border-t border-line px-4">
              <button className="btn" onClick={onClose}>
                Cancel
              </button>
              <button className="btn-primary" disabled={busy} onClick={() => void create()} data-gallery-create>
                <FilePlus2 size={13} className="mr-1.5" />
                {choice.id === "blank" ? "Create blank" : `Create from ${choice.name}`}
              </button>
            </footer>
          </section>
        </div>
      </div>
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
        <input className="field h-7 min-w-0 flex-1" autoFocus aria-label="Template name" value={renaming} onChange={(e) => setRenaming(e.target.value)} onKeyDown={(e) => e.key === "Escape" && (e.stopPropagation(), setRenaming(null))} />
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

/** The picked template's form, as a guest will see it. */
function Preview({ choice, eventIds }: { choice: Choice; eventIds: string[] }) {
  const events = useEvents((s) => s.list);
  const raw = asFields(choice.fields as JsonValue);
  const fields = useMemo(() => formFields(choice.fields as JsonValue).filter((f) => f.type !== "hidden"), [choice.fields]);
  const eventKeys = new Set(raw.filter(isEventField).map((f) => String(f.name ?? "")));
  const options = pickOptions(events, { ...choice.settings.event, eventIds }, Date.now());
  return (
    <div className={clsx("builder-page mx-auto max-w-[460px]")} inert data-gallery-preview>
      <h3 className="text-[15px] font-semibold">{choice.id === "blank" ? "Untitled mini app" : choice.name}</h3>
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
      <button type="button" className="btn-primary mt-4">
        {choice.settings.submitLabel || "Submit"}
      </button>
    </div>
  );
}
