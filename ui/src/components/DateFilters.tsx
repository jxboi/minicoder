import { CircleAlert } from "lucide-react";
import { DateTimePicker } from "./DateTimePicker";
import { datePresetOf, datePresetRange, invalidDateRangeMessage, isInvalidDateRange, type DatePreset } from "../lib/local-date-range";

/** Shared From/To day pickers keeping the exact accessible labels and invalid-range flags (#218, #219, #347). */
export function DateRangeInputs({
  from,
  to,
  onFromChange,
  onToChange,
}: {
  from: string;
  to: string;
  onFromChange: (value: string) => void;
  onToChange: (value: string) => void;
}) {
  const invalid = isInvalidDateRange(from, to);
  return (
    <>
      <div className="flex items-center gap-1.5 text-[11.5px] text-muted">
        <span aria-hidden>From</span>
        <DateTimePicker
          className="w-[168px] text-[12px] text-[var(--text)]"
          label="From"
          mode="date"
          clearable
          placeholder="Any day"
          value={from}
          limits={{ max: to || null }}
          range={{ start: from, end: to }}
          invalid={invalid}
          onChange={onFromChange}
        />
      </div>
      <div className="flex items-center gap-1.5 text-[11.5px] text-muted">
        <span aria-hidden>To</span>
        <DateTimePicker
          className="w-[168px] text-[12px] text-[var(--text)]"
          label="To"
          mode="date"
          clearable
          placeholder="Any day"
          value={to}
          limits={{ min: from || null }}
          range={{ start: from, end: to }}
          invalid={invalid}
          onChange={onToChange}
        />
      </div>
    </>
  );
}

/** Quick **Today** / **Last 7 days** presets beside the Custom From/To inputs (#264).
 * Sets both dates at once; never touches the other filters. */
export function DatePresetSelect({
  from,
  to,
  onRangeChange,
}: {
  from: string;
  to: string;
  onRangeChange: (from: string, to: string) => void;
}) {
  const preset = datePresetOf(from, to);
  return (
    <label className="flex items-center gap-1.5 text-[11.5px] text-muted">
      Dates
      <select
        className="field h-7"
        aria-label="Date preset"
        value={preset}
        onChange={(e) => {
          const next = e.currentTarget.value as DatePreset;
          if (next === "any") onRangeChange("", "");
          else if (next === "today" || next === "last7") {
            const range = datePresetRange(next);
            onRangeChange(range.from, range.to);
          }
        }}
      >
        <option value="any">Any time</option>
        <option value="today">Today</option>
        <option value="last7">Last 7 days</option>
        <option value="custom" disabled={preset !== "custom"}>Custom</option>
      </select>
    </label>
  );
}

/** The reversed-range alert under the date controls (#218). A valid range
 * says nothing more: the pickers already spell the dates out (#361). */
export function DateRangeStatus({ from, to, locale }: { from: string; to: string; locale?: string }) {
  const error = invalidDateRangeMessage(from, to, locale);
  if (!error) return null;
  return (
    <p className="flex items-center gap-1.5 text-[11.5px] text-[var(--danger)]" role="alert" data-date-range-error>
      <CircleAlert size={12} className="shrink-0" />
      <span>{error}</span>
    </p>
  );
}
