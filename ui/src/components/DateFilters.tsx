import clsx from "clsx";
import { CalendarDays, CircleAlert } from "lucide-react";
import { formatDateFilterSummary, invalidDateRangeMessage, isInvalidDateRange } from "../lib/local-date-range";

/** Shared From/To native calendar inputs preserving exact accessible labels and invalid-range flags (#218, #219). */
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
      <label className="flex items-center gap-1.5 text-[11.5px] text-muted">
        From
        <input
          className={clsx("field h-7 w-[136px]", invalid && "is-invalid")}
          type="date"
          aria-label="From"
          aria-invalid={invalid || undefined}
          value={from}
          onChange={(e) => onFromChange(e.target.value)}
        />
      </label>
      <label className="flex items-center gap-1.5 text-[11.5px] text-muted">
        To
        <input
          className={clsx("field h-7 w-[136px]", invalid && "is-invalid")}
          type="date"
          aria-label="To"
          aria-invalid={invalid || undefined}
          value={to}
          onChange={(e) => onToChange(e.target.value)}
        />
      </label>
    </>
  );
}

/** Visible spelled-out month summary or reversed-range alert beside/under the date controls (#218, #219). */
export function DateRangeStatus({ from, to, locale }: { from: string; to: string; locale?: string }) {
  const error = invalidDateRangeMessage(from, to, locale);
  if (error) {
    return (
      <p className="flex items-center gap-1.5 text-[11.5px] text-[var(--danger)]" role="alert" data-date-range-error>
        <CircleAlert size={12} className="shrink-0" />
        <span>{error}</span>
      </p>
    );
  }
  const summary = formatDateFilterSummary(from, to, locale);
  if (!summary) return null;
  return (
    <p className="flex items-center gap-1.5 text-[11.5px] text-muted" data-date-summary>
      <CalendarDays size={12} className="shrink-0 text-subtle" />
      <span>{summary}</span>
    </p>
  );
}
