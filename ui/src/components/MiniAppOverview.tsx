// A mini app's **Overview** (docs/MINI-APPS-PLAN.md, Phase 1c): how many
// have signed up. Totals, records per day split by source, counts per
// answer, seats per linked event and the newest records, all counted by
// the store (`mini_app_summary`) for the date range and group picked here.
// It only reads: nothing on this tab changes a record.
import { isInvalidDateRange, localDateRange } from "../lib/local-date-range";
import { DateRangeInputs, DateRangeStatus } from "./DateFilters";
import { useEffect, useMemo, useRef, useState } from "react";
import { ChartNoAxesColumn, Download, ExternalLink, Play, X } from "lucide-react";
import clsx from "clsx";
import { RECORD_SOURCE_LABEL, recordSourceLabel } from "../lib/record-sources";
import { api } from "../lib/ipc";
import { cellText, statusText } from "../lib/csv";
import { eventWhen, localTimeZone } from "../lib/events";
import { formFields } from "../lib/form-fields";
import { amount, overviewCsv } from "../lib/overview";
import type { EventSeats, JsonValue, MiniApp, MiniAppOverview as Overview, MiniAppRecord, SummaryBucket, SummaryQuery } from "../lib/types";
import { relativeTime } from "../preview/History";
import { openRun } from "../store/preview";
import { useMiniApps } from "../store/miniApps";
import { useApp } from "../store/app";
import { toast } from "../store/toast";

/** How often it refreshes while visible, and for a minute after a
 * submission it caused. */
const POLL_MS = 15_000;
const FAST_MS = 4_000;
const FAST_FOR_MS = 60_000;

/** A `YYYY-MM-DD` day as local midnight, in ms. */

const SOURCES = [
  { key: "page", label: RECORD_SOURCE_LABEL.page },
  { key: "practice", label: RECORD_SOURCE_LABEL.practice },
  { key: "workflow", label: RECORD_SOURCE_LABEL.workflow },
  { key: "import", label: RECORD_SOURCE_LABEL.import },
] as const;

/** A form with no records at all, and no filters: one next step in place of
 * an empty chart and zero tiles (#276). Filtered-to-nothing results keep the
 * regular overview and its Clear action. */
export function isUnusedOverview(app: Pick<MiniApp, "records">, data: Pick<Overview, "totals" | "groupValue">, filtered: boolean): boolean {
  return !filtered && data.groupValue == null && app.records === 0 && data.totals.records === 0;
}

export function OverviewEmptyView({ published, onTestForm }: { published: boolean; onTestForm?: () => void }) {
  return (
    <section className="overview-empty" aria-label="No records yet" data-overview-empty>
      <div className="grid size-9 place-items-center rounded-lg border border-line bg-surface text-subtle">
        <ChartNoAxesColumn size={16} />
      </div>
      <p className="text-[14px] font-medium">No records yet</p>
      <p className="max-w-[380px] text-muted">
        {published
          ? "Answers from its page show up here as charts, counts and the latest records. Test the form to see how one looks."
          : "Test the form to add a practice record and see how answers show up here. Publish it when it's ready to share."}
      </p>
      {onTestForm && (
        <button type="button" className="btn-primary mt-1" onClick={onTestForm} data-overview-test-form>
          <Play size={12} className="mr-1.5" /> Test form
        </button>
      )}
    </section>
  );
}

/** Overview's group key for the linked event (`flow_app::overview::GROUP_EVENT`). */
const GROUP_EVENT = "@event";

export function MiniAppOverview({
  app,
  onTestForm,
  onUnusedChange,
}: {
  app: MiniApp;
  onTestForm?: () => void;
  /** Whether the unused-form next step (with its own Test form) is showing (#344). */
  onUnusedChange?: (unused: boolean) => void;
}) {
  const version = useMiniApps((s) => s.recordsVersion);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  // null: the default grouping; "": none.
  const [groupBy, setGroupBy] = useState<string | null>(null);
  const [groupValue, setGroupValue] = useState<string | null>(null);
  const [summary, setSummary] = useState<{
    appId: string;
    query: SummaryQuery;
    data: Overview | null;
    failed: string | null;
  } | null>(null);
  const request = useRef(0);
  const fastUntil = useRef(0);

  useEffect(() => {
    setGroupBy(null);
    setGroupValue(null);
  }, [app.id]);

  const invalidRange = isInvalidDateRange(from, to);
  const query = useMemo<SummaryQuery>(() => ({
    ...localDateRange(from, to), groupBy, groupValue, timeZone: localTimeZone(),
  }), [from, to, groupBy, groupValue]);
  const matching = summary?.appId === app.id && summary.query === query ? summary : null;
  const data = matching?.data ?? null;
  const failed = matching?.failed ?? null;
  const grouping = summary?.appId === app.id ? summary.data : null;

  // Refresh on opening, when the query changes, every 15 s while visible
  // (4 s for a minute after a submission), and when the window comes back.
  useEffect(() => {
    if (invalidRange) return;
    const load = () => {
      const r = ++request.current;
      api
        .miniAppSummary(app.id, query)
        .then((o) => {
          if (r !== request.current) return;
          setSummary({ appId: app.id, query, data: o, failed: null });
        })
        .catch((e) => {
          if (r !== request.current) return;
          setSummary((prev) => {
            if (prev?.appId === app.id && prev.query === query && prev.data) return prev;
            return { appId: app.id, query, data: null, failed: String(e) };
          });
        });
    };
    load();
    let timer: ReturnType<typeof setTimeout>;
    const tick = () => {
      timer = setTimeout(
        () => {
          if (document.visibilityState === "visible") load();
          tick();
        },
        Date.now() < fastUntil.current ? FAST_MS : POLL_MS,
      );
    };
    tick();
    const onVisible = () => document.visibilityState === "visible" && load();
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", load);
    return () => {
      request.current++;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", load);
    };
  }, [app.id, invalidRange, query, version]);

  // A record added from this window (Try it): poll fast for a minute, so
  // the run it starts and anything it adds show up.
  const firstVersion = useRef(version);
  useEffect(() => {
    if (version !== firstVersion.current) fastUntil.current = Date.now() + FAST_FOR_MS;
  }, [version]);

  const filtered = !!(from || to);
  const unused = !invalidRange && !!data && isUnusedOverview(app, data, filtered);
  useEffect(() => {
    onUnusedChange?.(unused);
  }, [unused, onUnusedChange]);
  useEffect(() => () => onUnusedChange?.(false), [onUnusedChange]);
  const hasFilters = filtered || (data?.groupValue != null);
  const filterText = [from && `from ${from}`, to && `to ${to}`, data?.groupBy && data.groupValue != null && `${data.groupBy.label}: ${data.groups.find((g) => g.value === data.groupValue)?.label ?? data.groupValue}`]
    .filter(Boolean)
    .join(", ") || "all records";

  const exportCsv = async () => {
    if (!data) return;
    try {
      const where = await api.exportMiniAppOverview(app.name, overviewCsv(data, filterText));
      if (where) toast(`Exported the overview to ${where}`);
    } catch (e) {
      toast(`Couldn't export: ${e}`);
    }
  };

  return (
    <div className="mini-app-pane flex flex-col gap-4" data-overview>
      <div className="flex flex-wrap items-center gap-2">
        <DateRangeInputs from={from} to={to} onFromChange={setFrom} onToChange={setTo} />
        {filtered && (
          <button
            className="btn h-7 text-[11.5px]"
            onClick={() => {
              setFrom("");
              setTo("");
            }}
          >
            <X size={11} /> Clear dates
          </button>
        )}
        {grouping && grouping.groupOptions.length > 0 && (
          <label className="ml-2 flex items-center gap-1.5 text-[11.5px] text-muted">
            Group by
            <select
              className="field h-7 w-[170px]"
              aria-label="Group by"
              value={groupBy ?? grouping.groupBy?.key ?? ""}
              onChange={(e) => {
                setGroupBy(e.target.value);
                setGroupValue(null);
              }}
            >
              <option value="">Nothing</option>
              {grouping.groupOptions.map((o) => (
                <option key={o.key} value={o.key}>
                  {o.label}
                </option>
              ))}
            </select>
          </label>
        )}
        <span className="flex-1" />
        <button className="btn h-7" onClick={() => void exportCsv()} disabled={invalidRange || !data || data.totals.records === 0} title="The counts per answer, with these filters">
          <Download size={12} /> Download summary CSV
        </button>
      </div>
      <DateRangeStatus from={from} to={to} />

      {invalidRange ? (
        <p className="text-[12px] text-muted" data-overview-invalid-range>
          Adjust the From or To date above, or use Clear dates to load the overview.
        </p>
      ) : failed && !data ? (
        <p className="text-[12px] text-danger">Couldn't load the overview: {failed}</p>
      ) : !data ? (
        <p className="text-[12px] text-muted">Loading…</p>
      ) : unused ? (
        <OverviewEmptyView published={app.published} onTestForm={onTestForm} />
      ) : (
        <>
          {data.groupBy && data.groups.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
            <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label={`Show one ${data.groupBy.label}`} data-groups>
              <GroupChip on={data.groupValue == null} onClick={() => setGroupValue(null)} label="All" count={data.groups.reduce((n, g) => n + g.records, 0)} multiple={data.breakdowns.find((b) => b.key === data.groupBy?.key)?.multiple} />
              {data.groups.map((g) => (
                <GroupChip
                  key={g.value}
                  on={data.groupValue === g.value}
                  onClick={() => setGroupValue(g.value)}
                  label={g.label}
                  count={g.records}
                  sum={data.countBy && g.countSum != null ? `${amount(g.countSum)} ${data.countBy.label.toLowerCase()}` : null}
                />
              ))}
            </div>
            {data.groupBy.key === GROUP_EVENT && data.groupValue && (
              <button
                type="button"
                className="btn h-7 text-[11.5px]"
                onClick={() => useMiniApps.getState().showEventRecords(data.groupValue!)}
                data-view-session-records
                title="Open Records with only this event's submissions"
              >
                View submissions
              </button>
            )}
            </div>
          )}
          <Totals data={data} />
          <Chart series={data.series} unit={data.unit} />
          {data.events.length > 0 && (
            <section className="flex flex-col gap-2" aria-label="Events and seats">
              <h3 className="overview-h">Events and seats</h3>
              <div className="overview-events">
                {data.events.map((e) => (
                  <EventCard key={e.event.id} seats={e} countLabel={data.countBy?.label ?? null} />
                ))}
              </div>
            </section>
          )}
          {data.breakdowns.length > 0 && (
            <section className="flex flex-col gap-2" aria-label="Answers">
              <h3 className="overview-h">Answers</h3>
              <div className="overview-breakdowns">
                {data.breakdowns.map((b) => {
                  const max = Math.max(1, ...b.values.map((v) => v.count));
                  return (
                    <div key={b.key} className="overview-card" data-breakdown={b.key}>
                      <p className="mb-2 text-[12.5px] font-medium">{b.label}</p>
                      {b.multiple && <p className="-mt-1.5 mb-2 text-[11px] text-subtle">Each ticked option counts once, so these can add up to more than the records.</p>}
                      {b.values.length === 0 && <p className="text-[12px] text-subtle">No records.</p>}
                      <ul className="flex flex-col gap-1">
                        {b.values.map((v) => (
                          <li key={v.value} className="overview-answer">
                            <span className={clsx("truncate", v.value === "" && "text-subtle")} title={v.label}>
                              {v.label}
                            </span>
                            <span className="overview-answer-track">
                              <span className="overview-answer-fill" style={{ width: `${(v.count / max) * 100}%` }} />
                            </span>
                            <span className="tabular-nums text-muted">{v.count}</span>
                          </li>
                        ))}
                      </ul>
                    </div>
                  );
                })}
              </div>
            </section>
          )}
          <LatestView
            app={app}
            records={data.latest}
            filtered={hasFilters}
            groupFiltered={data.groupValue != null}
            onOpenRecord={(confirmation) => useMiniApps.getState().showRecord(confirmation)}
            onOpenRun={(runId) => {
              useApp.getState().setMiniApps(false);
              void openRun(runId);
            }}
          />
        </>
      )}
    </div>
  );
}

function GroupChip({ on, onClick, label, count, sum, multiple }: { on: boolean; onClick: () => void; label: string; count: number; sum?: string | null; multiple?: boolean }) {
  return (
    <button type="button" role="radio" aria-checked={on} className={clsx("overview-chip", on && "is-on")} onClick={onClick} title={multiple && label === "All" ? "A record ticking several options counts in each" : undefined}>
      <span className="truncate">{label}</span>
      <span className="tabular-nums text-subtle">{count}</span>
      {sum && <span className="text-subtle">· {sum}</span>}
    </button>
  );
}

function Tile({ label, value, hint, data }: { label: string; value: string; hint?: string | null; data?: string }) {
  return (
    <div className="overview-tile" data-tile={data}>
      <span className="text-[11.5px] text-muted">{label}</span>
      <span className="text-[22px] font-semibold tabular-nums leading-tight">{value}</span>
      {hint && <span className="text-[11.5px] text-subtle">{hint}</span>}
    </div>
  );
}

function Totals({ data }: { data: Overview }) {
  const t = data.totals;
  const seated = data.events.length > 0 || t.confirmed + t.full + t.waitlisted > 0;
  return (
    <div className="overview-tiles" aria-label="Totals">
      <Tile
        label="Records"
        value={amount(t.records)}
        hint={data.countBy && t.countSum != null ? `${amount(t.countSum)} ${data.countBy.label.toLowerCase()}` : null}
        data="records"
      />
      <Tile label="New today" value={amount(t.today)} data="today" />
      <Tile label="Last 7 days" value={amount(t.week)} data="week" />
      <Tile label="Latest" value={t.latestAt == null ? "—" : relativeTime(t.latestAt)} hint={t.latestAt == null ? null : new Date(t.latestAt).toLocaleString()} data="latest" />
      {seated && <Tile label="Got a seat" value={amount(t.confirmed)} hint={t.full ? `${amount(t.full)} arrived full or closed` : "None turned away"} data="confirmed" />}
      {t.waitlisted > 0 && <Tile label="On the waitlist" value={amount(t.waitlisted)} hint="Waiting for a seat, in order" data="waitlisted" />}
    </div>
  );
}

const dayLabel = (ms: number) => new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short" });

/** Records per day (or week), stacked by source. Hovering a bar shows its
 * day and counts. */
export function Chart({ series, unit }: { series: SummaryBucket[]; unit: Overview["unit"] }) {
  const [hover, setHover] = useState<number | null>(null);
  const totals = series.map((b) => SOURCES.reduce((total, source) => total + b[source.key], 0));
  const max = Math.max(1, ...totals);
  // A round top for the scale: 1, 2, 5, 10, 20, 50…
  const top = [1, 2, 5].flatMap((m) => [1, 10, 100, 1000, 10000].map((p) => m * p)).sort((a, b) => a - b).find((n) => n >= max) ?? max;
  const shown = new Set(SOURCES.filter((s) => series.some((b) => b[s.key] > 0)).map((s) => s.key));
  const h = hover == null ? null : series[hover];
  const span = (b: SummaryBucket) => (unit === "week" ? `Week of ${dayLabel(b.start)}` : new Date(b.start).toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" }));
  return (
    <section className="overview-card flex flex-col gap-2" aria-label="Records over time" data-chart>
      <div className="flex items-center gap-3">
        <h3 className="overview-h">Records per {unit}</h3>
        <span className="flex-1" />
        {SOURCES.filter((s) => shown.has(s.key)).map((s) => (
          <span key={s.key} className="flex items-center gap-1.5 text-[11.5px] text-muted" data-legend-source={s.key}>
            <span className="overview-swatch" data-source={s.key} />
            {s.label}
          </span>
        ))}
      </div>
      <div className="overview-chart" onMouseLeave={() => setHover(null)}>
        <div className="overview-axis" aria-hidden>
          <span>{top}</span>
          <span>{top / 2}</span>
          <span>0</span>
        </div>
        <div className="overview-plot">
          <span className="overview-grid" style={{ top: 0 }} />
          <span className="overview-grid" style={{ top: "50%" }} />
          <div className="overview-bars">
            {series.map((b, i) => (
              <div
                key={b.start}
                className={clsx("overview-bar", hover === i && "is-hover")}
                onMouseEnter={() => setHover(i)}
                aria-label={`${span(b)}: ${totals[i]} records`}
                data-bar={i}
              >
                <div className="overview-stack" style={{ height: `${(totals[i] / top) * 100}%` }}>
                  {SOURCES.map((s) => b[s.key] > 0 && <span key={s.key} data-source={s.key} style={{ flexGrow: b[s.key] }} />)}
                </div>
              </div>
            ))}
          </div>
          {h && hover != null && (
            <div
              className="overview-tip"
              style={{
                left: `${((hover + 0.5) / series.length) * 100}%`,
                // Keep it inside the plot: near either edge it opens away from that edge.
                transform: (hover + 0.5) / series.length > 0.75 ? "translateX(calc(-100% - 8px))" : (hover + 0.5) / series.length < 0.25 ? "translateX(8px)" : undefined,
              }}
              role="tooltip"
              data-tip
            >
              <p className="font-medium">{span(h)}</p>
              <p className="tabular-nums">
                {totals[hover]} {totals[hover] === 1 ? "record" : "records"}
              </p>
              {SOURCES.filter((s) => h[s.key] > 0).map((s) => (
                <p key={s.key} className="flex items-center gap-1.5 tabular-nums text-muted">
                  <span className="overview-swatch" data-source={s.key} />
                  {s.label} {h[s.key]}
                </p>
              ))}
            </div>
          )}
        </div>
      </div>
      <div className="overview-xaxis" aria-hidden>
        <span>{series[0] && dayLabel(series[0].start)}</span>
        <span>{series.length > 2 && dayLabel(series[Math.floor(series.length / 2)].start)}</span>
        <span>{series.length > 1 && dayLabel(series[series.length - 1].start)}</span>
      </div>
    </section>
  );
}

function EventCard({ seats: s, countLabel }: { seats: EventSeats; countLabel: string | null }) {
  const e = s.event;
  const pct = e.quota ? Math.min(100, (e.seatsTaken / Math.max(1, e.quota)) * 100) : 0;
  const turned = s.noSeats + s.closed;
  return (
    <div className="overview-card flex flex-col gap-1.5" data-event-card={e.name}>
      <div className="flex items-baseline gap-2">
        <p className="truncate text-[13px] font-medium">{e.name}</p>
        {e.closed ? <span className="event-tag">Closed</span> : e.seatsLeft === 0 && <span className="event-tag" data-full>Full</span>}
      </div>
      <p className="text-[11.5px] text-subtle">{eventWhen(e)}</p>
      <p className="text-[18px] font-semibold tabular-nums" data-seats>
        {e.quota == null ? `${e.seatsTaken} seats taken` : `${e.seatsTaken} of ${e.quota} seats`}
      </p>
      {e.quota != null && (
        <span className="seats-track w-full">
          <span className={clsx("seats-fill", e.seatsTaken >= e.quota && "is-full")} style={{ width: `${pct}%` }} />
        </span>
      )}
      <p className="text-[11.5px] text-muted">
        {e.seatsLeft == null ? "No limit" : `${e.seatsLeft} ${e.seatsLeft === 1 ? "seat" : "seats"} left`}
        {" · "}
        {s.records} {s.records === 1 ? "record" : "records"} here
        {countLabel && s.countSum != null ? `, ${amount(s.countSum)} ${countLabel.toLowerCase()}` : ""}
      </p>
      {(e.overflowList || e.waitlisted > 0) && (
        <p className="text-[11.5px] text-[var(--accent)]" data-waitlisted>
          Waitlist ({e.waitlisted})
        </p>
      )}
      <p className={clsx("text-[11.5px]", turned ? "text-[var(--warn)]" : "text-subtle")} data-turned-away>
        {turned === 0
          ? "None arrived when it was full or closed"
          : `${turned} arrived when it was ${s.noSeats && s.closed ? `full (${s.noSeats}) or closed (${s.closed})` : s.noSeats ? "full" : "closed"}: told so`}
      </p>
    </div>
  );
}

/** The 10 newest: each opens its row in Records, and a workflow's record
 * its run. */
export function LatestView({
  app,
  records,
  filtered,
  groupFiltered = false,
  onOpenRecord,
  onOpenRun,
}: {
  app: MiniApp;
  records: MiniAppRecord[];
  filtered: boolean;
  /** A group chip other than All is on (#338). */
  groupFiltered?: boolean;
  onOpenRecord: (confirmation: string) => void;
  onOpenRun: (runId: string) => void;
}) {
  const fields = useMemo(() => formFields(app.fields).filter((f) => f.type !== "hidden").slice(0, 2), [app.fields]);
  return (
    <section className="flex flex-col gap-2" aria-label="Latest records">
      <h3 className="overview-h">Latest records</h3>
      {records.length === 0 ? (
        filtered || app.records > 0 ? (
          <p className="text-[12px] text-muted" data-latest-empty="filtered">
            No records match these filters.{" "}
            {/* One Clear dates action, beside the dates; a group resets with All (#338). */}
            {!filtered
              ? "Adjust the date range to see existing records."
              : groupFiltered
                ? "Choose All above to see every group, or use Clear dates beside the dates."
                : "Use Clear dates above, or adjust the date range."}
          </p>
        ) : (
          <p className="text-[12px] text-muted" data-latest-empty="empty">
            No records yet. Use Test form to add one.
          </p>
        )
      ) : (
        <div className="mini-app-table-wrap">
          <table className="mini-app-table" aria-label="Latest records">
            <tbody>
              {records.map((r) => {
                const values = (r.values ?? {}) as Record<string, JsonValue>;
                return (
                  <tr key={r.id} className="overview-row" onClick={() => onOpenRecord(r.confirmation)} title="Open this submission">
                    <td className="font-mono text-[11.5px]">
                      <button
                        type="button"
                        className="overview-open"
                        aria-label={`Open submission ${r.confirmation}`}
                        title="Open this submission"
                        onClick={(e) => {
                          e.stopPropagation();
                          onOpenRecord(r.confirmation);
                        }}
                      >
                        {r.confirmation}
                      </button>
                    </td>
                    {fields.map((f) => (
                      <td key={f.name} className="mini-app-cell">
                        {cellText(values[f.name])}
                      </td>
                    ))}
                    <td className="whitespace-nowrap">
                      {r.status && (
                        <span className="mini-app-status" data-status={r.status}>
                          {statusText(r)}
                        </span>
                      )}
                    </td>
                    <td>
                      <span className="mini-app-source" data-source={r.source}>{recordSourceLabel(r.source)}</span>
                    </td>
                    <td className="whitespace-nowrap text-muted" title={new Date(r.createdAt).toLocaleString()}>
                      {relativeTime(r.createdAt)}
                    </td>
                    <td className="w-0 whitespace-nowrap">
                      {r.source === "workflow" && r.sourceRun && (
                        <button
                          className="inbox-run"
                          title="Open the run that added it"
                          onClick={(e) => {
                            e.stopPropagation();
                            onOpenRun(r.sourceRun!);
                          }}
                        >
                          <ExternalLink size={11} /> Run
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
