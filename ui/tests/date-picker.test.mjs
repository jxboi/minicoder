import assert from "node:assert/strict";
import { test } from "node:test";
import {
  addMonths,
  clampTimeOnDay,
  dayAllowed,
  formatPickerValue,
  keepEndAfterStart,
  monthGrid,
  parsePickerText,
  valueAllowed,
} from "../src/lib/date-picker.ts";

test("typed dates parse from ISO and month-named forms, refusing ambiguous numbers (#347)", () => {
  assert.equal(parsePickerText("2027-01-12", "date"), "2027-01-12");
  assert.equal(parsePickerText("12 Jan 2027", "date"), "2027-01-12");
  assert.equal(parsePickerText("Jan 12, 2027", "date"), "2027-01-12");
  assert.equal(parsePickerText("Tue 12 January 2027", "date"), "2027-01-12");
  assert.equal(parsePickerText("12th March 2027", "date"), "2027-03-12");
  assert.equal(parsePickerText("03/04/2027", "date"), null);
  assert.equal(parsePickerText("30 Feb 2027", "date"), null);
  assert.equal(parsePickerText("2027-02-30", "date"), null);
  assert.equal(parsePickerText("12 Jan 2027 19:00", "date"), null);
  assert.equal(parsePickerText("", "date"), null);

  assert.equal(parsePickerText("2027-01-12 19:00", "datetime"), "2027-01-12T19:00");
  assert.equal(parsePickerText("2027-01-12T07:30", "datetime"), "2027-01-12T07:30");
  assert.equal(parsePickerText("Tue 12 Jan 2027, 19:00", "datetime"), "2027-01-12T19:00");
  assert.equal(parsePickerText("Jan 12 2027 7pm", "datetime"), "2027-01-12T19:00");
  assert.equal(parsePickerText("12 Jan 2027 at 12:15 am", "datetime"), "2027-01-12T00:15");
  assert.equal(parsePickerText("12 Jan 2027", "datetime"), null);
  assert.equal(parsePickerText("12 Jan 2027", "datetime", "19:00"), "2027-01-12T19:00");
  assert.equal(parsePickerText("12 Jan 2027 25:00", "datetime"), null);
});

test("the field's own text parses back to the same value", () => {
  for (const [value, mode] of [
    ["2027-01-12", "date"],
    ["2028-02-29T23:55", "datetime"],
    ["2030-12-01T00:00", "datetime"],
  ]) {
    assert.equal(parsePickerText(formatPickerValue(value, mode), mode), value);
  }
  assert.equal(formatPickerValue("2027-01-12T19:00", "datetime"), "Tue 12 Jan 2027, 19:00");
});

test("month grids pad to whole weeks from the locale's first weekday", () => {
  const sunday = monthGrid(2027, 0, 0);
  assert.deepEqual(sunday[0].slice(0, 6), [null, null, null, null, null, "2027-01-01"]);
  const monday = monthGrid(2027, 0, 1);
  assert.deepEqual(monday[0].slice(0, 5), [null, null, null, null, "2027-01-01"]);
  assert.ok(monday.every((w) => w.length === 7));
  assert.equal(monday.flat().filter(Boolean).length, 31);
  assert.equal(addMonths("2027-01-31", 1), "2027-02-28");
  assert.equal(addMonths("2027-01-15", -1), "2026-12-15");
  assert.equal(addMonths("2027-01-15", 12), "2028-01-15");
});

test("limits disable days and times before an exclusive start (#347)", () => {
  const timed = { min: "2027-01-12T19:00", minExclusive: true };
  assert.equal(dayAllowed("2027-01-11", timed, "datetime"), false);
  assert.equal(dayAllowed("2027-01-12", timed, "datetime"), true);
  assert.equal(valueAllowed("2027-01-12T19:00", timed, "datetime"), false);
  assert.equal(valueAllowed("2027-01-12T19:05", timed, "datetime"), true);
  assert.equal(clampTimeOnDay("2027-01-12", "09:00", timed), "2027-01-12T19:05");
  assert.equal(clampTimeOnDay("2027-01-13", "09:00", timed), "2027-01-13T09:00");
  assert.equal(dayAllowed("2027-01-12", { min: "2027-01-12T23:58", minExclusive: true }, "datetime"), false);

  // An all-day event may end on its first day; a day filter's To may equal From.
  assert.equal(dayAllowed("2027-01-12", { min: "2027-01-12" }, "date"), true);
  assert.equal(dayAllowed("2027-01-12", { min: "2027-01-12", minExclusive: true }, "date"), false);
  assert.equal(dayAllowed("2027-01-13", { max: "2027-01-12" }, "date"), false);
  assert.equal(valueAllowed("2027-01-12", { max: "2027-01-12" }, "date"), true);
});

test("moving Starts past Ends moves Ends with it, keeping the length", () => {
  assert.equal(keepEndAfterStart("2027-01-12T19:00", "2027-01-13T20:00", "2027-01-12T23:00", false), "2027-01-14T00:00");
  assert.equal(keepEndAfterStart("2027-01-12T19:00", "2027-01-12T20:00", "2027-01-12T23:00", false), "2027-01-12T23:00");
  assert.equal(keepEndAfterStart("2027-01-12", "2027-01-20", "2027-01-14", true), "2027-01-22");
  assert.equal(keepEndAfterStart("2027-01-12", "2027-01-14", "2027-01-14", true), "2027-01-14");
  assert.equal(keepEndAfterStart("", "2027-01-20T10:00", "2027-01-12T23:00", false), "2027-01-20T11:00");
});
