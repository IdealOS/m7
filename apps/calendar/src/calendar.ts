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
  /** Whether the account may change its events (Google's access owner or writer). */
  writable: boolean;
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
  /** A time of a repeating event. */
  recurring: boolean;
  /** Changed here and not yet written to Google. */
  pending: boolean;
  /** Marked to be deleted (and pending). */
  deleted: boolean;
  /** Why Google refused the last change. */
  syncError: string;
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
    writable: x.access === "owner" || x.access === "writer",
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
    recurring: str(x.recurringEventId) !== "",
    pending: x.pending === true,
    deleted: x.deleted === true,
    syncError: str(x.syncError),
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

/** A month day as its control is named: "Wednesday, December 2, 3 events". */
export function dayName(day: Temporal.PlainDate, events: number, locale?: string): string {
  const name = day.toLocaleString(locale, { weekday: "long", month: "long", day: "numeric" });
  return events === 0 ? name : `${name}, ${countText(events, "event", "events")}`;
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

// --- Making and changing events ---------------------------------------------------
// The editor works on a Draft: the event's days and times of day as the device's
// time zone has them. draftData turns it back into an Event's fields; the app
// sets `pending` and maild writes it to Google.

/** An event as the editor has it. */
export interface Draft {
  /** The Event document's id; null for a new event. */
  id: string | null;
  calendar: string;
  title: string;
  allDay: boolean;
  /** YYYY-MM-DD. */
  startDate: string;
  /** HH:MM; kept while allDay, for turning it off. */
  startTime: string;
  /** The day it ends: for an all-day event its last. */
  endDate: string;
  endTime: string;
  location: string;
  notes: string;
  recurring: boolean;
}

const pad = (n: number): string => String(n).padStart(2, "0");

/** The day and time of day of `ms` in `tz`. */
function wallOf(ms: number, tz: string): { date: string; time: string } {
  const z = Temporal.Instant.fromEpochMilliseconds(ms).toZonedDateTimeISO(tz);
  return { date: z.toPlainDate().toString(), time: `${pad(z.hour)}:${pad(z.minute)}` };
}

/** `date` at `time` in `tz` (a time a clock change skips moves on, as Temporal does). */
function zoned(date: string, time: string, tz: string): Temporal.ZonedDateTime | null {
  if (!/^\d{2}:\d{2}$/.test(time)) return null;
  try {
    return Temporal.PlainDate.from(date).toZonedDateTime({ timeZone: tz, plainTime: time });
  } catch {
    return null;
  }
}

/** Event `e` to edit. */
export function draftOf(e: CalEvent, tz: string): Draft {
  const base = { id: e.id, calendar: e.calendar, title: e.title, allDay: e.allDay, location: e.location, notes: e.notes, recurring: e.recurring };
  if (e.allDay) {
    const [first, last] = daysOf(e, tz);
    return { ...base, startDate: first.toString(), endDate: last.toString(), startTime: "09:00", endTime: "10:00" };
  }
  const s = wallOf(e.startMs, tz);
  const t = wallOf(e.endMs, tz);
  return { ...base, startDate: s.date, startTime: s.time, endDate: t.date, endTime: t.time };
}

/** A new event on `day` in `calendar`, an hour long: from `hour` (0 to 23) if
 * given (a slot of the week view clicked), else from the next whole hour
 * today, else from 9:00. */
export function newDraft(day: Temporal.PlainDate, calendar: string, now: number, tz: string, hour?: number): Draft {
  const at = (h: number) => day.toZonedDateTime({ timeZone: tz, plainTime: `${pad(h)}:00` }).epochMilliseconds;
  let start = at(9);
  if (hour !== undefined) start = at(Math.min(23, Math.max(0, Math.floor(hour))));
  else if (day.equals(todayIn(now, tz))) start = Math.ceil((now + 1) / 3_600_000) * 3_600_000;
  const s = wallOf(start, tz);
  const t = wallOf(start + 3_600_000, tz);
  return {
    id: null,
    calendar,
    title: "",
    allDay: false,
    startDate: s.date,
    startTime: s.time,
    endDate: t.date,
    endTime: t.time,
    location: "",
    notes: "",
    recurring: false,
  };
}

/** `d` starting at `date` and `time` instead, as long as it was. */
export function moveStart(d: Draft, date: string, time: string, tz: string): Draft {
  if (d.allDay) {
    try {
      const days = Temporal.PlainDate.from(d.startDate).until(d.endDate).days;
      return { ...d, startDate: date, endDate: Temporal.PlainDate.from(date).add({ days: Math.max(0, days) }).toString() };
    } catch {
      return { ...d, startDate: date, endDate: date };
    }
  }
  const was = zoned(d.startDate, d.startTime, tz);
  const end = zoned(d.endDate, d.endTime, tz);
  const now = zoned(date, time, tz);
  if (!was || !end || !now) return { ...d, startDate: date, startTime: time };
  const t = wallOf(now.epochMilliseconds + Math.max(0, end.epochMilliseconds - was.epochMilliseconds), tz);
  return { ...d, startDate: date, startTime: time, endDate: t.date, endTime: t.time };
}

/** An Event's fields from a draft, or why it can't be one. Null removes a field. */
export type DraftData = { ok: true; data: Record<string, unknown> } | { ok: false; error: string };

export function draftData(d: Draft, tz: string): DraftData {
  const text = (s: string) => (s.trim() === "" ? null : s.trim());
  const rest = { title: d.title.trim(), location: text(d.location), notes: text(d.notes) };
  if (d.allDay) {
    let first: Temporal.PlainDate, last: Temporal.PlainDate;
    try {
      first = Temporal.PlainDate.from(d.startDate);
      last = Temporal.PlainDate.from(d.endDate);
    } catch {
      return { ok: false, error: "Choose the days it's on." };
    }
    if (Temporal.PlainDate.compare(last, first) < 0) return { ok: false, error: "It ends before it starts." };
    // Google's end is the day after its last.
    const after = last.add({ days: 1 });
    const ms = (p: Temporal.PlainDate) => Date.UTC(p.year, p.month - 1, p.day);
    return {
      ok: true,
      data: { ...rest, allDay: true, start: first.toString(), end: after.toString(), startMs: ms(first), endMs: ms(after), timeZone: null },
    };
  }
  const s = zoned(d.startDate, d.startTime, tz);
  const e = zoned(d.endDate, d.endTime, tz);
  if (!s || !e) return { ok: false, error: "Choose when it starts and ends." };
  if (e.epochMilliseconds < s.epochMilliseconds) return { ok: false, error: "It ends before it starts." };
  const rfc = (z: Temporal.ZonedDateTime) => `${z.toPlainDate().toString()}T${pad(z.hour)}:${pad(z.minute)}:00${z.offset}`;
  return {
    ok: true,
    data: { ...rest, allDay: null, start: rfc(s), end: rfc(e), startMs: s.epochMilliseconds, endMs: e.epochMilliseconds, timeZone: tz },
  };
}

/** `data` without the fields it removes, for a new document. */
export function withoutNulls(data: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(Object.entries(data).filter(([, v]) => v !== null));
}

// --- The week and day views ---------------------------------------------------------
// Days as columns of 24 hours. A timed event is a block from its start to its
// end (cut at midnight); events that overlap share the column side by side, as
// Google and Apple Calendar lay them out.

/** The seven days, Monday first, of the week `day` is in. */
export function weekDays(day: Temporal.PlainDate): Temporal.PlainDate[] {
  const monday = day.subtract({ days: day.dayOfWeek - 1 });
  return Array.from({ length: 7 }, (_, i) => monday.add({ days: i }));
}

/** A week as a heading: "Nov 30 – Dec 6, 2026", or "Dec 7 – 13, 2026". */
export function weekTitle(days: readonly Temporal.PlainDate[], locale?: string): string {
  const first = days[0];
  const last = days[days.length - 1];
  if (!first || !last) return "";
  // By hand: app-host's Intl has no formatRange.
  const ms = (d: Temporal.PlainDate) => Date.UTC(d.year, d.month - 1, d.day);
  const fmt = (o: Intl.DateTimeFormatOptions, d: Temporal.PlainDate) => new Intl.DateTimeFormat(locale, { ...o, timeZone: "UTC" }).format(ms(d));
  const dm: Intl.DateTimeFormatOptions = { day: "numeric", month: "short" };
  const dmy: Intl.DateTimeFormatOptions = { ...dm, year: "numeric" };
  if (first.year !== last.year) return `${fmt(dmy, first)} – ${fmt(dmy, last)}`;
  return `${fmt(dm, first)} – ${fmt(dmy, last)}`;
}

/** A column's heading: "Mon 30". */
export function columnTitle(day: Temporal.PlainDate, locale?: string): string {
  const wd = new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" }).format(Date.UTC(day.year, day.month - 1, day.day));
  return `${wd} ${day.day}`;
}

/** An hour as the time grid labels it: "9 AM" in en-US, "09" in en-GB. */
export function hourText(hour: number, locale?: string): string {
  return new Intl.DateTimeFormat(locale, { hour: "numeric", timeZone: "UTC" }).format(Date.UTC(2001, 0, 1, hour));
}

/** The shortest a block is drawn, in minutes, so a short event can be clicked. */
export const MIN_BLOCK = 20;

/** A timed event placed in a day's column. */
export interface Placed {
  event: CalEvent;
  /** Minutes from midnight on the clock (0 to 1440) where its block starts and ends. */
  top: number;
  bottom: number;
  /** Its lane, from 0, of `lanes` side by side. */
  lane: number;
  lanes: number;
}

/** Minutes from midnight on the clock in `tz` of `ms`. */
function clockMinutes(ms: number, tz: string): number {
  const z = Temporal.Instant.fromEpochMilliseconds(ms).toZonedDateTimeISO(tz);
  return z.hour * 60 + z.minute;
}

/** The timed events on `day` in `tz`, placed: each overlapping run of them
 * shares the column, an event taking the first lane free when it starts. */
export function dayLayout(events: readonly CalEvent[], day: Temporal.PlainDate, tz: string): Placed[] {
  const from = day.toZonedDateTime(tz).epochMilliseconds;
  const to = day.add({ days: 1 }).toZonedDateTime(tz).epochMilliseconds;
  const placed: Placed[] = events
    .filter((e) => !e.allDay && e.startMs < to && (e.endMs > from || (e.endMs === e.startMs && e.startMs >= from)))
    .sort((a, b) => a.startMs - b.startMs || b.endMs - a.endMs || a.title.localeCompare(b.title))
    .map((event) => {
      const top = event.startMs <= from ? 0 : clockMinutes(event.startMs, tz);
      const end = event.endMs >= to ? 1440 : clockMinutes(event.endMs, tz);
      const bottom = Math.min(1440, Math.max(end, top + MIN_BLOCK));
      return { event, top: Math.min(top, 1440 - MIN_BLOCK), bottom, lane: 0, lanes: 1 };
    });
  let run: Placed[] = [];
  let laneEnds: number[] = [];
  let runEnd = -1;
  const close = () => {
    for (const p of run) p.lanes = laneEnds.length;
    run = [];
    laneEnds = [];
  };
  for (const p of placed) {
    if (p.top >= runEnd) close();
    let lane = laneEnds.findIndex((end) => end <= p.top);
    if (lane < 0) lane = laneEnds.push(0) - 1;
    laneEnds[lane] = p.bottom;
    p.lane = lane;
    run.push(p);
    runEnd = Math.max(runEnd, p.bottom);
  }
  close();
  return placed;
}

/** The all-day events on `day` (and timed ones that span it whole). */
export function allDayOn(events: readonly CalEvent[], day: Temporal.PlainDate, tz: string): CalEvent[] {
  const from = day.toZonedDateTime(tz).epochMilliseconds;
  const to = day.add({ days: 1 }).toZonedDateTime(tz).epochMilliseconds;
  return events
    .filter((e) => (e.allDay ? isOn(e, day, tz) : e.startMs < from && e.endMs > to))
    .sort(inOrder);
}
