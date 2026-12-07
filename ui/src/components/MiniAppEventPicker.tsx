// The **Event** field as a guest sees it, shared by **Try it** and the
// builder's form (docs/MINI-APPS-PLAN.md, Phases 1b and 2).
import type { pickOptions } from "../lib/events";

/** The **Event** field: the ticked events still open for registration,
 * with "N seats left" when few are; a full one stays listed as "Full" and
 * can't be picked. */
export function EventPicker({
  id,
  label,
  required,
  options,
  value,
  error,
  onChange,
}: {
  id: string;
  label: string;
  required: boolean;
  options: ReturnType<typeof pickOptions>;
  value: string;
  error: string | null;
  onChange: (v: string) => void;
}) {
  return (
    <label htmlFor={id} className="flex flex-col gap-1">
      <span className="text-[12px] font-medium">
        {label}{" "}
        {required && (
          <span className="text-[var(--danger)]" aria-hidden>
            *
          </span>
        )}
      </span>
      <select id={id} className="field" value={value} aria-invalid={!!error} onChange={(e) => onChange(e.target.value)} data-event-picker>
        <option value="">{options.length ? "Pick an event" : "No events are taking sign-ups"}</option>
        {options.map((o) => (
          <option key={o.id} value={o.id} disabled={o.full}>
            {o.label}
          </option>
        ))}
      </select>
      {error && <span className="text-[11.5px] text-[var(--danger)]">{error}</span>}
    </label>
  );
}
