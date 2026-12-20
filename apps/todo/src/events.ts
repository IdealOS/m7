/// <reference path="../../../sdk/src/temporal.d.ts" />
// The calendar's events, as Upcoming shows them beside the to-dos: read-only,
// from the Event documents maild keeps of the Google calendars it syncs (see
// apps/calendar/src/calendar.ts, which edits them), each on the days it's on
// in the device's time zone.

import type { Doc } from "@idealos/sdk";
import type { Day } from "./todo.ts";

export const EVENT = "Event";
export const CALENDAR = "Calendar";

/** Days ahead, from tomorrow, that Upcoming shows every event for. Past them
 * an event shows only on a day that has to-dos. */
export const EVENT_DAYS = 7;

/** An event as Tasks needs it. */
export interface DayEvent {
  id: string;
  title: string;
  allDay: boolean;
  /** For an all-day event, its first day and the day after its last. */
  start: string;
  end: string;
  startMs: number;
  endMs: number;
  /** The calendar's colour, #rrggbb. */
  color: string;
}

/** What Tasks takes from a Calendar document: its colour, and whether it's shown. */
export interface CalendarInfo {
  color: string;
  hidden: boolean;
}

const DEFAULT_COLOR = "#4f8fe8";
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);

/** Calendar documents by their Google calendar id. */
export function calendarsOf(docs: Doc[]): Map<string, CalendarInfo> {
  const out = new Map<string, CalendarInfo>();
  for (const d of docs) {
    const color = str(d.data.color);
    out.set(str(d.data.calendarId), {
      color: /^#[0-9a-fA-F]{6}$/.test(color) ? color : DEFAULT_COLOR,
      hidden: d.data.hidden === true,
    });
  }
  return out;
}

/** The events to show: not cancelled, deleted or in a hidden calendar. */
export function eventsOf(docs: Doc[], calendars: Map<string, CalendarInfo>): DayEvent[] {
  const out: DayEvent[] = [];
  for (const d of docs) {
    const x = d.data;
    if (x.deleted === true || x.status === "cancelled") continue;
    const cal = calendars.get(str(x.calendar));
    if (cal?.hidden) continue;
    const startMs = num(x.startMs);
    out.push({
      id: d.id,
      title: str(x.title) || "(No title)",
      allDay: x.allDay === true,
      start: str(x.start),
      end: str(x.end),
      startMs,
      endMs: Math.max(num(x.endMs), startMs),
      color: cal?.color ?? DEFAULT_COLOR,
    });
  }
  return out;
}

/** The first and last day `e` is on, in time zone `tz`. */
export function daysOf(e: DayEvent, tz: string): [Day, Day] {
  if (e.allDay) {
    try {
      const first = Temporal.PlainDate.from(e.start);
      const after = Temporal.PlainDate.from(e.end);
      const last = Temporal.PlainDate.compare(after, first) > 0 ? after.subtract({ days: 1 }) : first;
      return [first.toString(), last.toString()];
    } catch {
      // Fall back on the instants.
    }
  }
  const on = (ms: number) => Temporal.Instant.fromEpochMilliseconds(ms).toZonedDateTimeISO(tz).toPlainDate().toString();
  // An event that ends at midnight isn't on the day that starts then.
  const last = e.endMs > e.startMs ? on(e.endMs - 1) : on(e.startMs);
  return [on(e.startMs), last];
}

/** Each day from `from` to `to` (both "YYYY-MM-DD", inclusive) that has
 * events, with them: all-day ones first, then by start time, then by title. */
export function eventsByDay(events: readonly DayEvent[], from: Day, to: Day, tz: string): Map<Day, DayEvent[]> {
  const out = new Map<Day, DayEvent[]>();
  for (const e of events) {
    const [first, last] = daysOf(e, tz);
    if (last < from || first > to) continue;
    let d = Temporal.PlainDate.from(first < from ? from : first);
    const end = last > to ? to : last;
    // No event is on more than a few months of days; the cap guards bad data.
    for (let n = 0; d.toString() <= end && n < 120; d = d.add({ days: 1 }), n++) {
      const day = d.toString();
      const list = out.get(day);
      if (list) list.push(e);
      else out.set(day, [e]);
    }
  }
  for (const list of out.values()) {
    list.sort((a, b) => Number(b.allDay) - Number(a.allDay) || a.startMs - b.startMs || a.title.localeCompare(b.title));
  }
  return out;
}

/** When `e` is on `day`, as its row says: "All day", "9:30 AM", or
 * "9:30 AM – 10:00 AM"; an event over several days says where it starts or ends. */
export function eventTimeText(e: DayEvent, day: Day, tz: string, locale?: string): string {
  if (e.allDay) return "All day";
  const clock = (ms: number) => new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit", timeZone: tz }).format(ms);
  const [first, last] = daysOf(e, tz);
  if (e.endMs === e.startMs) return clock(e.startMs);
  if (first === last) return `${clock(e.startMs)} – ${clock(e.endMs)}`;
  if (day === first) return `From ${clock(e.startMs)}`;
  if (day === last) return `Until ${clock(e.endMs)}`;
  return "All day";
}
