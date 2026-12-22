/// <reference path="./temporal.d.ts" />

// Calendar dates without times, as ISO 8601 writes them: `1990-04-12`, or
// `--04-12` for a day of the year without a year (a birthday whose year isn't
// known, as vCard and Google keep it). What the date picker (datepicker.ts)
// shows and gives back, apart from the widgets so it can be tested.

/** A day: `year` left out for a day of any year. */
export interface CalendarDate {
  year?: number;
  /** 1 to 12. */
  month: number;
  /** 1 to 31. */
  day: number;
}

/** The months' names, January first, in `locale` (the app's default
 * language without it), as a menu lists them: "January", or "Januar" in German. */
export function monthNames(locale?: string): string[] {
  const f = new Intl.DateTimeFormat(locale, { month: "long", timeZone: "UTC" });
  return Array.from({ length: 12 }, (_, i) => f.format(Date.UTC(2001, i, 15)));
}

/** The weekdays' short names, Monday first, in `locale` (the app's default
 * language without it): "Mon", or "Mo." in German. */
export function weekdayNames(locale?: string): string[] {
  const f = new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" });
  // 1 January 2001 was a Monday.
  return Array.from({ length: 7 }, (_, i) => f.format(Date.UTC(2001, 0, 1 + i)));
}

/** Whether `year` has a 29 February. */
export function isLeapYear(year: number): boolean {
  return new Temporal.PlainYearMonth(year, 1).inLeapYear;
}

/** How many days `month` (1 to 12) has; without a year, February has 29, so
 * a birthday on 29 February can be chosen. */
export function daysInMonth(month: number, year?: number): number {
  // 2000 was a leap year, so a month of any year is as long as it can be.
  return new Temporal.PlainYearMonth(year ?? 2000, month).daysInMonth;
}

/** A Temporal day from `y`, `m`, `d`, or null if there's no such day. */
function plainDate(year: number, month: number, day: number): Temporal.PlainDate | null {
  try {
    return Temporal.PlainDate.from({ year, month, day }, { overflow: "reject" });
  } catch {
    return null;
  }
}

/** `1990-04-12` or `--04-12` as a date; null if it isn't one, or is a day the
 * month doesn't have. */
export function parseIsoDate(text: string): CalendarDate | null {
  const m = /^(\d{4}|-)-(\d{2})-(\d{2})$/.exec(text.trim());
  if (!m) return null;
  const year = m[1] === "-" ? undefined : Number(m[1]);
  const [month, day] = [Number(m[2]), Number(m[3])];
  if (plainDate(year ?? 2000, month, day) === null) return null;
  return year === undefined ? { month, day } : { year, month, day };
}

/** A date as ISO 8601 writes it: `1990-04-12`, or `--04-12` without a year. */
export function formatIsoDate(d: CalendarDate): string {
  const md = `${String(d.month).padStart(2, "0")}-${String(d.day).padStart(2, "0")}`;
  return d.year === undefined ? `--${md}` : `${String(d.year).padStart(4, "0")}-${md}`;
}

/** The weekday of a day, 0 for Monday to 6 for Sunday. */
export function weekday(year: number, month: number, day: number): number {
  return new Temporal.PlainDate(year, month, day).dayOfWeek - 1;
}

/**
 * A month as a calendar shows it: six weeks of seven days from Monday, each
 * the day of the month it shows or 0 for a day of the month before or after.
 * Without a year, the month starts on Monday (any weekday would be a guess).
 */
export function monthGrid(month: number, year?: number): number[] {
  const lead = year === undefined ? 0 : weekday(year, month, 1);
  const days = daysInMonth(month, year);
  return Array.from({ length: 42 }, (_, i) => (i >= lead && i < lead + days ? i - lead + 1 : 0));
}

/** The month before (`by` -1) or after (+1) `month` of `year`, as
 * `[month, year]`; without a year, the year stays left out. */
export function stepMonth(month: number, year: number | undefined, by: number): [number, number | undefined] {
  const to = new Temporal.PlainYearMonth(year ?? 2000, month).add({ months: by });
  return [to.month, year === undefined ? undefined : to.year];
}

// --- Dates and times for people, in the app's language ------------------------
// Through Intl.DateTimeFormat (app-host's Intl), so "28 Nov" in en-GB is
// "Nov 28" in en-US and "28. Nov." in German. Without `locale`, the app's
// default language (the Settings language). Formatters are kept, since making
// one costs far more than using it.

const formats = new Map<string, Intl.DateTimeFormat>();

/** A kept Intl.DateTimeFormat for `locale` and `options`. */
export function dateFormat(locale: string | undefined, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = `${locale ?? ""} ${JSON.stringify(options)}`;
  let f = formats.get(key);
  if (!f) {
    f = new Intl.DateTimeFormat(locale, options);
    formats.set(key, f);
  }
  return f;
}

const TIME: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit" };
const DAY_MONTH: Intl.DateTimeFormatOptions = { day: "numeric", month: "short" };
const DAY_MONTH_YEAR: Intl.DateTimeFormatOptions = { day: "numeric", month: "short", year: "numeric" };

/** The time of day of `ms`: "09:05", or "9:05 AM" in en-US. */
export function timeText(ms: number, locale?: string): string {
  return dateFormat(locale, TIME).format(ms);
}

/**
 * When something happened, as a list shows it, from `now`: the time for
 * today ("09:05"), the day and month this year ("28 Nov"), else with the year
 * ("4 Mar 2025"). In the device's time zone.
 */
export function whenText(ms: number, now: number, locale?: string): string {
  const d = new Date(ms);
  const n = new Date(now);
  if (d.toDateString() === n.toDateString()) return timeText(ms, locale);
  return dateFormat(locale, d.getFullYear() === n.getFullYear() ? DAY_MONTH : DAY_MONTH_YEAR).format(ms);
}

/** A day, without its time: "4 Mar 2025". `timeZone` is the device's without it. */
export function dayText(ms: number, locale?: string, timeZone?: string): string {
  return dateFormat(locale, timeZone ? { ...DAY_MONTH_YEAR, timeZone } : DAY_MONTH_YEAR).format(ms);
}

/** A moment in full: "Mon 7 Dec 2026, 10:00", with `seconds` "10:00:05". */
export function dateTimeText(ms: number, locale?: string, seconds = false): string {
  return dateFormat(locale, {
    weekday: "short",
    ...DAY_MONTH_YEAR,
    ...TIME,
    ...(seconds ? { second: "2-digit" } : {}),
  }).format(ms);
}

// --- Relative times, through Intl.RelativeTimeFormat --------------------------

const relatives = new Map<string, Intl.RelativeTimeFormat>();

function relative(locale: string | undefined): Intl.RelativeTimeFormat {
  const key = locale ?? "";
  let f = relatives.get(key);
  if (!f) {
    f = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
    relatives.set(key, f);
  }
  return f;
}

/** `s` with its first letter a capital, as a label starts. */
const capital = (s: string, locale?: string) => s.charAt(0).toLocaleUpperCase(locale) + s.slice(1);

/** How many days `ms` is from `now`, by the calendar in the device's time zone:
 * 0 today, -1 yesterday, 1 tomorrow, whatever the time of day. */
export function daysFrom(ms: number, now: number): number {
  // As UTC days, which are all as long as each other (summer time's aren't).
  const day = (t: number) => {
    const d = new Date(t);
    return Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86_400_000;
  };
  return day(ms) - day(now);
}

/** A day near today in words, inside a sentence: "today", "yesterday",
 * "2 days ago" (`days` from today). */
export function relativeDay(days: number, locale?: string): string {
  return relative(locale).format(days, "day");
}

/**
 * A day near today in words, as a label: "Today", "Tomorrow", "Yesterday",
 * "In 3 days", "2 days ago" (`days` from today; "Heute", "Morgen" in German).
 */
export function relativeDayText(days: number, locale?: string): string {
  return capital(relativeDay(days, locale), locale);
}

/** How long ago `then` was, from `now`, in the largest whole unit: "now",
 * "5 minutes ago", "1 hour ago", "yesterday", "3 days ago". */
export function agoText(then: number, now: number, locale?: string): string {
  const mins = Math.floor(Math.max(0, now - then) / 60_000);
  const f = relative(locale);
  if (mins < 1) return f.format(0, "second");
  if (mins < 60) return f.format(-mins, "minute");
  const hours = Math.floor(mins / 60);
  if (hours < 24) return f.format(-hours, "hour");
  return f.format(-Math.floor(hours / 24), "day");
}
