// Overview (docs/MINI-APPS-PLAN.md, Phase 1c): the simulator's count
// agrees with a hand count, the chart's days follow the clocks, and the
// Overview CSV keeps commas and line breaks inside an answer.
process.env.TZ = "America/New_York";
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createServer } from "vite";

const server = await createServer({
  root: "ui",
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false, watch: null },
});
after(() => server.close());

const { summarize, chartBuckets, overviewCsv, GROUP_EVENT } = await server.ssrLoadModule("/src/lib/overview.ts");

const DAY = 86_400_000;
const now = new Date(2026, 11, 7, 15, 0).getTime();
const fields = [
  { label: "Name", name: "name", type: "text" },
  { label: "Guests", name: "guests", type: "number" },
  { label: "Meal", name: "meal", type: "select", options: "Fish\nVeg, vegan" },
  { label: "Days", name: "days", type: "multiple", options: "Fri\nSat" },
  { label: "Parking", name: "parking", type: "checkbox" },
];
const ev = (id, name, quota) => ({ id, name, quota, seatsBy: "guests", seatsTaken: 0, seatsLeft: quota, startsAt: now + 30 * DAY, endsAt: now + 31 * DAY, timeZone: "UTC", allDay: false });
const events = [ev("g", "Gala Night", 4), ev("w", "Workshop", null)];
const app = {
  id: "a",
  name: "Gala RSVP",
  fields,
  settings: { event: { mode: "guest_picks", eventId: null, eventIds: ["g", "w"], whenFull: "tell" }, countBy: null },
};
let n = 0;
const rec = (day, source, values, eventId, status, reason = null) => ({
  id: `r${++n}`,
  appId: "a",
  revision: 1,
  values,
  source,
  sourceRun: source === "workflow" ? `run${n}` : null,
  confirmation: `GALA-${n}`,
  eventId,
  status,
  reason,
  seats: status === "confirmed" ? values.guests ?? 1 : 0,
  createdAt: now - day * DAY - 60_000,
});
// The same six records as flow-store's summary tests.
const records = [
  rec(40, "page", { guests: 2, meal: "Fish", days: ["Fri", "Sat"], parking: true }, "g", "confirmed"),
  rec(10, "workflow", { guests: 1, meal: "Veg, vegan", days: ["Fri"], parking: false }, "g", "confirmed"),
  rec(5, "page", { guests: 3, meal: null, days: [], parking: false }, "w", "confirmed"),
  rec(2, "workflow", { guests: null, meal: "Fish", days: ["Sat"], parking: true }, "w", "confirmed"),
  rec(1, "page", { guests: 4, meal: "Fish", days: [], parking: false }, "g", "full", "no_seats"),
  rec(0, "page", { guests: 1, meal: "Veg, vegan", days: ["Sat"], parking: false }, "w", "confirmed"),
];
const q = { from: null, to: null, groupBy: null, groupValue: null, timeZone: "" };
const counts = (b) => b.values.map((v) => [v.label, v.count]);

test("totals and answers match a hand count", () => {
  const o = summarize(app, records, events, q, now);
  assert.deepEqual([o.totals.records, o.totals.today, o.totals.week, o.totals.countSum], [6, 1, 4, 11]);
  assert.deepEqual([o.totals.confirmed, o.totals.full], [5, 1]);
  assert.deepEqual(o.countBy, { key: "guests", label: "Guests" }, "the event's seats field");
  assert.equal(o.groupBy.key, GROUP_EVENT, "grouped by event by default");
  const by = Object.fromEntries(o.breakdowns.map((b) => [b.key, b]));
  assert.deepEqual(counts(by.meal), [["Fish", 3], ["Veg, vegan", 2], ["No answer", 1]]);
  assert.deepEqual(counts(by.days), [["Sat", 3], ["Fri", 2], ["No answer", 2]]);
  assert.equal(by.days.multiple, true);
  assert.deepEqual(counts(by.parking), [["No", 4], ["Yes", 2]]);
  const gala = o.groups.find((g) => g.value === "g");
  assert.deepEqual([gala.label, gala.records, gala.countSum, gala.full], ["Gala Night", 3, 7, 1]);
  const seats = o.events.find((e) => e.event.id === "g");
  assert.deepEqual([seats.records, seats.noSeats, seats.closed], [3, 1, 0]);
  assert.equal(o.series.length, 30, "the last 30 days");
  assert.equal(o.series.reduce((s, b) => s + b.page + b.workflow + b.import, 0), 5, "the day-40 record is older");
  assert.equal(o.series.reduce((s, b) => s + b.workflow, 0), 2);
  assert.equal(o.latest[0].confirmation, "GALA-6");
});

test("one group value changes every number but the groups", () => {
  const o = summarize(app, records, events, { ...q, groupValue: "w" }, now);
  assert.deepEqual([o.totals.records, o.totals.countSum], [3, 4]);
  assert.equal(o.groups.length, 2);
  assert.deepEqual(o.events.map((e) => e.event.id), ["w"]);
  const days = summarize(app, records, events, { ...q, groupBy: "days", groupValue: "" }, now);
  assert.equal(days.totals.records, 2, "No answer is a value too");
});

test("days follow the clocks: 8 Mar 2026 is 23 hours in New York", () => {
  const from = new Date(2026, 2, 6).getTime();
  const to = new Date(2026, 2, 10).getTime();
  const { unit, buckets } = chartBuckets(from, to, to);
  assert.equal(unit, "day");
  assert.deepEqual(buckets.slice(1).map((b, i) => (b - buckets[i]) / 3_600_000), [24, 24, 23, 24]);
  const weeks = chartBuckets(new Date(2026, 0, 1).getTime(), null, now);
  assert.equal(weeks.unit, "week");
  assert.equal(new Date(weeks.buckets[0]).getDay(), 1, "weeks start on Monday");
});

test("the Overview CSV quotes commas and line breaks", () => {
  const o = summarize(app, records, events, q, now);
  const csv = overviewCsv(o, "from 2026-12-01");
  const lines = csv.split("\r\n");
  assert.equal(lines[0], "Field,Answer,Records");
  assert.equal(lines[1], "All records,from 2026-12-01,6");
  assert.equal(lines[2], "Guests (sum),from 2026-12-01,11");
  assert.ok(lines.includes('Meal,"Veg, vegan",2'), csv);
  assert.ok(csv.endsWith("\r\n"));
});
