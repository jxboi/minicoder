/** An inclusive range of local calendar dates as [from, to) timestamps. */
export function localDateRange(from: string, to: string) {
  const start = (day: string) => new Date(`${day}T00:00:00`).getTime();
  let next: number | null = null;
  if (to) {
    // Calculate the next calendar date before interpreting its local midnight.
    const calendar = new Date(`${to}T00:00:00Z`);
    calendar.setUTCDate(calendar.getUTCDate() + 1);
    next = start(calendar.toISOString().slice(0, 10));
  }
  return { from: from ? start(from) : null, to: next };
}
