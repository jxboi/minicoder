import assert from "node:assert/strict";
import { test } from "node:test";
import {
  formatDateFilterSummary,
  formatFilterDate,
  invalidDateRangeMessage,
  isInvalidDateRange,
  localDateRange,
} from "../src/lib/local-date-range.ts";

process.env.TZ = "America/New_York";

test("local date filters end at the next midnight after short and long days", () => {
  for (const [day, start, next] of [
    ["2026-03-08", "2026-03-08T00:00:00-05:00", "2026-03-09T00:00:00-04:00"],
    ["2026-11-01", "2026-11-01T00:00:00-04:00", "2026-11-02T00:00:00-05:00"],
  ]) {
    assert.deepEqual(localDateRange(day, day), { from: Date.parse(start), to: Date.parse(next) });
  }
  assert.deepEqual(localDateRange("", ""), { from: null, to: null });
});

test("date filter helpers format unambiguous month names and flag reversed ranges (#218, #219)", () => {
  assert.equal(isInvalidDateRange("", ""), false);
  assert.equal(isInvalidDateRange("2026-12-09", ""), false);
  assert.equal(isInvalidDateRange("", "2026-12-08"), false);
  assert.equal(isInvalidDateRange("2026-12-08", "2026-12-08"), false);
  assert.equal(isInvalidDateRange("2026-12-08", "2026-12-09"), false);
  assert.equal(isInvalidDateRange("2026-12-09", "2026-12-08"), true);

  assert.equal(formatFilterDate("2026-12-09", "en-GB"), "9 Dec 2026");
  assert.equal(formatFilterDate("2026-12-08", "en-US"), "Dec 8, 2026");
  // Default locale spells out month without numeric slash ambiguity.
  assert.doesNotMatch(formatFilterDate("2026-12-09"), /\//);
  assert.match(formatFilterDate("2026-12-09"), /Dec|12月/);

  assert.equal(formatDateFilterSummary("", "", "en-GB"), null);
  assert.equal(formatDateFilterSummary("2026-12-08", "", "en-GB"), "From 8 Dec 2026");
  assert.equal(formatDateFilterSummary("", "2026-12-09", "en-GB"), "Through 9 Dec 2026");
  assert.equal(formatDateFilterSummary("2026-12-08", "2026-12-08", "en-GB"), "Date: 8 Dec 2026");
  assert.equal(formatDateFilterSummary("2026-12-08", "2026-12-09", "en-GB"), "From 8 Dec 2026 to 9 Dec 2026");
  assert.equal(formatDateFilterSummary("2026-12-09", "2026-12-08", "en-GB"), null);

  assert.equal(invalidDateRangeMessage("2026-12-08", "2026-12-09", "en-GB"), null);
  assert.equal(
    invalidDateRangeMessage("2026-12-09", "2026-12-08", "en-GB"),
    "Invalid date range: From (9 Dec 2026) is after To (8 Dec 2026). Move From to 8 Dec 2026 or earlier, or move To to 9 Dec 2026 or later.",
  );
});
