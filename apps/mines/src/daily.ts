// The daily puzzle: a day's board, the same on every device that day, and the
// record kept of the days. The first finished attempt at a day's board is the one
// that counts; any after it are practice. Days are written as ISO 8601 has them,
// `2026-12-21`, and are the device's own.

/** How a day's puzzle went. */
export interface Day {
  readonly date: string;
  readonly won: boolean;
  /** In ms. */
  readonly time: number;
  /** Won with help. */
  readonly assisted: boolean;
}

/** How many days are kept. */
export const KEPT = 30;

const DAY = 24 * 60 * 60 * 1000;

/** `text` as a day's start in UTC, for arithmetic, or null if it isn't a day. */
function parse(text: string): number | null {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(text)) return null;
  const ms = Date.parse(`${text}T00:00:00Z`);
  // (Some engines take 31 February for 3 March.)
  return Number.isNaN(ms) || new Date(ms).toISOString().slice(0, 10) !== text ? null : ms;
}

export const isDay = (x: unknown): x is string => typeof x === "string" && parse(x) !== null;

/** The day before `date`. */
export const dayBefore = (date: string): string => new Date(parse(date)! - DAY).toISOString().slice(0, 10);

/** The seed of a day's board: the day as a number, 20261221. (The generator mixes
 * it, so days next to each other are nothing alike.) */
export const daySeed = (date: string): number => Number(date.replaceAll("-", ""));

/** `date` for people: "Dec 21". */
export function dayText(date: string): string {
  return new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", timeZone: "UTC" }).format(parse(date)!);
}
