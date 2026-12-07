// MINI-APPS-PLAN Phase 1b: what the Event field shows guests, and the
// helpers the browser simulator shares with the Rust side (times across a
// daylight-saving change, exact-name matching, seats by Guests).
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

const ev = await server.ssrLoadModule("/src/lib/events.ts");
const { recordsCsv } = await server.ssrLoadModule("/src/lib/csv.ts");

const HOUR = 3_600_000;
const NOW = Date.UTC(2026, 11, 7, 12);

function event(over) {
  return {
    id: "gala",
    name: "Gala Night",
    description: "",
    location: "",
    starts: "",
    ends: "",
    timeZone: "UTC",
    allDay: false,
    startsAt: NOW + 30 * 24 * HOUR,
    endsAt: NOW + 30 * 24 * HOUR + 4 * HOUR,
    quota: 150,
    seatsBy: null,
    opens: null,
    closes: null,
    opensAt: null,
    closesAt: null,
    closed: false,
    seatsTaken: 0,
    seatsLeft: 150,
    open: true,
    records: 0,
    createdAt: 0,
    updatedAt: 0,
    ...over,
  };
}

test("guests pick from the ticked events still open, with seats left when few are", () => {
  const events = [
    event({ id: "a", name: "Gala Night", quota: 3, seatsTaken: 2, seatsLeft: 1 }),
    event({ id: "b", name: "Workshop", quota: null, seatsLeft: null, startsAt: NOW + HOUR, endsAt: NOW + 2 * HOUR }),
    event({ id: "c", name: "Dinner", quota: 2, seatsTaken: 2, seatsLeft: 0 }),
    event({ id: "d", name: "Closed by hand", closed: true }),
    event({ id: "e", name: "Registration over", closesAt: NOW - HOUR }),
    event({ id: "f", name: "Not ticked" }),
    event({ id: "g", name: "Plenty", quota: 150, seatsTaken: 10, seatsLeft: 140 }),
  ];
  const link = { mode: "guest_picks", eventId: null, eventIds: ["a", "b", "c", "d", "e", "g"], whenFull: "tell" };
  const options = ev.pickOptions(events, link, NOW);
  assert.deepEqual(
    options.map((o) => [o.id, o.full]),
    [["b", false], ["a", false], ["c", true], ["g", false]],
  );
  assert.match(options[1].label, /^Gala Night · .* · 1 seat left$/);
  assert.match(options[2].label, / · Full$/);
  assert.doesNotMatch(options[3].label, /left/, "140 of 150 isn't low");
  assert.doesNotMatch(options[0].label, /left|Full/, "no limit");
});

test("seats read as taken of the quota, and over quota when it was lowered", () => {
  assert.equal(ev.seatsText({ quota: 150, seatsTaken: 112 }), "112 of 150 seats");
  assert.equal(ev.seatsText({ quota: null, seatsTaken: 1 }), "1 seat taken · no limit");
  assert.equal(ev.seatsText({ quota: 3, seatsTaken: 4 }), "4 of 3 seats · over quota");
  assert.equal(ev.seatsLow({ quota: 150, seatsLeft: 30 }), true);
  assert.equal(ev.seatsLow({ quota: 150, seatsLeft: 31 }), false);
  assert.equal(ev.seatsLow({ quota: 3, seatsLeft: 0 }), false, "full, not low");
  assert.equal(ev.eventPhase({ startsAt: NOW + 1, endsAt: NOW + 2 }, NOW), "upcoming");
  assert.equal(ev.eventPhase({ startsAt: NOW - 1, endsAt: NOW + 2 }, NOW), "running");
  assert.equal(ev.eventPhase({ startsAt: NOW - 2, endsAt: NOW }, NOW), "past");
});

test("wall-clock times turn into UTC across New York's daylight-saving changes", () => {
  const ny = "America/New_York";
  // The clocks go forward at 02:00 on 8 Mar 2026: 01:30 EST and 03:30 EDT are an hour apart.
  assert.equal(ev.localToUtc("2026-03-08T03:30", ny) - ev.localToUtc("2026-03-08T01:30", ny), HOUR);
  assert.throws(() => ev.localToUtc("2026-03-08T02:30", ny), /doesn't exist in America\/New_York/);
  // 01:30 happens twice on 1 Nov 2026; the first (EDT) is taken, as in Rust.
  assert.equal(new Date(ev.localToUtc("2026-11-01T01:30", ny)).toISOString(), "2026-11-01T05:30:00.000Z");
  assert.equal(ev.localToUtc("2027-01-12T19:00", "Asia/Singapore"), Date.UTC(2027, 0, 12, 11));
  assert.equal(ev.formatEventTime(Date.UTC(2026, 9, 31, 23), ny, false), "Sat 31 Oct 2026, 19:00 EDT");
  assert.equal(ev.formatEventTime(Date.UTC(2026, 10, 1, 8), ny, false), "Sun 1 Nov 2026, 03:00 EST");
});

test("events match by id or exact name, never a guess", () => {
  const list = [event({ id: "n", name: "Gala Night" }), event({ id: "l", name: "Gala Lunch" })];
  assert.equal(ev.matchEvent("  gala NIGHT ", list).id, "n");
  assert.equal(ev.matchEvent("l", list).id, "l");
  assert.throws(() => ev.matchEvent("Gala", list), /^No open event called “Gala”$/);
  const twins = [...list, event({ id: "t", name: "gala night" })];
  assert.throws(() => ev.matchEvent("Gala Night", twins), /^2 events are called “Gala Night”; pick one by its id$/);
  assert.equal(ev.seatsFor("guests", { guests: 3 }), 3);
  assert.equal(ev.seatsFor("guests", { guests: 2.5 }), 3);
  assert.equal(ev.seatsFor("guests", { guests: 0 }), 1);
  assert.equal(ev.seatsFor(null, { guests: 4 }), 1);
  assert.deepEqual(ev.eventField([{ label: "Name", type: "text" }, { label: "Event", name: "event", type: "event" }]), { name: "event", label: "Event" });
});

test("the thank-you message and the CSV carry the status", () => {
  const record = { confirmation: "GALA-7K3QX", status: "confirmed" };
  const gala = event({ location: "Raffles Hotel", seatsLeft: 4, startsAt: Date.UTC(2027, 0, 12, 11), timeZone: "Asia/Singapore" });
  assert.equal(
    ev.fillThanks("{{status}}: {{event.name}} at {{event.location}}, {{event.seats_left}} left. {{confirmation}}", record, gala),
    "confirmed: Gala Night at Raffles Hotel, 4 left. GALA-7K3QX",
  );
  assert.equal(ev.fillThanks("[{{event.name}}]", record, null), "[]");
  assert.equal(ev.fullMessage("Gala Night", "no_seats"), "Sorry, Gala Night is full");
  assert.equal(ev.fullMessage("Workshop", "closed"), "Sorry, registration for Workshop is closed");

  const fields = [{ label: "Name", name: "name", type: "text" }];
  const rec = (status, reason) => ({ confirmation: "G-1", values: { name: "Ada" }, source: "page", createdAt: 0, status, reason });
  const csv = recordsCsv(fields, [rec("confirmed", null), rec("full", "no_seats"), rec("full", "closed")]);
  assert.equal(
    csv,
    "Confirmation,Name,Status,Source,Received (UTC)\r\n" +
      "G-1,Ada,confirmed,page,1970-01-01 00:00:00\r\n" +
      "G-1,Ada,full (no seats),page,1970-01-01 00:00:00\r\n" +
      "G-1,Ada,full (closed),page,1970-01-01 00:00:00\r\n",
  );
  assert.doesNotMatch(recordsCsv(fields, [rec(null, null)]), /Status/);
});
