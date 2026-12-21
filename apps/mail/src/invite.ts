/// <reference path="../../../sdk/src/temporal.d.ts" />
// Meeting invites, apart from the UI so they can be tested: the `invite` maild
// reads from an email's text/calendar part (schemas/Email.json), when it is in
// the device's time zone, the synced `Event` it's about (by its UID, Google's
// iCalUID), the account's answer, and the change to the Event that answers it.
// maild sends the answer to Google, which tells the organizer (see
// crates/maild/src/calendar.rs).

import type { Doc } from "@idealos/sdk";
import type { Address } from "./mail.ts";

/** An email's invite, as maild reads it. */
export interface Invite {
  /** REQUEST (an invitation or update), CANCEL, REPLY or PUBLISH. */
  method: string;
  uid: string;
  title: string;
  location: string;
  allDay: boolean;
  /** "2026-12-11", "2026-12-11T09:30:00" (in timeZone), or "2026-12-11T17:30:00Z". */
  start: string;
  end: string;
  /** An ISO duration (PT1H), when there's no end. */
  duration: string;
  timeZone: string;
  organizer: Address | null;
  /** In a REPLY: who answered, and how (ACCEPTED, TENTATIVE, DECLINED). */
  attendee: (Address & { response: string }) | null;
  repeats: boolean;
  /** Which time of a repeating event it's about. */
  recurrenceId: string;
  /** CONFIRMED, TENTATIVE or CANCELLED. */
  status: string;
}

/** An answer to an invitation, as Google has it. */
export type Response = "accepted" | "tentative" | "declined";

/** The synced Event an invite is about, as Mail needs it. */
export interface InviteEvent {
  id: string;
  startMs: number;
  /** The account's answer, from its attendee: "" until it answers. */
  response: string;
  /** maild hasn't sent the answer yet. */
  pending: boolean;
  syncError: string;
  /** A time of a repeating event. */
  recurring: boolean;
  /** Mail made it to answer the invite, and Google doesn't have it (yet). */
  unsynced: boolean;
}

const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);

function addressOf(v: unknown): Address | null {
  if (typeof v !== "object" || v === null) return null;
  const a = v as Record<string, unknown>;
  const address = str(a.address);
  if (!address) return null;
  return str(a.name) ? { name: str(a.name), address } : { address };
}

/** An email's `invite` field, or null if it has none (or it can't be read). */
export function inviteOf(v: unknown): Invite | null {
  if (typeof v !== "object" || v === null) return null;
  const x = v as Record<string, unknown>;
  const uid = str(x.uid);
  const start = str(x.start);
  if (!uid || !start) return null;
  const who = addressOf(x.attendee);
  const a = (typeof x.attendee === "object" && x.attendee !== null ? x.attendee : {}) as Record<string, unknown>;
  return {
    method: str(x.method).toUpperCase() || "PUBLISH",
    uid,
    title: str(x.title),
    // One line: Google puts a place's name and address on two.
    location: str(x.location).trim().replace(/\s*\n\s*/g, ", "),
    allDay: x.allDay === true,
    start,
    end: str(x.end),
    duration: str(x.duration),
    timeZone: str(x.timeZone),
    organizer: addressOf(x.organizer),
    attendee: who ? { ...who, response: str(a.response).toUpperCase() } : null,
    repeats: x.repeats === true,
    recurrenceId: str(x.recurrenceId),
    status: str(x.status).toUpperCase(),
  };
}

/** An Event document as the invite card needs it. */
export function inviteEventOf(d: Doc): InviteEvent {
  const x = d.data;
  const attendees = Array.isArray(x.attendees) ? x.attendees : [];
  const me = attendees.find((a): a is Record<string, unknown> => typeof a === "object" && a !== null && (a as Record<string, unknown>).self === true);
  return {
    id: d.id,
    startMs: num(x.startMs),
    // An answer on its way shows as given.
    response: str(x.reply) || str(me?.response),
    pending: x.pending === true,
    syncError: str(x.syncError),
    recurring: str(x.recurringEventId) !== "",
    unsynced: str(x.eventId) === "",
  };
}

/** The time `t` ("2026-12-11T09:30:00" or "…Z") means, in ms; null if it can't
 * be read. A wall time is in `zone`, or `fallback` if that isn't a zone
 * Temporal knows (Outlook's "Pacific Standard Time", say) or there's none. */
function instantOf(t: string, zone: string, fallback: string): number | null {
  try {
    if (t.endsWith("Z")) return Temporal.Instant.from(t).epochMilliseconds;
    const wall = Temporal.PlainDateTime.from(t);
    try {
      if (zone) return wall.toZonedDateTime(zone).epochMilliseconds;
    } catch {
      // Not a zone it knows: the device's.
    }
    return wall.toZonedDateTime(fallback).epochMilliseconds;
  } catch {
    return null;
  }
}

/** When an invite's event is: its start and end in ms (all-day ones at the
 * start of their days in `tz`), or null if its times can't be read. */
export function inviteSpan(i: Invite, tz: string): { startMs: number; endMs: number } | null {
  if (i.allDay) {
    try {
      const first = Temporal.PlainDate.from(i.start);
      const after = i.end ? Temporal.PlainDate.from(i.end) : first.add({ days: 1 });
      return { startMs: first.toZonedDateTime(tz).epochMilliseconds, endMs: after.toZonedDateTime(tz).epochMilliseconds };
    } catch {
      return null;
    }
  }
  const startMs = instantOf(i.start, i.timeZone, tz);
  if (startMs === null) return null;
  let endMs = i.end ? instantOf(i.end, i.timeZone, tz) : null;
  if (endMs === null && i.duration) {
    try {
      endMs = Temporal.Instant.fromEpochMilliseconds(startMs).add(Temporal.Duration.from(i.duration)).epochMilliseconds;
    } catch {
      endMs = null;
    }
  }
  return { startMs, endMs: Math.max(endMs ?? startMs, startMs) };
}

/** When it is, as the card says it: "Fri, Dec 11, 9:30 – 10:00 AM",
 * "Thu, Dec 24 – Fri, Dec 25" for all-day days, or "" if it can't be read. */
export function inviteWhenText(i: Invite, tz: string, locale?: string): string {
  const span = inviteSpan(i, tz);
  if (!span) return "";
  const day: Intl.DateTimeFormatOptions = { weekday: "short", month: "short", day: "numeric", timeZone: tz };
  const clock: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit", timeZone: tz };
  const fmt = (o: Intl.DateTimeFormatOptions, ms: number) => new Intl.DateTimeFormat(locale, o).format(ms);
  const dayOf = (ms: number) => Temporal.Instant.fromEpochMilliseconds(ms).toZonedDateTimeISO(tz).toPlainDate();
  if (i.allDay) {
    const last = Math.max(span.startMs, span.endMs - 1);
    const one = dayOf(span.startMs).equals(dayOf(last));
    return one ? `${fmt(day, span.startMs)}, all day` : `${fmt(day, span.startMs)} – ${fmt(day, last)}`;
  }
  const start = `${fmt(day, span.startMs)}, ${fmt(clock, span.startMs)}`;
  if (span.endMs === span.startMs) return start;
  if (dayOf(span.startMs).equals(dayOf(span.endMs))) return `${start} – ${fmt(clock, span.endMs)}`;
  return `${start} – ${fmt(day, span.endMs)}, ${fmt(clock, span.endMs)}`;
}

/** Of the synced Events with an invite's UID (a repeating event has one for
 * each time), the one it's about: the time it names, else the next one from
 * `now`, else the last. Null if none is synced. */
export function eventFor(i: Invite, events: readonly InviteEvent[], tz: string, now: number): InviteEvent | null {
  if (events.length === 0) return null;
  const sorted = [...events].sort((a, b) => a.startMs - b.startMs);
  if (i.recurrenceId) {
    const at = inviteSpan({ ...i, allDay: i.recurrenceId.length === 10, start: i.recurrenceId, end: "", duration: "" }, tz);
    const hit = at && sorted.find((e) => e.startMs === at.startMs);
    if (hit) return hit;
  }
  if (sorted.length === 1) return sorted[0]!;
  return sorted.find((e) => e.startMs >= now) ?? sorted[sorted.length - 1]!;
}

/** Whether an invite can be answered: an invitation, not a cancellation,
 * someone's reply or one the sender just published. */
export const answerable = (i: Invite): boolean => i.method === "REQUEST" && i.status !== "CANCELLED";

/** Whether an invite with no synced Event can be answered (see replyEvent): it's
 * still to come. A repeating one may have times to come after its first. */
export function answerableUnsynced(i: Invite, tz: string, now: number): boolean {
  const span = inviteSpan(i, tz);
  return answerable(i) && span !== null && (span.endMs > now || i.repeats);
}

/** What the card says of it besides its time: a cancellation, a reply, or
 * whether the account has answered. */
export function inviteStatusText(i: Invite, event: InviteEvent | null, tz: string, now: number): string {
  if (i.method === "CANCEL" || i.status === "CANCELLED") return "This event was cancelled.";
  if (i.method === "REPLY") {
    const who = i.attendee?.name || i.attendee?.address || "Someone";
    const how: Record<string, string> = { ACCEPTED: "is going", TENTATIVE: "might go", DECLINED: "isn't going" };
    return `${who} ${how[i.attendee?.response ?? ""] ?? "replied"}.`;
  }
  if (!answerable(i)) return "";
  if (!event) return answerableUnsynced(i, tz, now) ? "You haven't answered." : "This event isn't in your calendar.";
  if (event.syncError) return `Your answer wasn't sent: ${event.syncError}`;
  const answer: Record<string, string> = { accepted: "You're going", tentative: "You might go", declined: "You're not going" };
  const said = answer[event.response];
  if (!said) return "You haven't answered.";
  return event.pending ? `${said}. Sending your answer…` : `${said}.`;
}

/** The change to the invite's Event that answers it: maild sends it. A
 * repeating event's invitation is answered for every time of it. */
export function replyPatch(i: Invite, event: InviteEvent, response: Response): Record<string, unknown> {
  const series = i.repeats && !i.recurrenceId && (event.recurring || event.unsynced);
  return { reply: response, replySeries: series ? true : null, pending: true, syncError: null };
}

/** The Event to make to answer an invite that has none: Google hides an
 * invitation from a sender the account doesn't know until it's answered. maild
 * finds it by its UID and the document becomes Google's copy. Null if the
 * invite's times can't be read. */
export function replyEvent(i: Invite, tz: string, response: Response): Record<string, unknown> | null {
  const span = inviteSpan(i, tz);
  if (!span) return null;
  const at = (ms: number) => {
    const t = Temporal.Instant.fromEpochMilliseconds(ms);
    return i.allDay ? t.toZonedDateTimeISO(tz).toPlainDate().toString() : t.toString();
  };
  return {
    calendar: "primary",
    uid: i.uid,
    title: i.title,
    ...(i.allDay ? { allDay: true } : {}),
    start: at(span.startMs),
    end: at(span.endMs),
    ...(i.allDay
      ? { startMs: Date.parse(at(span.startMs)), endMs: Date.parse(at(span.endMs)) } // as Event has dates: midnight UTC
      : { startMs: span.startMs, endMs: span.endMs }),
    reply: response,
    ...(i.repeats && !i.recurrenceId ? { replySeries: true } : {}),
    pending: true,
  };
}
