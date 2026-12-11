// One date, or date and time, field for the whole app (#347). It replaces the
// browser's `date` / `datetime-local` inputs, which look different on every
// platform and let a day outside `min`/`max` be picked. The text box still
// takes a typed date; the calendar beside it greys out and refuses days and
// times outside the limits, and highlights the range it belongs to.
import clsx from "clsx";
import { CalendarDays, ChevronLeft, ChevronRight } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  MONTH_NAMES,
  addDays,
  addMonths,
  clampTimeOnDay,
  dayAllowed,
  dayOf,
  dayText,
  formatPickerValue,
  localeWeekStart,
  monthGrid,
  parsePickerText,
  splitDay,
  timeOf,
  valueAllowed,
  weekdayNames,
  type PickerLimits,
  type PickerMode,
} from "../lib/date-picker";

const pad = (n: number) => String(n).padStart(2, "0");

function todayText(): string {
  const now = new Date();
  return dayText(now.getFullYear(), now.getMonth(), now.getDate());
}

function longDay(day: string): string {
  const d = splitDay(day)!;
  return new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long", year: "numeric", timeZone: "UTC" }).format(
    new Date(Date.UTC(d.year, d.month, d.date)),
  );
}

export type DateTimePickerProps = {
  value: string;
  onChange: (value: string) => void;
  mode: PickerMode;
  /** Names the text box, the calendar button and the calendar. */
  label: string;
  limits?: PickerLimits;
  /** The pair this field belongs to, highlighted in the calendar. */
  range?: { start?: string | null; end?: string | null };
  /** Shown under the calendar, so the times are read in the right zone. */
  timeZone?: string;
  /** Empty is a valid value (Opens, Closes, a filter). */
  clearable?: boolean;
  placeholder?: string;
  invalid?: boolean;
  className?: string;
  /** The time a picked day gets when the field has none yet. */
  defaultTime?: string;
};

export function DateTimePicker({
  value,
  onChange,
  mode,
  label,
  limits = {},
  range,
  timeZone,
  clearable = false,
  placeholder,
  invalid = false,
  className,
  defaultTime = "09:00",
}: DateTimePickerProps) {
  const id = useId();
  const wrap = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const grid = useRef<HTMLTableElement>(null);
  // While typing, the box holds what was typed; otherwise it shows the value.
  const [text, setText] = useState("");
  const [editing, setEditing] = useState(false);
  const [typeError, setTypeError] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const [focusDay, setFocusDay] = useState("");
  const pop = useRef<HTMLDivElement>(null);
  const [above, setAbove] = useState(false);

  // Open upwards when the calendar would run off the bottom of the window
  // and there is more room above the field.
  useLayoutEffect(() => {
    if (!open || !pop.current || !wrap.current) return;
    const field = wrap.current.getBoundingClientRect();
    const height = pop.current.offsetHeight + 8;
    const below = window.innerHeight - field.bottom;
    setAbove(below < height && field.top > below);
  }, [open, mode]);
  const weekStart = useMemo(() => localeWeekStart(), []);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!wrap.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [open]);

  // Keep keyboard focus on the focused day as it moves, also into another
  // month, where the day that had focus is no longer in the grid.
  const keyMoved = useRef(false);
  useEffect(() => {
    if (!open || !focusDay || !keyMoved.current) return;
    keyMoved.current = false;
    grid.current?.querySelector<HTMLButtonElement>(`[data-day="${focusDay}"]`)?.focus();
  }, [open, focusDay]);

  const stopEditing = () => {
    setEditing(false);
    setTypeError(null);
  };

  const commitText = (): boolean => {
    if (!editing) return true;
    const trimmed = text.trim();
    if (!trimmed || trimmed === formatPickerValue(value, mode)) {
      // Emptying a required field puts its value back.
      if (!trimmed && clearable && value) onChange("");
      stopEditing();
      return true;
    }
    const parsed = parsePickerText(trimmed, mode, timeOf(value) || defaultTime);
    if (!parsed) {
      setTypeError(mode === "date" ? "Type a date like 12 Jan 2027." : "Type a date and time like 12 Jan 2027, 19:00.");
      return false;
    }
    stopEditing();
    if (parsed !== value) onChange(parsed);
    return true;
  };

  const startDay = (): string => {
    const own = dayOf(value);
    if (own) return own;
    const near = dayOf(range?.start) || dayOf(limits.min) || todayText();
    const lo = dayOf(limits.min);
    return lo && near < lo ? lo : near;
  };

  const openCalendar = () => {
    setFocusDay(startDay());
    setOpen(true);
    requestAnimationFrame(() => grid.current?.querySelector<HTMLButtonElement>('[tabindex="0"]')?.focus());
  };

  const close = (refocus = true) => {
    setOpen(false);
    if (refocus) toggle.current?.focus();
  };

  const pickDay = (day: string) => {
    setFocusDay(day);
    if (!dayAllowed(day, limits, mode)) return;
    stopEditing();
    if (mode === "date") {
      onChange(day);
      close();
      return;
    }
    onChange(clampTimeOnDay(day, timeOf(value) || defaultTime, limits));
  };

  const view = splitDay(focusDay) ?? splitDay(todayText())!;
  const weeks = monthGrid(view.year, view.month, weekStart);
  const selected = dayOf(value);
  const rangeStart = dayOf(range?.start);
  const rangeEnd = dayOf(range?.end);
  const today = todayText();

  const onGridKey = (e: React.KeyboardEvent) => {
    const moves: Record<string, () => string> = {
      ArrowLeft: () => addDays(focusDay, -1),
      ArrowRight: () => addDays(focusDay, 1),
      ArrowUp: () => addDays(focusDay, -7),
      ArrowDown: () => addDays(focusDay, 7),
      PageUp: () => addMonths(focusDay, e.shiftKey ? -12 : -1),
      PageDown: () => addMonths(focusDay, e.shiftKey ? 12 : 1),
      Home: () => addDays(focusDay, -((new Date(`${focusDay}T00:00:00Z`).getUTCDay() - weekStart + 7) % 7)),
      End: () => addDays(focusDay, 6 - ((new Date(`${focusDay}T00:00:00Z`).getUTCDay() - weekStart + 7) % 7)),
    };
    const move = moves[e.key];
    if (move) {
      e.preventDefault();
      keyMoved.current = true;
      setFocusDay(move());
    }
  };

  const time = timeOf(value) || defaultTime;
  const [hour, minute] = time.split(":").map(Number);
  const minuteSteps = useMemo(() => {
    const steps = Array.from({ length: 12 }, (_, i) => i * 5);
    if (!steps.includes(minute)) steps.push(minute);
    return steps.sort((a, b) => a - b);
  }, [minute]);
  const setTime = (h: number, m: number) => {
    const day = selected || focusDay;
    if (!day) return;
    stopEditing();
    const next = `${day}T${pad(h)}:${pad(m)}`;
    onChange(valueAllowed(next, limits, "datetime") ? next : clampTimeOnDay(day, `${pad(h)}:${pad(m)}`, limits));
  };
  const timeDay = selected || focusDay;
  const hourAllowed = (h: number) => minuteSteps.some((m) => valueAllowed(`${timeDay}T${pad(h)}:${pad(m)}`, limits, "datetime"));

  const errorId = `${id}-error`;
  return (
    <div ref={wrap} className={clsx("dtp", className)} data-date-picker={label}>
      <div className={clsx("field dtp-field", (invalid || typeError) && "is-invalid")}>
        <input
          className="dtp-input"
          aria-label={label}
          aria-invalid={invalid || !!typeError || undefined}
          aria-describedby={typeError ? errorId : undefined}
          placeholder={placeholder ?? (mode === "date" ? "12 Jan 2027" : "12 Jan 2027, 19:00")}
          value={editing ? text : formatPickerValue(value, mode)}
          onChange={(e) => {
            setEditing(true);
            setText(e.target.value);
          }}
          onBlur={commitText}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              commitText();
            } else if (e.key === "ArrowDown" && e.altKey) {
              e.preventDefault();
              if (commitText()) openCalendar();
            } else if (e.key === "Escape" && editing) {
              stopEditing();
            }
          }}
        />
        <button
          ref={toggle}
          type="button"
          className="dtp-toggle"
          aria-label={`Choose ${label}`}
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={() => (open ? close() : openCalendar())}
        >
          <CalendarDays size={14} />
        </button>
      </div>
      {typeError && (
        <span id={errorId} className="dtp-type-error" role="alert">
          {typeError}
        </span>
      )}
      {open && (
        <div
          ref={pop}
          className={clsx("dtp-pop pop-in", above && "is-above")}
          role="dialog"
          aria-label={`${label} calendar`}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              close();
            }
          }}
        >
          <div className="dtp-head">
            <button type="button" className="dtp-nav" aria-label="Previous month" onClick={() => setFocusDay(addMonths(focusDay, -1))}>
              <ChevronLeft size={14} />
            </button>
            <select
              className="dtp-month"
              aria-label="Month"
              value={view.month}
              onChange={(e) => setFocusDay(addMonths(focusDay, Number(e.target.value) - view.month))}
            >
              {MONTH_NAMES.map((m, i) => (
                <option key={m} value={i}>
                  {m}
                </option>
              ))}
            </select>
            <input
              className="dtp-year"
              aria-label="Year"
              inputMode="numeric"
              value={view.year}
              onChange={(e) => {
                const year = Number(e.target.value);
                if (/^\d{4}$/.test(e.target.value) && year >= 1900 && year <= 2999) setFocusDay(addMonths(focusDay, (year - view.year) * 12));
              }}
            />
            <button type="button" className="dtp-nav" aria-label="Next month" onClick={() => setFocusDay(addMonths(focusDay, 1))}>
              <ChevronRight size={14} />
            </button>
          </div>
          <table ref={grid} className="dtp-grid" role="grid" aria-label={`${MONTH_NAMES[view.month]} ${view.year}`} onKeyDown={onGridKey}>
            <thead>
              <tr>
                {weekdayNames(weekStart).map((w) => (
                  <th key={w} scope="col" abbr={w}>
                    {w.slice(0, 2)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {weeks.map((week, i) => (
                <tr key={i}>
                  {week.map((day, j) => {
                    if (!day) return <td key={j} />;
                    const allowed = dayAllowed(day, limits, mode);
                    const inRange = !!rangeStart && !!rangeEnd && day >= rangeStart && day <= rangeEnd;
                    return (
                      <td key={day} role="gridcell" aria-selected={day === selected}>
                        <button
                          type="button"
                          data-day={day}
                          tabIndex={day === focusDay ? 0 : -1}
                          aria-label={longDay(day)}
                          aria-disabled={!allowed || undefined}
                          className={clsx(
                            "dtp-day",
                            day === selected && "is-selected",
                            inRange && "in-range",
                            day === rangeStart && "range-start",
                            day === rangeEnd && "range-end",
                            day === today && "is-today",
                          )}
                          onClick={() => pickDay(day)}
                        >
                          {Number(day.slice(8))}
                        </button>
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
          {mode === "datetime" && (
            <div className="dtp-time">
              <span className="text-[11.5px] text-muted">Time</span>
              <select className="dtp-select" aria-label="Hour" value={hour} disabled={!timeDay} onChange={(e) => setTime(Number(e.target.value), minute)}>
                {Array.from({ length: 24 }, (_, h) => (
                  <option key={h} value={h} disabled={!hourAllowed(h)}>
                    {pad(h)}
                  </option>
                ))}
              </select>
              <span aria-hidden>:</span>
              <select className="dtp-select" aria-label="Minute" value={minute} disabled={!timeDay} onChange={(e) => setTime(hour, Number(e.target.value))}>
                {minuteSteps.map((m) => (
                  <option key={m} value={m} disabled={!valueAllowed(`${timeDay}T${pad(hour)}:${pad(m)}`, limits, "datetime")}>
                    {pad(m)}
                  </option>
                ))}
              </select>
            </div>
          )}
          <div className="dtp-foot">
            {timeZone ? <span className="dtp-zone">{mode === "date" ? "Days" : "Times"} in {timeZone}</span> : <span />}
            <div className="flex items-center gap-1">
              {clearable && value && (
                <button
                  type="button"
                  className="dtp-text-btn"
                  onClick={() => {
                    stopEditing();
                    onChange("");
                    close();
                  }}
                >
                  Clear
                </button>
              )}
              <button type="button" className="dtp-text-btn is-primary" onClick={() => close()}>
                Done
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
