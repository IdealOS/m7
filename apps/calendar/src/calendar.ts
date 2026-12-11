// The Calendar app's logic, apart from its widgets so it can be tested: reading
// Calendar and Event documents, which days an event is on in the device's time
// zone, the month grid, and how times and days are written.
//
// maild keeps each Google calendar shown as a Calendar document and its events
// (30 days back, 90 ahead) as Events, a repeating event one Event for each time.
// An Event's start and end are a date for an all-day event (the end the day
// after its last, as Google has it), else an RFC 3339 time; startMs and endMs
// are the same as instants.

import type { Doc } from "@idealos/sdk";
import { agoText } from "../../../sdk/src/date.ts";
import { countText } from "../../../sdk/src/count.ts";

/** A calendar, as its document says. */
export interface Cal {
  id: string;
  calendarId: string;
  name: string;
  /** #rrggbb. */
  color: string;
  primary: boolean;
  hidden: boolean;
  error: string;
}

/** Someone at an event. */
export interface Person {
  email: string;
  name?: string;
  response?: string;
  self?: boolean;
  organizer?: boolean;
  optional?: boolean;
}

/** An event, as its document says. */
export interface CalEvent {
  id: string;
  calendar: string;
  title: string;
  allDay: boolean;
  /** A date (all day) or an RFC 3339 time. */
  start: string;
  end: string;
  startMs: number;
  endMs: number;
  location: string;
  notes: string;
  status: string;
  link: string;
  videoLink: string;
  organizer: Person | null;
  attendees: Person[];
}

/** A colour for a calendar without one. */
export const DEFAULT_COLOR = "#4f8fe8";

const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);

export function calOf(d: Doc): Cal {
  const x = d.data;
  const color = str(x.color);
  return {
    id: d.id,
    calendarId: str(x.calendarId),
    name: str(x.name) || str(x.calendarId),
    color: /^#[0-9a-fA-F]{6}$/.test(color) ? color : DEFAULT_COLOR,
    primary: x.primary === true,
    hidden: x.hidden === true,
    error: str(x.error),
  };
}

function personOf(v: unknown): Person | null {
  if (typeof v !== "object" || v === null) return null;
  const p = v as Record<string, unknown>;
  const email = str(p.email);
  if (!email) return null;
  const out: Person = { email };
  if (str(p.name)) out.name = str(p.name);
  if (str(p.response)) out.response = str(p.response);
  for (const flag of ["self", "organizer", "optional"] as const) if (p[flag] === true) out[flag] = true;
  return out;
}

export function eventOf(d: Doc): CalEvent {
  const x = d.data;
  return {
    id: d.id,
    calendar: str(x.calendar),
    title: str(x.title),
    allDay: x.allDay === true,
    start: str(x.start),
    end: str(x.end),
    startMs: num(x.startMs),
    endMs: Math.max(num(x.endMs), num(x.startMs)),
    location: str(x.location),
    notes: str(x.notes),
    status: str(x.status),
    link: str(x.link),
    videoLink: str(x.videoLink),
    organizer: personOf(x.organizer),
    attendees: Array.isArray(x.attendees) ? x.attendees.map(personOf).filter((p): p is Person => p !== null) : [],
  };
}

/** The first and last day event `e` is on, in time zone `tz`. */
export function daysOf(e: CalEvent, tz: string): [Temporal.PlainDate, Temporal.PlainDate] {
  if (e.allDay) {
    try {
      const first = Temporal.PlainDate.from(e.start);
      // The end is the day after its last.
      const after = Temporal.PlainDate.from(e.end);
      const last = Temporal.PlainDate.compare(after, first) > 0 ? after.subtract({ days: 1 }) : first;
      return [first, last];
    } catch {
      // Not a date: fall through to its instants.
    }
  }
  const on = (ms: number) => Temporal.Instant.fromEpochMilliseconds(ms).toZonedDateTimeISO(tz).toPlainDate();
  // Its last moment is just before its end, so one that ends at midnight ends
  // on the day before.
  return [on(e.startMs), on(e.endMs > e.startMs ? e.endMs - 1 : e.endMs)];
}

/** Whether `e` is on day `day` in `tz`. */
export function isOn(e: CalEvent, day: Temporal.PlainDate, tz: string): boolean {
  const [first, last] = daysOf(e, tz);
  return Temporal.PlainDate.compare(first, day) <= 0 && Temporal.PlainDate.compare(day, last) <= 0;
}

/** Events in the order a day lists them: all-day first, then by start, then title. */
export function inOrder(a: CalEvent, b: CalEvent): number {
  if (a.allDay !== b.allDay) return a.allDay ? -1 : 1;
  return a.startMs - b.startMs || a.endMs - b.endMs || a.title.localeCompare(b.title);
}

/** Events by day (`2026-12-11`) in `tz`, each day's in order. */
export function byDay(events: readonly CalEvent[], tz: string): Map<string, CalEvent[]> {
  const out = new Map<string, CalEvent[]>();
  for (const e of events) {
    const [first, last] = daysOf(e, tz);
    // Long events are cut at 120 days: the window maild keeps.
    for (let d = first, n = 0; Temporal.PlainDate.compare(d, last) <= 0 && n < 120; d = d.add({ days: 1 }), n++) {
      const key = d.toString();
      const list = out.get(key);
      if (list) list.push(e);
      else out.set(key, [e]);
    }
  }
  for (const list of out.values()) list.sort(inOrder);
  return out;
}

/** The 42 days a month view shows for `month` (any day in it): six weeks,
 * Monday first, from the Monday on or before the first of the month. */
export function monthCells(month: Temporal.PlainDate): Temporal.PlainDate[] {
  const first = month.with({ day: 1 });
  const start = first.subtract({ days: first.dayOfWeek - 1 });
  return Array.from({ length: 42 }, (_, i) => start.add({ days: i }));
}

/** How many of a month view's six weeks hold days of the month: 4 to 6. */
export function weeksIn(month: Temporal.PlainDate): number {
  const cells = monthCells(month);
  let weeks = 0;
  for (let w = 0; w < 6; w++) if (cells.slice(w * 7, w * 7 + 7).some((d) => d.month === month.month)) weeks = w + 1;
  return weeks;
}

/** "December 2026". */
export function monthTitle(month: Temporal.PlainDate, locale?: string): string {
  return month.toLocaleString(locale, { month: "long", year: "numeric" });
}

/** "Today", "Tomorrow", "Yesterday", or "Wednesday, December 2". */
export function dayTitle(day: Temporal.PlainDate, today: Temporal.PlainDate, locale?: string): string {
  const diff = today.until(day, { largestUnit: "days" }).days;
  const long = day.toLocaleString(locale, { weekday: "long", month: "long", day: "numeric" });
  if (diff === 0) return `Today · ${long}`;
  if (diff === 1) return `Tomorrow · ${long}`;
  if (diff === -1) return `Yesterday · ${long}`;
  return day.year === today.year ? long : day.toLocaleString(locale, { weekday: "long", month: "long", day: "numeric", year: "numeric" });
}

/** A time of day in `tz`: "9:30 AM", or "09:30" where that's the custom. */
function clock(ms: number, tz: string, locale?: string): string {
  return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit", timeZone: tz }).format(ms);
}

/** A short day: "Dec 24". */
function shortDay(d: Temporal.PlainDate, locale?: string): string {
  return d.toLocaleString(locale, { month: "short", day: "numeric" });
}

/** When `e` is, as a list shows it: "All day", "Dec 24 – 26", "9:30 AM – 10:00 AM",
 * or for one over several days "Dec 11, 9:30 PM – Dec 12, 1:00 AM". */
export function timeText(e: CalEvent, tz: string, locale?: string): string {
  const [first, last] = daysOf(e, tz);
  const oneDay = first.equals(last);
  if (e.allDay) return oneDay ? "All day" : `${shortDay(first, locale)} – ${shortDay(last, locale)}`;
  if (e.endMs === e.startMs) return clock(e.startMs, tz, locale);
  if (oneDay) return `${clock(e.startMs, tz, locale)} – ${clock(e.endMs, tz, locale)}`;
  return `${shortDay(first, locale)}, ${clock(e.startMs, tz, locale)} – ${shortDay(last, locale)}, ${clock(e.endMs, tz, locale)}`;
}

/** Days from `from` on, `days` of them, that have events: each with its events. */
export function agenda(
  events: readonly CalEvent[],
  from: Temporal.PlainDate,
  days: number,
  tz: string,
): { day: Temporal.PlainDate; events: CalEvent[] }[] {
  const all = byDay(events, tz);
  const out: { day: Temporal.PlainDate; events: CalEvent[] }[] = [];
  for (let i = 0; i < days; i++) {
    const day = from.add({ days: i });
    const list = all.get(day.toString());
    if (list?.length) out.push({ day, events: list });
  }
  return out;
}

/** An event's notes as plain text: Google keeps some as simple HTML. */
export function notesText(notes: string): string {
  if (!/<[a-z/][^>]*>/i.test(notes)) return notes.trim();
  return notes
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<\/(p|div|li|h\d)>/gi, "\n")
    .replace(/<li[^>]*>/gi, "• ")
    .replace(/<[^>]*>/g, "")
    .replace(/&nbsp;/g, " ")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&amp;/g, "&")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

/** How someone answered: "Going", "Maybe", "Not going", or "" when they haven't. */
export function responseText(p: Person): string {
  switch (p.response) {
    case "accepted":
      return "Going";
    case "tentative":
      return "Maybe";
    case "declined":
      return "Not going";
    default:
      return "";
  }
}

/** A person as an event lists them: their name or address, and their part. */
export function personText(p: Person): string {
  const who = p.name ?? p.email;
  const parts = [p.self ? "you" : "", p.organizer ? "organizer" : "", p.optional ? "optional" : ""].filter(Boolean);
  return parts.length ? `${who} (${parts.join(", ")})` : who;
}

/** What the sync line says: how many events and when they synced, or what's wrong. */
export function syncText(account: Doc | undefined, count: number, now: number): string {
  if (!account) return "No Google account is connected.";
  if (account.data.signedOut === true) return "Signed out of Google: sign in again in Settings.";
  const c = account.data.calendar as Record<string, unknown> | undefined;
  if (!c) return "Calendars haven't synced yet.";
  if (typeof c.error === "string" && c.error) return c.error;
  const synced = typeof c.synced === "number" ? c.synced : 0;
  const when = synced === 0 ? "" : `, synced ${agoText(synced, now)}`;
  return `${countText(count, "event", "events")}${when}`;
}

/** Today in `tz`, at `now` (ms since the Unix epoch). */
export function todayIn(now: number, tz: string): Temporal.PlainDate {
  return Temporal.Instant.fromEpochMilliseconds(now).toZonedDateTimeISO(tz).toPlainDate();
}

/** A link that shows `place` on a map. */
export function mapLink(place: string): string {
  return `https://www.google.com/maps/search/?api=1&query=${encodeURIComponent(place)}`;
}

/** A link is one to open only if it's http(s): an event's fields come from the
 * calendar's other users. */
export function isWebLink(url: string): boolean {
  return /^https?:\/\/[^\s]+$/i.test(url);
}
