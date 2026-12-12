// The words guests read on a form's page: the intro above the questions, the
// submit button and the message after submitting. They are edited on the
// Form tab beside the questions (#393), so a change that spans the intro and
// a question needs no tab switch.
import { useEffect, useRef } from "react";
import { AlignLeft, MessageSquareText, MousePointerClick, Plus } from "lucide-react";
import type { MiniAppSettings } from "../lib/types";
import { DEFAULT_SETTINGS, useMiniApps } from "../store/miniApps";

/** A guest-facing part of the page that isn't a question. */
export type CopyPart = "intro" | "submit" | "thanks";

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
  return out.replace(/\{\{\s*confirmation\s*\}\}/g, example);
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

/** `Gala RSVP` → `GALA`, as the Rust side picks a prefix. */
export function defaultPrefix(name: string): string {
  const p = (name.trim().split(/\s+/)[0] ?? "").replace(/[^A-Za-z0-9]/g, "").slice(0, 6).toUpperCase();
  return p || "APP";
}

/** A confirmation number as this form gives them out: `VOLQA-7K3QX`. */
export function confirmationExample(name: string, s: MiniAppSettings): string {
  const prefix = s.confirmation.prefix.trim() || defaultPrefix(name);
  return s.confirmation.style === "in_order" ? `${prefix}-0042` : `${prefix}-7K3QX`;
}

/** **After submitting**: the message guests see, with buttons that insert
 * the confirmation number (and, for event forms, event details) so nobody
 * has to type template code, and a preview of what guests read (#289). */
export function ThanksMessageFieldView({
  value,
  onChange,
  eventLinked,
  example,
  autoFocus = false,
}: {
  value: string;
  onChange: (value: string) => void;
  eventLinked: boolean;
  example: string;
  autoFocus?: boolean;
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
      <textarea
        id="mini-app-thanks"
        ref={ref}
        className="field py-1.5"
        rows={3}
        value={value}
        autoFocus={autoFocus}
        onChange={(e) => onChange(e.target.value)}
      />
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

export const COPY_PARTS: Record<CopyPart, { title: string; icon: typeof AlignLeft }> = {
  intro: { title: "Intro", icon: AlignLeft },
  submit: { title: "Submit button", icon: MousePointerClick },
  thanks: { title: "After submitting", icon: MessageSquareText },
};

/** The side panel for a picked intro, button or thank-you message: the same
 * place a picked question is edited. */
export function GuestCopySettings({ part }: { part: CopyPart }) {
  const draft = useMiniApps((st) => st.draft)!;
  const s = draft.settings;
  const set = (patch: Partial<MiniAppSettings>) => useMiniApps.getState().edit({ settings: { ...s, ...patch } });
  const { title, icon: Icon } = COPY_PARTS[part];
  const input = useRef<HTMLInputElement & HTMLTextAreaElement>(null);
  useEffect(() => {
    input.current?.focus();
  }, [part]);
  return (
    <div className="flex flex-col gap-3 p-4" data-copy-settings={part}>
      <div className="flex items-center gap-2">
        <Icon size={14} className="text-subtle" />
        <span className="text-[13px] font-semibold">{title}</span>
      </div>
      {part === "intro" && (
        <label className="flex flex-col gap-1">
          <span className="text-[11.5px] font-medium text-muted">Intro</span>
          <textarea
            ref={input}
            className="field py-1.5"
            rows={5}
            placeholder="Optional. What the form is for, or anything guests should know first."
            value={s.description}
            onChange={(e) => set({ description: e.target.value })}
          />
          <span className="text-[11px] text-subtle">Shown above the questions.</span>
        </label>
      )}
      {part === "submit" && (
        <label className="flex flex-col gap-1">
          <span className="text-[11.5px] font-medium text-muted">Button text</span>
          <input
            ref={input}
            className="field"
            placeholder={DEFAULT_SETTINGS.submitLabel}
            value={s.submitLabel}
            onChange={(e) => set({ submitLabel: e.target.value })}
          />
          <span className="text-[11px] text-subtle">Left empty, the button says “{DEFAULT_SETTINGS.submitLabel}”.</span>
        </label>
      )}
      {part === "thanks" && (
        <ThanksMessageFieldView
          value={s.thanks}
          onChange={(thanks) => set({ thanks })}
          eventLinked={(s.event ?? DEFAULT_SETTINGS.event).mode !== "none"}
          example={confirmationExample(draft.name, s)}
          autoFocus
        />
      )}
      <p className="text-[11px] text-subtle">
        Access code, publishing and limits stay under{" "}
        <button type="button" className="underline hover:text-text" onClick={() => useMiniApps.getState().setTab("settings")}>
          Settings
        </button>
        .
      </p>
    </div>
  );
}
