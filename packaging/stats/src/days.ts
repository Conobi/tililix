/** UTC calendar days as `YYYY-MM-DD` strings, which sort and compare lexicographically. */

const DAY = /^(\d{4})-(\d{2})-(\d{2})$/;

/** True for a real calendar date in strict `YYYY-MM-DD` form (`2026-02-30` is refused). */
export function isDay(value: unknown): value is string {
  if (typeof value !== "string") return false;
  const m = DAY.exec(value);
  if (m === null) return false;
  const date = new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3])));
  return date.toISOString().slice(0, 10) === value;
}

/** The UTC day containing `instant`. */
export function utcDay(instant: Date): string {
  return instant.toISOString().slice(0, 10);
}

/** The day `n` days after `day` (`n` may be negative). `day` must satisfy `isDay`. */
export function addDays(day: string, n: number): string {
  const [y, m, d] = day.split("-").map(Number) as [number, number, number];
  return utcDay(new Date(Date.UTC(y, m - 1, d + n)));
}
