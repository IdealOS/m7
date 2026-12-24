// The Clock app's model, apart from the widgets so it can be tested: alarms,
// timers and the stopwatch as their documents keep them, when each should go
// off next, and the wakeups (schedd's, see sdk/src/wakeups.ts) that should be
// set for them so they go off with the app closed.
//
// Times are milliseconds since the Unix epoch; an alarm's time of day is
// local, so its next ring is worked out in the device's time zone each time.

import { countText } from "../../../sdk/src/count.ts";
import { dateFormat } from "../../../sdk/src/date.ts";

/** An alarm: a ClockAlarm document's data. */
export interface Alarm {
  /** The time of day, `07:30`. */
  readonly time: string;
  readonly label: string;
  /** The days it rings, 0 (Sunday) to 6; none for once. */
  readonly days: readonly number[];
  readonly enabled: boolean;
  /** Snoozed: rings again then, before its next time. */
  readonly snoozedUntil?: number | null;
}

/** A timer: a ClockTimer document's data. Running, it has `endsAt`; paused or
 * not started, `left` says how much is left. */
export interface Timer {
  readonly label: string;
  /** How long it's for, in ms. */
  readonly duration: number;
  readonly endsAt: number | null;
  readonly left: number;
}

/** The stopwatch: a ClockStopwatch document's data. */
export interface Stopwatch {
  /** When it was last started, if it's running. */
  readonly startedAt: number | null;
  /** Time counted before `startedAt`, in ms. */
  readonly counted: number;
  /** The total at each lap, oldest first. */
  readonly laps: readonly number[];
}

export const ALARM = "ClockAlarm";
export const TIMER = "ClockTimer";
export const STOPWATCH = "ClockStopwatch";

/** How long Snooze puts an alarm off. */
export const SNOOZE_MS = 9 * 60_000;
/** A wakeup heard later than this after its time (the device was off) is
 * missed, not rung. */
export const LATE_MS = 10 * 60_000;
/** Ringing stops by itself after this. */
export const RING_FOR_MS = 10 * 60_000;

/** The weekday `d` (0 for Sunday) by its short name, "Mon", in `locale` (the
 * app's language without it). */
export function dayName(d: number, locale?: string): string {
  // 7 January 2001 was a Sunday.
  return dateFormat(locale, { weekday: "short", timeZone: "UTC" }).format(Date.UTC(2001, 0, 7 + d));
}

/** The weekday `d` by its letter, "M", as a small button shows it. (Not
 * Intl's `narrow` weekday: app-host gives the short name for it.) */
export function dayLetter(d: number, locale?: string): string {
  return Array.from(dayName(d, locale))[0]!.toLocaleUpperCase(locale);
}

/** `07:30` as hours and minutes, or null. */
export function parseTime(time: string): { hour: number; minute: number } | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(time);
  if (!m) return null;
  const hour = Number(m[1]);
  const minute = Number(m[2]);
  return hour < 24 && minute < 60 ? { hour, minute } : null;
}

/** When `alarm` next rings after `now`, or null if it's off. */
export function nextRing(alarm: Alarm, now: number): number | null {
  if (!alarm.enabled) return null;
  if (alarm.snoozedUntil && alarm.snoozedUntil > now) return alarm.snoozedUntil;
  const t = parseTime(alarm.time);
  if (!t) return null;
  const today = new Date(now);
  for (let d = 0; d <= 7; d++) {
    // Built from the local date, so a day that changes the clock (summer
    // time) still rings at the time it says.
    const at = new Date(today.getFullYear(), today.getMonth(), today.getDate() + d, t.hour, t.minute);
    if (at.getTime() > now && (alarm.days.length === 0 || alarm.days.includes(at.getDay()))) return at.getTime();
  }
  return null;
}

/** Which days an alarm rings, in words: "Once", "Every day", "Weekdays", "Mon, Wed". */
export function daysText(days: readonly number[], locale?: string): string {
  const set = [...new Set(days)].filter((d) => d >= 0 && d <= 6).sort();
  if (set.length === 0) return "Once";
  if (set.length === 7) return "Every day";
  if (set.join() === "1,2,3,4,5") return "Weekdays";
  if (set.join() === "0,6") return "Weekends";
  return set.map((d) => dayName(d, locale)).join(", ");
}

/** How long until `at`, in words: "in 7 hours 30 minutes", "in 2 minutes", "in less than a minute". */
export function untilText(at: number, now: number, locale?: string): string {
  const minutes = Math.ceil((at - now) / 60_000);
  if (minutes <= 1) return at - now < 60_000 ? "in less than a minute" : "in 1 minute";
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor((minutes % 1440) / 60);
  const mins = minutes % 60;
  const part = (n: number, unit: string) => (n === 0 ? "" : countText(n, unit, `${unit}s`, locale));
  return "in " + [part(days, "day"), part(hours, "hour"), days > 0 ? "" : part(mins, "minute")].filter(Boolean).join(" ");
}

/** A timer's time left at `now`. */
export function timeLeft(t: Timer, now: number): number {
  return t.endsAt === null ? t.left : Math.max(0, t.endsAt - now);
}

export function startTimer(t: Timer, now: number): Timer {
  if (t.endsAt !== null) return t;
  const left = t.left > 0 ? t.left : t.duration;
  return { ...t, endsAt: now + left, left };
}

export function pauseTimer(t: Timer, now: number): Timer {
  return t.endsAt === null ? t : { ...t, endsAt: null, left: timeLeft(t, now) };
}

export function resetTimer(t: Timer): Timer {
  return { ...t, endsAt: null, left: t.duration };
}

export function newTimer(duration: number, label = ""): Timer {
  return { label, duration, endsAt: null, left: duration };
}

/** A typed length of time: `5` (minutes), `1:30` (minutes and seconds),
 * `1:00:00`, `90s`, `2m`, `1h30m`. Null if it isn't one, or is nothing. */
export function parseDuration(text: string): number | null {
  const s = text.trim().toLowerCase().replace(/\s+/g, "");
  if (s === "") return null;
  let ms: number;
  if (/^\d+$/.test(s)) ms = Number(s) * 60_000;
  else if (/^\d+(:\d{1,2}){1,2}$/.test(s)) {
    const parts = s.split(":").map(Number);
    if (parts.slice(1).some((p) => p > 59)) return null;
    ms = parts.reduce((total, p) => total * 60 + p, 0) * 1000;
  } else {
    const m = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?$/.exec(s);
    if (!m) return null;
    ms = (Number(m[1] ?? 0) * 3600 + Number(m[2] ?? 0) * 60 + Number(m[3] ?? 0)) * 1000;
  }
  return ms > 0 && ms <= 100 * 3600_000 ? ms : null;
}

/** A length of time as a timer shows it: `4:59`, `1:02:03`, rounded up to
 * the second (so it never shows 0:00 while running). */
export function timerText(ms: number): string {
  const total = Math.ceil(Math.max(0, ms) / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** A length of time as the stopwatch shows it, to the hundredth: `01:02.34`, `1:01:02.34`. */
export function stopwatchText(ms: number): string {
  const cs = Math.floor(Math.max(0, ms) / 10);
  const h = Math.floor(cs / 360_000);
  const m = Math.floor((cs % 360_000) / 6000);
  const s = Math.floor((cs % 6000) / 100);
  const c = cs % 100;
  const two = (n: number) => String(n).padStart(2, "0");
  return `${h > 0 ? `${h}:` : ""}${two(m)}:${two(s)}.${two(c)}`;
}

export const STOPPED: Stopwatch = { startedAt: null, counted: 0, laps: [] };

export function elapsed(w: Stopwatch, now: number): number {
  return w.counted + (w.startedAt === null ? 0 : Math.max(0, now - w.startedAt));
}

export function startStopwatch(w: Stopwatch, now: number): Stopwatch {
  return w.startedAt === null ? { ...w, startedAt: now } : w;
}

export function stopStopwatch(w: Stopwatch, now: number): Stopwatch {
  return w.startedAt === null ? w : { ...w, startedAt: null, counted: elapsed(w, now) };
}

export function lap(w: Stopwatch, now: number): Stopwatch {
  return { ...w, laps: [...w.laps, elapsed(w, now)] };
}

/** Each lap's own length, newest first, numbered from 1, with the lap under
 * way (since the last) first. */
export function lapRows(w: Stopwatch, now: number): { n: number; length: number; current: boolean }[] {
  const totals = [...w.laps];
  const rows = totals.map((t, i) => ({ n: i + 1, length: t - (i === 0 ? 0 : totals[i - 1]!), current: false }));
  if (rows.length > 0 || w.startedAt !== null) {
    rows.push({ n: rows.length + 1, length: elapsed(w, now) - (totals.at(-1) ?? 0), current: true });
  }
  return rows.reverse();
}

/** What a wakeup's note says: which alarm or timer it's for. */
export interface Note {
  readonly kind: "alarm" | "timer";
  readonly id: string;
}

export const alarmKey = (id: string) => `alarm:${id}`;
export const timerKey = (id: string) => `timer:${id}`;

/** A wakeup, as schedd has it or should. */
export interface Want {
  readonly key: string;
  readonly at: number;
  readonly note?: unknown;
}

/** The wakeups that should be set for these alarms and timers at `now`. */
export function wanted(
  alarms: readonly { id: string; data: Alarm }[],
  timers: readonly { id: string; data: Timer }[],
  now: number,
): Want[] {
  const out: Want[] = [];
  for (const a of alarms) {
    const at = nextRing(a.data, now);
    if (at !== null) out.push({ key: alarmKey(a.id), at, note: { kind: "alarm", id: a.id } });
  }
  for (const t of timers) {
    if (t.data.endsAt !== null) out.push({ key: timerKey(t.id), at: t.data.endsAt, note: { kind: "timer", id: t.id } });
  }
  return out;
}

/** What to change to make schedd's wakeups (`have`) what they should be (`want`). */
export function reconcile(want: readonly Want[], have: readonly Want[]): { set: Want[]; cancel: string[] } {
  const had = new Map(have.map((w) => [w.key, w.at]));
  const wantKeys = new Set(want.map((w) => w.key));
  return {
    set: want.filter((w) => had.get(w.key) !== w.at),
    cancel: have.filter((w) => !wantKeys.has(w.key)).map((w) => w.key),
  };
}

/** Whether a note is one of the app's. */
export function isNote(x: unknown): x is Note {
  if (typeof x !== "object" || x === null) return false;
  const n = x as Record<string, unknown>;
  return (n.kind === "alarm" || n.kind === "timer") && typeof n.id === "string";
}

/** An alarm's data as read from a document, with anything missing or wrong
 * filled in, so a damaged document can't break the app. */
export function readAlarm(data: Record<string, unknown>): Alarm {
  return {
    time: typeof data.time === "string" && parseTime(data.time) ? data.time : "07:00",
    label: typeof data.label === "string" ? data.label : "",
    days: Array.isArray(data.days) ? data.days.filter((d): d is number => Number.isInteger(d) && d >= 0 && d <= 6) : [],
    enabled: data.enabled !== false,
    snoozedUntil: typeof data.snoozedUntil === "number" ? data.snoozedUntil : null,
  };
}

export function readTimer(data: Record<string, unknown>): Timer {
  const duration = typeof data.duration === "number" && data.duration > 0 ? data.duration : 60_000;
  return {
    label: typeof data.label === "string" ? data.label : "",
    duration,
    endsAt: typeof data.endsAt === "number" ? data.endsAt : null,
    left: typeof data.left === "number" && data.left >= 0 ? data.left : duration,
  };
}

export function readStopwatch(data: Record<string, unknown> | undefined): Stopwatch {
  if (!data) return STOPPED;
  return {
    startedAt: typeof data.startedAt === "number" ? data.startedAt : null,
    counted: typeof data.counted === "number" ? data.counted : 0,
    laps: Array.isArray(data.laps) ? data.laps.filter((l): l is number => typeof l === "number") : [],
  };
}
