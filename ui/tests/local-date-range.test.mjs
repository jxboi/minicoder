import assert from "node:assert/strict";
import { test } from "node:test";
import { localDateRange } from "../src/lib/local-date-range.ts";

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
